use super::*;
use crate::{fix::team, session::Response};
use serde_json::json;
use std::{env, process::Command};
use tokio_util::sync::CancellationToken;

fn replies(answer: serde_json::Value) -> Vec<Response> {
    let code = r#"{ let f = kaji.file("file").await?; Ok(kaji.read_at(f,1,1).await?) }"#;
    vec![
        Response {
            text: String::new(),
            calls: vec![(
                "read".into(),
                "fabric_exec".into(),
                json!({"source":code}).to_string(),
            )],
            usage: Some((30, 20)),
            interrupted: false,
        },
        Response {
            text: answer.to_string(),
            calls: vec![],
            usage: Some((50, 20)),
            interrupted: false,
        },
    ]
}

fn recorded() -> Task {
    Task {
        goal: "Correct the label".into(),
        files: vec!["file".into()],
        editable: vec!["file".into()],
        argv: vec![
            "/usr/bin/grep".into(),
            "-qx".into(),
            "right".into(),
            "file".into(),
        ],
        models: Models::Recorded {
            lead: replies(json!({"file":"file","change":"Use right","review":"Check the label."})),
            edit: json!({"before":"wrong","after":"right"}).to_string(),
            reviewer: replies(json!({"approved":true,"reason":"Correct label."})),
        },
    }
}

#[test]
fn live_plan_must_fund_both_investigations_and_the_edit() {
    for (guest, minimum) in [(true, 5), (false, 7)] {
        for slots in 1..=8 {
            let models: Models = serde_json::from_value(json!({"route":"zro","options":{
                "revision":"deepseek-v4.1-flash-1214", "account":"test",
                "max_cost_microusd":slots*10,"request_bound_microusd":10,
                "approved_non_thinking_tools":true,"guest":guest
            }}))
            .unwrap();
            assert_eq!(models.binding().is_ok(), slots >= minimum);
        }
    }
}

#[tokio::test]
async fn reviewer_receives_the_goal_and_changed_range_without_lead_guidance() {
    check_reviewer_prompt(false).await;
    check_reviewer_prompt(true).await;
}

async fn check_reviewer_prompt(legacy: bool) {
    use crate::session::{OpenOptions, Session};
    let (tmp, repo) = workflow::tests::fixture();
    let dir = tmp.path().join("work");
    let mut task = recorded();
    let Models::Recorded { lead, .. } = &mut task.models else {
        unreachable!()
    };
    let rationale = "PRIVATE_LEAD_RATIONALE";
    let question = "PRIVATE_LEAD_QUESTION";
    lead[1].text = json!({"file":"file","change":rationale,"review":question}).to_string();
    let work = plan(&repo, &dir, task).unwrap();
    assert!(work.plan.neutral_review);
    let (work, dir) = if legacy {
        // Simulate a separate journal created before the prompt change.
        let dir = tmp.path().join("legacy");
        let mut store = Store::acquire(&dir, PROFILE, Some(Target::New)).unwrap();
        let mut old = serde_json::to_value(&work.plan).unwrap();
        old.as_object_mut().unwrap().remove("neutral_review");
        old["session"] = json!(store.incarnation().to_string());
        store.append(0, &serde_json::to_vec(&old).unwrap()).unwrap();
        drop(store);
        (show(&dir).unwrap(), dir)
    } else {
        (work, dir)
    };
    let reviewed = run(&dir, &work.authorization).await.unwrap();
    let [
        ..,
        Event::Reviewing { session },
        Event::Reviewed { reviewer, .. },
    ] = reviewed.events.as_slice()
    else {
        panic!("missing pinned reviewer");
    };
    assert_eq!(session, &reviewer.session);
    let task = reviewed.plan.task;
    let options = OpenOptions {
        root: dir.join("draft/fix/tree"),
        state_dir: dir.join("reviewer"),
        target: Target::Existing(session.parse().unwrap()),
        allowed: task.files,
        allow_directories: false,
        profile: task.models.inspector(true),
        pause_after_tool: false,
    };
    let context = Session::context(options, 256 * 1024, None).await.unwrap();
    let input: serde_json::Value = serde_json::from_slice(&context.input).unwrap();
    let user = input["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "user")
        .unwrap();
    let prompt = user["content"].as_str().unwrap();
    assert!(prompt.contains(&task.goal));
    assert!(prompt.contains(r#""file""#) && prompt.contains("[1,1]"));
    let wire = std::str::from_utf8(&context.input).unwrap();
    assert!(!wire.contains(rationale));
    assert_eq!(wire.contains(question), legacy);
    assert_eq!(wire.contains("without introducing a regression"), !legacy);
}

#[tokio::test]
async fn interrupted_discard_resumes_only_the_original_decision() {
    if let Some(path) = env::var_os("KAJI_WORK_DIR") {
        discard(Path::new(&path), &env::var("KAJI_WORK_DISCARD").unwrap()).unwrap();
        panic!("did not interrupt discard");
    }
    let (tmp, repo) = workflow::tests::fixture();
    let dir = tmp.path().join("work");
    let work = plan(&repo, &dir, recorded()).unwrap();
    let reviewed = run(&dir, &work.authorization).await.unwrap();
    let digest = &reviewed.digest;
    // Stop after parent intent, child discard and child cleanup in turn.
    for (key, cut, revision) in [
        ("KAJI_TEST_CUT", "after-9", 7),
        ("KAJI_TEST_CUT", "after-8", 8),
        ("KAJI_WORK_CUT", "discarded", 9),
    ] {
        let out = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "fix::work::tests::interrupted_discard_resumes_only_the_original_decision",
            ])
            .env("KAJI_WORK_DIR", &dir)
            .env("KAJI_WORK_DISCARD", digest)
            .env(key, cut)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(71), "{cut} {out:?}");
        let pending = show(&dir).unwrap();
        assert_eq!(pending.events.len(), 8);
        assert_eq!(pending.fix.unwrap().revision, revision);
        assert!(accept(&dir, digest).is_err());
        assert!(discard(&dir, &pending.digest).is_err());
    }
    let done = discard(&dir, digest).unwrap();
    assert_eq!(done.events.len(), 9);
    assert!(done.accepted_patch().is_err());
    assert!(!dir.join("draft/fix/tree").exists());
    assert_eq!(discard(&dir, digest).unwrap().digest, done.digest);
}

