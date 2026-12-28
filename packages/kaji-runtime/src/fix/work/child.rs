//! A delegate owns one durable, file-only inspection turn.
use crate::{
    journal::sqlite::Store,
    program,
    session::{
        Change, Command, CommandId, Feed, ModelProfile, OpenOptions, Session, SessionHandle,
        SessionId, Status, Target,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    io::{Error, Result},
    path::Path,
};

const ASK: CommandId = CommandId(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Report {
    pub session: String,
    pub answer: String,
    pub paths: Vec<String>,
    /// Path and inclusive one-based line interval for each returned citation.
    pub ranges: Vec<(String, usize, usize)>,
    pub attempts: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

fn target(root: &Path, state: &Path, expected: Option<SessionId>) -> Result<Target> {
    let root = root.canonicalize()?;
    let parent = state
        .parent()
        .ok_or_else(|| Error::other("invalid child directory"))?;
    let exists = state.try_exists()?;
    if parent.canonicalize()?.starts_with(&root)
        || (exists && state.canonicalize()?.starts_with(&root))
    {
        return Err(Error::other("child state inside repository"));
    }
    if !exists && expected.is_none() {
        return Ok(Target::New);
    }
    let (id, rows) = Store::view(state, None, expected).map_err(Error::other)?;
    if expected.is_none() && !rows.is_empty() {
        return Err(Error::other("unpinned child already has history"));
    }
    Ok(Target::Existing(SessionId(id)))
}

pub(super) async fn investigate(
    root: &Path,
    state: &Path,
    files: Vec<String>,
    profile: ModelProfile,
    question: &str,
    expected: Option<SessionId>,
    pin: impl FnOnce(SessionId) -> Result<()>,
) -> Result<Report> {
    let state_dir = std::path::absolute(state)?;
    let (options, before) = tokio::task::spawn_blocking({
        let root = root.to_owned();
        let files = files.clone();
        move || {
            let before = program::revisions(&root, files.clone()).map_err(Error::other)?;
            let options = OpenOptions {
                target: target(&root, &state_dir, expected)?,
                root,
                state_dir,
                allowed: files,
                allow_directories: false,
                profile,
                pause_after_tool: false,
            };
            Ok::<_, Error>((options, before))
        }
    })
    .await??;
    let session = Session::open(options).await.map_err(Error::other)?;
    let result = async {
        // Repeat the preflight under the writer lock before adopting an
        // unpinned incarnation. Only a crash before pin can leave one.
        if expected.is_none() {
            let head = session.handle().snapshot().await.map_err(Error::other)?;
            if head.status != Status::Idle || head.revision.0 != 0 {
                return Err(Error::other("unpinned child already has history"));
            }
        }
        pin(session.id())?;
        collect(&session, question, &before).await
    }
    .await;
    session.shutdown().await.map_err(Error::other)?;
    let report = result?;
    let root = root.to_owned();
    let after = tokio::task::spawn_blocking(move || program::revisions(&root, files))
        .await?
        .map_err(Error::other)?;
    if after != before {
        return Err(Error::other("child file grants changed during inspection"));
    }
    Ok(report)
}

async fn collect(
    session: &Session,
    question: &str,
    revisions: &[(String, String)],
) -> Result<Report> {
    let handle = session.handle();
    let head = handle.snapshot().await.map_err(Error::other)?;
    if head.status != Status::Idle && handle.receipt(ASK).await.map_err(Error::other)?.is_none() {
        return Err(Error::other("missing child question"));
    }
    // The journal compares the complete command before returning an old
    // receipt. A changed question must never start a second turn.
    let turn = handle
        .submit(
            ASK,
            Command::Ask {
                text: question.into(),
            },
        )
        .await
        .map_err(Error::other)?
        .turn
        .ok_or_else(|| Error::other("missing child turn"))?;
    let mut sources = HashMap::new();
    let mut attempts = 0;
    let mut input_tokens = 0_u64;
    let mut output_tokens = 0_u64;
    let mut control = false;
    // Start at the journal origin, even if the first reads and usage records
    // are older than the snapshot's recent window.
    let mut events = handle.subscribe(None);
    while let Some(event) = events.next().await.map_err(Error::other)? {
        // Stop and resume each have a second event in the same commit. Any
        // other admission could change the question, even a queued steer.
        if event.turn != Some(turn)
            || (control && !matches!(event.change, Change::StopRequested | Change::Resumed(_)))
        {
            return Err(Error::other("unexpected child command"));
        }
        control = matches!(event.change, Change::Accepted(id) if id != ASK);
        match event.change {
            Change::Reserved(n) => attempts = n,
            Change::Usage { input, output, .. } => {
                input_tokens = input_tokens
                    .checked_add(input)
                    .ok_or_else(|| Error::other("child input usage overflow"))?;
                output_tokens = output_tokens
                    .checked_add(output)
                    .ok_or_else(|| Error::other("child output usage overflow"))?;
            }
            Change::Source {
                evidence,
                path,
                first,
                last,
                start,
                end,
                revision,
            } if start < end => {
                if !revisions.iter().any(|(p, r)| p == &path && r == &revision) {
                    return Err(Error::other("stale child citation"));
                }
                sources.insert(evidence, (path, first, last));
            }
            Change::Stopped if event.cursor == head.cursor && head.status == Status::Held(turn) => {
                handle
                    .submit(
                        CommandId(u128::from(head.revision.0) + 1),
                        Command::Resume {
                            turn,
                            expected: head.revision,
                        },
                    )
                    .await
                    .map_err(Error::other)?;
            }
            Change::ReconciliationRequired => {
                return Err(Error::other("child requires reconciliation"));
            }
            Change::Failed { code } => return Err(Error::other(format!("child failed ({code})"))),
            Change::Answer { text, cites } => {
                let returned = session.returned_reads().map_err(Error::other)?;
                let ranges: Vec<_> = cites
                    .into_iter()
                    .filter(|id| returned.contains(id))
                    .filter_map(|id| sources.remove(&id))
                    .collect();
                if text.trim().is_empty() || ranges.is_empty() || event.revision.0 < head.revision.0
                {
                    return Err(Error::other("missing current source-backed answer"));
                }
                let paths: BTreeSet<_> = ranges.iter().map(|(path, ..)| path.clone()).collect();
                return Ok(Report {
                    session: session.id().to_string(),
                    answer: text,
                    paths: paths.into_iter().collect(),
                    ranges,
                    attempts,
                    input_tokens,
                    output_tokens,
                });
            }
            _ => {}
        }
    }
    Err(Error::other("child closed before answering"))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::session::Response;
    use std::{fs, path::PathBuf};
    use tempfile::TempDir;

    const QUESTION: &str = "Where is answer defined?";

    fn workspace() -> (TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let state = temp.path().join("child");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("lib.rs"), "fn answer() {}\n").unwrap();
        (temp, root, state)
    }

    fn files() -> Vec<String> {
        vec!["lib.rs".into()]
    }

    fn answer() -> Response {
        Response {
            text: "In lib.rs".into(),
            calls: vec![],
            usage: Some((10, 2)),
            interrupted: false,
        }
    }

    fn recording() -> ModelProfile {
        let mut replies = vec![];
        for i in 0..3 {
            for (name, args) in [
                ("grep", r#"{"query":"fn answer"}"#),
                ("read", r#"{"handle":"$last","count":1}"#),
            ] {
                replies.push(Response {
                    text: String::new(),
                    calls: vec![(format!("{name}{i}"), name.into(), args.into())],
                    ..answer()
                });
            }
        }
        replies.push(answer());
        ModelProfile::Recorded(replies)
    }

    #[tokio::test]
    async fn resume_at_tool_checkpoint_and_replay_all_usage_without_another_turn() {
        let (_temp, root, state) = workspace();
        let child = Session::open(OpenOptions {
            root: root.clone(),
            state_dir: state.clone(),
            target: Target::New,
            allowed: files(),
            allow_directories: false,
            profile: recording(),
            pause_after_tool: true,
        })
        .await
        .unwrap();
        let id = child.id();
        let handle = child.handle();
        handle
            .submit(
                ASK,
                Command::Ask {
                    text: QUESTION.into(),
                },
            )
            .await
            .unwrap();
        let mut events = handle.subscribe(None);
        loop {
            match events.next().await.unwrap().unwrap().change {
                Change::ToolSettled { .. } => break,
                Change::Failed { code } => panic!("{code}"),
                _ => {}
            }
        }
        child.shutdown().await.unwrap();
        let run = |question, expected| {
            investigate(
                &root,
                &state,
                files(),
                recording(),
                question,
                expected,
                |_| Ok(()),
            )
        };
        assert!(run("different question", Some(id)).await.is_err());
        assert!(matches!(
            Session::inspect(state.clone(), id).await.unwrap().status,
            Status::Held(_)
        ));
        let report = run(QUESTION, Some(id)).await.unwrap();
        assert!(
            Session::history(state.clone(), id, None)
                .await
                .unwrap()
                .more
        );
        let before = Session::inspect(state.clone(), id).await.unwrap();
        assert!(run(QUESTION, Some(SessionId(id.0 ^ 1))).await.is_err());
        assert!(run("different question", Some(id)).await.is_err());
        for result in [report, run(QUESTION, Some(id)).await.unwrap()] {
            assert_eq!(result.session, id.to_string());
            assert_eq!(result.paths, ["lib.rs"]);
            assert_eq!(result.ranges, vec![("lib.rs".into(), 1, 1); 3]);
            assert_eq!(result.answer, "In lib.rs");
            assert_eq!(
                (result.attempts, result.input_tokens, result.output_tokens),
                (7, 70, 14)
            );
        }
        assert_eq!(Session::inspect(state, id).await.unwrap(), before);
    }

    #[tokio::test]
    async fn no_send_until_pinned_and_no_replacement_for_missing_state() {
        let (_temp, root, state) = workspace();
        let mut pinned = None;
        let result = investigate(&root, &state, files(), recording(), QUESTION, None, |id| {
            pinned = Some(id);
            Err(Error::other("pin unavailable"))
        })
        .await;
        assert!(result.is_err());
        let id = pinned.unwrap();
        assert_eq!(
            Session::inspect(state.clone(), id).await.unwrap().status,
            Status::Idle
        );
        let adopted = investigate(&root, &state, files(), recording(), QUESTION, None, |_| {
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(adopted.session, id.to_string());
        let unpinned = investigate(&root, &state, files(), recording(), QUESTION, None, |_| {
            panic!("must not adopt a child with committed history")
        })
        .await;
        assert!(unpinned.is_err());
        fs::rename(&state, state.with_extension("saved")).unwrap();
        assert!(
            investigate(
                &root,
                &state,
                files(),
                recording(),
                QUESTION,
                Some(id),
                |_| Ok(())
            )
            .await
            .is_err()
        );
        assert!(!state.exists());
    }

    #[tokio::test]
    async fn reject_stale_replay_and_mutation_of_an_uncited_grant() {
        let (_temp, root, state) = workspace();
        let run = |expected| {
            investigate(
                &root,
                &state,
                files(),
                recording(),
                QUESTION,
                expected,
                |_| Ok(()),
            )
        };
        let id = run(None).await.unwrap().session.parse().unwrap();
        let finished = Session::inspect(state.clone(), id).await.unwrap();
        fs::write(root.join("lib.rs"), "fn answer() -> u8 { 42 }\n").unwrap();
        assert!(run(Some(id)).await.is_err());
        assert_eq!(Session::inspect(state.clone(), id).await.unwrap(), finished);

        let note = root.join("note.txt");
        fs::write(&note, "before").unwrap();
        let outcome = investigate(
            &root,
            &state.with_extension("second"),
            vec!["lib.rs".into(), "note.txt".into()],
            recording(),
            QUESTION,
            None,
            |_| fs::write(&note, "after"),
        )
        .await;
        assert_eq!(
            outcome.unwrap_err().to_string(),
            "child file grants changed during inspection"
        );
    }

    fn guest(source: &str) -> ModelProfile {
        let args = serde_json::json!({"source": source}).to_string();
        ModelProfile::Recorded(vec![
            Response {
                text: String::new(),
                calls: vec![("read".into(), "fabric_exec".into(), args)],
                ..answer()
            },
            answer(),
        ])
    }

    #[tokio::test]
    async fn guest_read_must_be_returned_even_on_replay() {
        let (_temp, root, state) = workspace();
        let hidden = r#"{
            let f = kaji.file("lib.rs").await?;
            kaji.read_at(f, 1, 1).await?;
            Ok(true)
        }"#;
        let mut expected = None;
        for _ in 0..2 {
            let outcome = investigate(
                &root,
                &state,
                files(),
                guest(hidden),
                QUESTION,
                expected,
                |id| {
                    expected = Some(id);
                    Ok(())
                },
            )
            .await;
            assert_eq!(
                outcome.unwrap_err().to_string(),
                "missing current source-backed answer"
            );
        }
        let head = Session::inspect(state, expected.unwrap()).await.unwrap();
        assert!(matches!(head.status, Status::Finished(_)));
        assert!(
            head.recent
                .iter()
                .any(|event| matches!(event.change, Change::Source { .. }))
        );
    }

    #[tokio::test]
    async fn nested_guest_result_cites_only_the_exact_page_returned() {
        let (_temp, root, state) = workspace();
        let text = "// header\nfn answer() {}\n// trailing\n";
        for file in ["lib.rs", "other.rs"] {
            fs::write(root.join(file), text).unwrap();
        }
        let source = r#"{
            let ignored = kaji.file("other.rs").await?;
            kaji.read_at(ignored, 2, 2).await?;
            let f = kaji.file("lib.rs").await?;
            let page = kaji.read_at(f, 2, 2).await?;
            Ok((true, page))
        }"#;
        let report = investigate(
            &root,
            &state,
            vec!["lib.rs".into(), "other.rs".into()],
            guest(source),
            QUESTION,
            None,
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert_eq!(report.paths, ["lib.rs"]);
        assert_eq!(report.ranges, [("lib.rs".into(), 2, 3)]);
    }

    #[tokio::test]
    async fn uncertain_failed_and_unsourced_turns_never_send_again() {
        for replies in [
            vec![Response {
                interrupted: true,
                ..answer()
            }],
            vec![],
            vec![answer()],
        ] {
            let (_temp, root, state) = workspace();
            let profile = || ModelProfile::Recorded(replies.clone());
            let mut pinned = None;
            let result = investigate(&root, &state, files(), profile(), QUESTION, None, |id| {
                pinned = Some(id);
                Ok(())
            })
            .await;
            assert!(result.is_err());
            let id = pinned.unwrap();
            let before = Session::inspect(state.clone(), id).await.unwrap();
            match replies.first() {
                Some(reply) if reply.interrupted => {
                    assert!(matches!(before.status, Status::Uncertain(_)))
                }
                None => assert!(matches!(before.status, Status::Held(_))),
                _ => assert!(matches!(before.status, Status::Finished(_))),
            }
            assert!(
                investigate(
                    &root,
                    &state,
                    files(),
                    profile(),
                    QUESTION,
                    Some(id),
                    |_| Ok(())
                )
                .await
                .is_err()
            );
            assert_eq!(Session::inspect(state, id).await.unwrap(), before);
        }
    }
}
