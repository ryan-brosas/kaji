use kaji_runtime::session::{Change, CommandId, Revision, Session, SessionId, Target, TurnId};
use serde_json::Value;
use std::path::Path;

async fn trace(state: &Path, id: SessionId, mode: &str) -> Vec<(Revision, Option<TurnId>, Change)> {
    let audit = Session::verify(state.to_owned(), id).await.unwrap();
    let mut changes = Vec::new();
    let mut after = None;
    let mut cursors = Vec::new();
    let mut commands = Vec::new();
    let mut receipts = false;
    loop {
        let page = Session::history(state.to_owned(), id, after).await.unwrap();
        assert_eq!(page.events.last().unwrap().cursor, page.next);
        for event in page.events {
            cursors.push(event.cursor);
            let mut change = event.change;
            match &mut change {
                // Keep links to the original admission across resume.
                Change::Accepted(command) => {
                    assert!(!commands.contains(command));
                    commands.push(*command);
                    *command = CommandId(commands.len() as u128);
                }
                Change::Resumed(command) => {
                    assert_eq!(Some(&*command), commands.last());
                    *command = CommandId(commands.len() as u128);
                }
                Change::ToolSettled { .. } => receipts = true,
                // Follow-ups include fresh, fixed-width handles.
                // Preserve byte counts and compare initial digests exactly.
                Change::Prepared { digest, .. } if receipts => {
                    assert_eq!(digest.len(), 64);
                    assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
                    digest.clear();
                }
                _ => {}
            }
            changes.push((event.revision, event.turn, change));
        }
        assert!(changes.len() <= audit.events);
        if !page.more {
            assert_eq!(page.next, audit.cursor);
            break;
        }
        after = Some(page.next);
    }
    assert_eq!(changes.len(), audit.events);
    assert_eq!(commands.len(), audit.commands);
    let delivery = Session::deliveries(state.to_owned(), id, cursors)
        .await
        .unwrap();
    assert_eq!(delivery.distinct, audit.events);
    assert_eq!(changes.last().unwrap().0, audit.revision);
    if mode == "direct" {
        // Compare the two commits by declaration order, only after checking
        // that every chronological receipt and citation refers to its own file.
        let sources: Vec<_> = changes
            .iter()
            .enumerate()
            .filter_map(|(i, (_, _, c))| matches!(c, Change::Source { .. }).then_some(i))
            .collect();
        let &[i, j] = sources.as_slice() else {
            panic!("expected two direct reads")
        };
        assert_eq!(j, i + 2);
        let last = changes.last().unwrap();
        let Change::Answer { cites, .. } = &last.2 else {
            panic!("missing answer")
        };
        let &[left, right] = cites.as_slice() else {
            panic!("expected two citations")
        };
        assert_ne!(left, right);
        for n in [i, j] {
            let (revision, turn, Change::Source { evidence, path, .. }) = &changes[n] else {
                unreachable!()
            };
            let expected = match path.as_str() {
                "src/main.rs" => left,
                "tests/cli.rs" => right,
                _ => panic!("unexpected source {path}"),
            };
            assert_eq!(*evidence, expected);
            assert_eq!(last.1, *turn);
            assert_eq!(
                changes[n - 1],
                (*revision, *turn, Change::ToolSettled { evidence: expected })
            );
        }
        let (prefix, tail) = changes.split_at_mut(j);
        if let (Change::Source { evidence: a, .. }, Change::Source { evidence: b, .. }) =
            (&mut prefix[i].2, &mut tail[0].2)
        {
            assert_ne!(a, b);
            if *a == right {
                std::mem::swap(a, b);
                std::mem::swap(&mut prefix[i].2, &mut tail[0].2);
                let Change::Answer { cites, .. } = &mut tail.last_mut().unwrap().2 else {
                    unreachable!()
                };
                cites.swap(0, 1);
            }
        }
    }
    // Only the last pair runs concurrently. Both ordinals must settle
    // together after their grant. Keep the two original commit positions.
    if let Some(i) = changes
        .iter()
        .position(|(_, _, change)| matches!(change, Change::GuestWaiting { charged: 4 }))
    {
        let pair = &mut changes[i + 1..=i + 2];
        match (&pair[0].2, &pair[1].2) {
            (Change::GuestSettled { ordinal: 2 }, Change::GuestSettled { ordinal: 3 }) => {}
            (Change::GuestSettled { ordinal: 3 }, Change::GuestSettled { ordinal: 2 }) => {
                pair[0].2 = Change::GuestSettled { ordinal: 2 };
                pair[1].2 = Change::GuestSettled { ordinal: 3 };
            }
            _ => panic!("incomplete joined read: {pair:?}"),
        }
    }
    changes
}

// The unfolded last request includes every earlier call and result.
// Rename only handles issued in these pages, including their later uses.
async fn context(root: &Path, state: &Path, id: SessionId, mode: &str) -> String {
    let opts = super::embedded::options(root, state, mode, Target::Existing(id));
    let projection = Session::context(opts, 256 * 1024, None).await.unwrap();
    assert!(projection.fold.is_none());
    let mut input = String::from_utf8(projection.input).unwrap();
    let request: Value = serde_json::from_str(&input).unwrap();
    let mut handles = Vec::new();
    for message in request["messages"].as_array().unwrap() {
        if message["role"] == "tool" {
            let result: Value = serde_json::from_str(message["content"].as_str().unwrap()).unwrap();
            let pages = if mode == "guest" {
                result["Ok"].as_array().unwrap().as_slice()
            } else {
                std::slice::from_ref(&result)
            };
            for page in pages {
                let span = page["items"][0]["handle"].as_str().unwrap();
                if mode == "direct"
                    && let Some(text) = page["text"].as_str()
                {
                    let source = &page["items"][0];
                    let bytes = std::fs::read(root.join(source["path"].as_str().unwrap())).unwrap();
                    let start = source["start"].as_u64().unwrap() as usize;
                    let end = source["end"].as_u64().unwrap() as usize;
                    assert_eq!(text.as_bytes(), &bytes[start..end]);
                }
                for handle in std::iter::once(span).chain(page["next"].as_str()) {
                    assert_eq!(handle.len(), 17);
                    assert!(
                        handle.starts_with('r')
                            && handle[1..].bytes().all(|b| b.is_ascii_hexdigit())
                    );
                    assert!(!handles.iter().any(|h| h == handle));
                    handles.push(handle.to_owned());
                }
            }
        }
    }
    assert_eq!(handles.len(), if mode == "guest" { 4 } else { 6 });
    for (index, handle) in handles.iter().enumerate() {
        input = input.replace(&format!(r#"\"{handle}\""#), &format!(r#"\"slot-{index}\""#));
    }
    input
}

pub(super) fn check(root: &Path, state: &Path, id: &str, mode: &str, interrupt: bool) {
    let rust = tempfile::tempdir().unwrap();
    let other = rust.path().join("state");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let embedded = super::embedded::run(root, &other, mode, interrupt).await;
            let id = id.parse().unwrap();
            let actual_context = context(root, state, id, mode).await;
            let expected_context = context(root, &other, embedded, mode).await;
            let actual = trace(state, id, mode).await;
            let expected = trace(&other, embedded, mode).await;
            assert_eq!(actual.len(), expected.len(), "{mode} {interrupt}");
            for (index, (cli, api)) in actual.iter().zip(&expected).enumerate() {
                assert_eq!(cli, api, "{mode} interrupt={interrupt} event {index}");
            }
            assert!(
                actual_context == expected_context,
                "different model inputs for {mode}, interrupt={interrupt}"
            );
        });
}