#[tokio::test]
async fn restart_at_each_child_boundary_keeps_one_edit_and_one_test_pair() {
    if let Some(path) = env::var_os("KAJI_WORK_DIR") {
        let dir = Path::new(&path);
        let work = show(dir).unwrap();
        if let Ok(digest) = env::var("KAJI_WORK_ACCEPT") {
            accept(dir, &digest).unwrap();
        } else {
            run(dir, &work.authorization).await.unwrap();
        }
        panic!("did not reach the requested boundary");
    }
    for mode in [EditScope::Single, EditScope::Batch, EditScope::Files] {
        restart_work(mode, false).await;
    }
    restart_work(EditScope::Files, true).await;
}

async fn restart_work(mode: EditScope, gated: bool) {
    let (tmp, repo) = if mode == EditScope::Files {
        workflow::tests::fixture_with_extra()
    } else {
        workflow::tests::fixture()
    };
    let dir = tmp.path().join("work");
    let mut task = recorded();
    let Models::Recorded {
        lead,
        edit,
        reviewer,
    } = &mut task.models
    else {
        unreachable!()
    };
    if mode == EditScope::Files {
        task.files.push("extra".into());
        task.editable = task.files.clone();
        let code = r#"{ let a = kaji.file("file").await?; let b = kaji.file("extra").await?; Ok([kaji.read_at(a,1,1).await?,kaji.read_at(b,1,1).await?]) }"#;
        lead[0].calls[0].2 = json!({"source":code}).to_string();
        reviewer[0].calls = lead[0].calls.clone();
        lead[1].text =
            json!({"files":task.files,"change":"Correct both labels","review":"Check both."})
                .to_string();
        *edit = json!({"files":[[{"before":"wrong","after":"right"}],[{"before":"old","after":"new"}]]}).to_string();
    } else if mode == EditScope::Batch {
        *edit = json!({"edits":[
            {"before":"wr","after":"ri"},
            {"before":"ong","after":"ght"}
        ]})
        .to_string();
    }
    let board = tmp.path().join("board");
    let work = if mode == EditScope::Files {
        let init = team::create(
            &board,
            serde_json::from_value(json!({
                "id":"start","lead":"lee","peers":["ada"],"attempts":1,
                "tasks":[{"id":"a","requires":[]}]
            }))
            .unwrap(),
        )
        .unwrap();
        for (expected, actor, action) in [
            (
                1,
                "lee",
                json!({"type":"limit_models","budget":{"requests":17,"cost_microusd":0}}),
            ),
            (2, "ada", json!({"type":"claim","task":"a"})),
        ] {
            team::send(
                &board,
                team::Request {
                    id: actor.to_owned(),
                    board: init.board.clone(),
                    expected,
                    actor: actor.to_owned(),
                    action: serde_json::from_value(action).unwrap(),
                },
            )
            .unwrap();
        }
        if gated {
            plan_for_team_approval(&repo, &dir, task, mode, &board, "a")
        } else {
            plan_for_team(&repo, &dir, task, mode, &board, "a")
        }
    } else {
        plan_with_mode(&repo, &dir, task, mode.mode())
    }
    .unwrap();
    let revoked = CancellationToken::new();
    revoked.cancel();
    assert!(
        run_with_revocation(&dir, &work.authorization, revoked)
            .await
            .is_err()
    );
    assert!(!dir.join("lead").exists());
    if mode == EditScope::Files {
        assert_eq!(team::show(&board).unwrap().revision, 3);
    }
    let cut = |stage: &str, accept: Option<&str>| {
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.args([
            "--exact",
            concat!(
                module_path!(),
                "::restart_at_each_child_boundary_keeps_one_edit_and_one_test_pair"
            )
            .split_once("::")
            .unwrap()
            .1,
            "--nocapture",
        ])
        .env("KAJI_WORK_DIR", &dir)
        .env("KAJI_WORK_CUT", stage);
        if stage == "after-10" {
            cmd.env("KAJI_TEST_CUT", stage);
        }
        if let Some(digest) = accept {
            cmd.env("KAJI_WORK_ACCEPT", digest);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(71), "{stage} {out:?}");
    };
    let send = |actor: &str, action| {
        let state = team::show(&board).unwrap();
        team::send(
            &board,
            team::Request {
                id: format!("step-{}", state.revision),
                board: state.board,
                expected: state.revision,
                actor: actor.into(),
                action: serde_json::from_value(action).unwrap(),
            },
        )
        .unwrap()
    };
    for (i, stage) in [
        "investigating",
        "assigned",
        "drafted",
        "proposed",
        "verified",
        "reviewing",
        "reviewed",
    ]
    .iter()
    .enumerate()
    {
        if gated && *stage == "verified" {
            let pending = run(&dir, &work.authorization).await.unwrap();
            let (_, digest) = proposal(&pending.events).unwrap();
            let plan = send(
                "ada",
                json!({"type":"plan","task":"a","epoch":1,"text":"Check labels",
                "fix_dir":dir.join("draft/fix"),"digest":digest}),
            );
            send(
                "lee",
                json!({"type":"approve","task":"a","epoch":1,"plan":plan.revision}),
            );
            cut("team_approved", None);
            assert_eq!(show(&dir).unwrap().digest, pending.digest);
        }
        cut(stage, None);
        let pinned = gated && i >= 4;
        assert_eq!(show(&dir).unwrap().events.len(), i + usize::from(pinned));
        // The cut is before the parent commit, after any child effects.
        let observed = usage(&dir).await.unwrap();
        assert_eq!(
            observed.total.reservations,
            [0, 2, 2, 3, 3, 3, 5][i],
            "{stage}"
        );
        assert_eq!(observed.total.outstanding, 0);
        if mode == EditScope::Files {
            let current = team::show(&board).unwrap();
            assert_eq!(current.revision, if pinned { 6 } else { 4 });
            assert_eq!(current.remaining_models.unwrap().requests, 0);
        }
    }
    let reviewed = run(&dir, &work.authorization).await.unwrap();
    let digest = &reviewed.digest;
    assert_eq!(reviewed.events.len(), 7 + usize::from(gated));
    if gated {
        // Exit after the parent intent, then recover the outstanding child.
        cut("after-10", Some(digest));
        assert!(matches!(
            show(&dir).unwrap().events.last(),
            Some(Event::Accepting { .. })
        ));
    }
    cut("accepted", Some(digest));
    let pending = show(&dir).unwrap();
    assert_eq!(usage(&dir).await.unwrap().total.reservations, 5);
    assert!(pending.accepted_patch().is_err());
    assert!(pending.fix.unwrap().accepted_patch().is_ok());
    if gated {
        // No new effect is required once the child accepted. A later board
        // release cannot prevent recovery of that existing receipt.
        send("lee", json!({"type":"release","task":"a","epoch":1}));
    }
    let accepted = accept(&dir, digest).unwrap();
    let patch = accepted.accepted_patch().unwrap();
    assert!(patch.contains("-wrong\n+right\n"));
    assert_eq!(patch.contains("-old\n+new\n"), mode == EditScope::Files);
    assert_eq!(accept(&dir, digest).unwrap().digest, accepted.digest);
    assert_eq!(accepted.events.len(), 9 + usize::from(gated));
    let steps = accepted.fix.unwrap();
    assert!(matches!(
        steps.steps(),
        [
            Step::Preparing { .. },
            Step::Proposed { .. },
            Step::TestingBase,
            Step::Baseline { .. },
            Step::Applying,
            Step::TestingCandidate,
            Step::Candidate { .. },
            Step::Accepted
        ]
    ));
    let (_, rows) = Store::inspect(&dir.join("draft"), "kaji/edit/1").unwrap();
    assert_eq!(rows.len(), 3);
    for role in ["lead", "reviewer"] {
        let v = serde_json::to_value(show(&dir).unwrap()).unwrap();
        let result = v["events"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|e| e.get(role))
            .unwrap();
        assert_eq!(result["attempts"], 2);
        assert_eq!(result["input_tokens"], 80);
    }
}
