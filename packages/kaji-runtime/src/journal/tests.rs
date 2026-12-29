use super::*;

fn ask(journal: &mut Journal) -> TurnId {
    journal
        .submit(
            CommandId(1),
            Command::Ask {
                text: "question".into(),
            },
        )
        .unwrap()
        .turn
        .unwrap()
}

#[test]
fn response_binding_requires_a_unique_live_preparation_and_tracks_the_reservation() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    let digest = [0x71; 32];
    let mut bare = journal.clone();
    bare.reserve(turn, 1).unwrap();
    assert_eq!(bare.bind_response(turn, 1, digest), Err(Error::Conflict));
    journal
        .prepared(turn, 1, (4, "body".into()), Default::default(), None, None)
        .unwrap();
    let reserved = journal.outstanding().unwrap().unwrap().reserved_cursor;
    assert_eq!(
        journal.bind_response(TurnId(99), 1, digest),
        Err(Error::Conflict)
    );
    assert_eq!(journal.bind_response(turn, 2, digest), Err(Error::Conflict));
    journal.bind_response(turn, 1, digest).unwrap();
    let saved = journal.snapshot();
    for duplicate in [digest, [0x72; 32]] {
        assert_eq!(
            journal.bind_response(turn, 1, duplicate),
            Err(Error::Conflict)
        );
    }
    let rate = crate::session::Http429::observed(None, std::time::UNIX_EPOCH);
    assert_eq!(journal.http_429(turn, rate), Err(Error::Conflict));
    assert_eq!(journal.not_sent(turn, 1), Err(Error::Conflict));
    assert_eq!(journal.snapshot(), saved);
    let mut stopped = journal.clone();
    stopped
        .submit(CommandId(9), Command::Stop { turn })
        .unwrap();
    assert_eq!(stopped.not_sent(turn, 1), Err(Error::Conflict));
    let full = journal.trace_json(None, None).unwrap();
    let trace: serde_json::Value = serde_json::from_slice(&full).unwrap();
    assert_eq!(trace["events"][3]["kind"], "response_bound");
    assert_eq!(trace["events"][3]["links"], serde_json::json!([2]));
    assert!(trace["events"][3].get("digest").is_none());
    let page = journal.trace_json(Some(&reserved), None).unwrap();
    let trace: serde_json::Value = serde_json::from_slice(&page).unwrap();
    assert_eq!(trace["events"][1]["links"], serde_json::json!([null]));
    journal.recover();
    journal
        .submit(
            CommandId(2),
            Command::ReplaceUncertain {
                turn,
                attempt: 1,
                expected: journal.head(),
            },
        )
        .unwrap();
    journal
        .prepared(turn, 2, (4, "body".into()), Default::default(), None, None)
        .unwrap();
    assert_eq!(
        journal.outstanding().unwrap().unwrap().response_digest,
        None
    );
    assert_eq!(journal.bind_response(turn, 1, digest), Err(Error::Conflict));
    journal.recover();
    assert_eq!(journal.bind_response(turn, 2, digest), Err(Error::Conflict));
}

#[test]
fn not_sent_requires_the_current_uninterrupted_reservation() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    assert_eq!(journal.not_sent(turn, 1), Err(Error::Conflict));
    journal.reserve(turn, 1).unwrap();
    let before = journal.snapshot();
    assert_eq!(journal.not_sent(turn, 2), Err(Error::Conflict));
    assert_eq!(journal.not_sent(TurnId(2), 1), Err(Error::Conflict));
    assert_eq!(journal.snapshot(), before);

    let mut stopped = journal.clone();
    stopped.not_sent(turn, 1).unwrap();
    assert_eq!(stopped.not_sent(turn, 1), Err(Error::Conflict));

    journal
        .submit(
            CommandId(2),
            Command::FollowUp {
                text: "queued".into(),
            },
        )
        .unwrap();
    assert_eq!(journal.not_sent(turn, 1), Err(Error::Conflict));
    journal
        .submit(CommandId(3), Command::Stop { turn })
        .unwrap();
    assert_eq!(journal.not_sent(turn, 1), Err(Error::Conflict));
    journal.recover();
    assert_eq!(journal.not_sent(turn, 1), Err(Error::Conflict));
    assert_eq!(journal.snapshot().status, Status::Uncertain(turn));
    assert_eq!(journal.outstanding().unwrap().unwrap().attempt, 1);
}

#[test]
fn retained_turn_sees_only_the_state_at_dispatch() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    let dispatched = Arc::clone(&journal.turn);
    journal
        .prepared(
            turn,
            1,
            (42, "digest".into()),
            Default::default(),
            None,
            None,
        )
        .unwrap();
    assert_eq!(dispatched.attempts, 0);
    assert_eq!(journal.turn.attempts, 1);
}

#[test]
fn replay_uses_the_original_receipt_before_comparing_heads() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    journal.hold();
    let expected = journal.snapshot().revision;
    let resume = Command::Resume { turn, expected };
    let receipt = journal.submit(CommandId(2), resume.clone()).unwrap();
    journal.settle(turn, Ok("done".into()));
    let finished = journal.snapshot();
    assert_eq!(journal.execution_receipt(), Some(receipt.clone()));
    assert_eq!(
        journal.submit(CommandId(2), resume.clone()),
        Ok(receipt.clone())
    );
    assert_eq!(journal.submit(CommandId(3), resume), Err(Error::Conflict));
    let changed = Command::Resume {
        turn,
        expected: finished.revision,
    };
    assert_eq!(journal.submit(CommandId(2), changed), Err(Error::Conflict));
    assert_eq!(journal.snapshot(), finished);
    let accepted = &finished.recent[2];
    let resumed = journal.next(Some(&accepted.cursor)).unwrap().unwrap();
    assert_eq!(accepted.revision, resumed.revision);
    assert_eq!(resumed.change, Change::Resumed(CommandId(2)));
    assert_eq!(resumed.cursor, receipt.cursor);
}

#[test]
fn steering_at_a_revision_rejects_stale_competitors_and_replays_by_id() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    let before = journal.snapshot();
    let pending = journal.pending_inputs();
    let steer = |expected, text: &str| Command::SteerAt {
        turn,
        expected,
        text: text.into(),
    };

    assert_eq!(
        journal.submit(CommandId(2), steer(Revision(0), "stale")),
        Err(Error::Conflict)
    );
    assert_eq!(journal.snapshot(), before);
    assert_eq!(journal.pending_inputs(), pending);
    assert_eq!(journal.receipt(CommandId(2)), None);

    let first = steer(before.revision, "first");
    let second = steer(before.revision, "second");
    let receipt = journal.submit(CommandId(2), first.clone()).unwrap();
    let accepted = journal.snapshot();
    let pending = journal.pending_inputs();
    assert_eq!(pending.steering, [CommandId(2)]);
    assert_eq!(journal.submit(CommandId(3), second), Err(Error::Conflict));
    assert_eq!(journal.receipt(CommandId(3)), None);
    assert_eq!(journal.snapshot(), accepted);
    assert_eq!(journal.pending_inputs(), pending);

    journal
        .submit(
            CommandId(3),
            Command::FollowUp {
                text: "later".into(),
            },
        )
        .unwrap();
    let advanced = journal.snapshot();
    assert_eq!(journal.submit(CommandId(2), first), Ok(receipt));
    assert_eq!(
        journal.submit(CommandId(2), steer(advanced.revision, "first")),
        Err(Error::Conflict)
    );
    assert_eq!(
        journal.submit(
            CommandId(2),
            Command::Steer {
                turn,
                text: "first".into(),
            },
        ),
        Err(Error::Conflict)
    );
    assert_eq!(journal.snapshot(), advanced);
}

#[test]
fn checked_follow_up_retries_the_turnless_receipt_after_promotion() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    let before = journal.snapshot();
    let pending = journal.pending_inputs();
    let follow = |turn, expected| Command::FollowUpAt {
        turn,
        expected,
        text: "next".into(),
    };
    for (id, command) in [
        (2, follow(turn, Revision(0))),
        (3, follow(TurnId(turn.0 + 1), before.revision)),
    ] {
        assert_eq!(journal.submit(CommandId(id), command), Err(Error::Conflict));
        assert_eq!(journal.receipt(CommandId(id)), None);
        assert_eq!(journal.snapshot(), before);
        assert_eq!(journal.pending_inputs(), pending);
    }

    let command = follow(turn, before.revision);
    let receipt = journal.submit(CommandId(2), command.clone()).unwrap();
    assert_eq!(receipt.turn, None);
    journal
        .submit(
            CommandId(3),
            Command::FollowUp {
                text: "later".into(),
            },
        )
        .unwrap();
    assert_eq!(
        journal.pending_inputs().follow_ups,
        [CommandId(2), CommandId(3)]
    );
    let advanced = journal.snapshot();
    assert_eq!(
        journal.submit(CommandId(2), command.clone()),
        Ok(receipt.clone())
    );
    assert_eq!(journal.snapshot(), advanced);

    journal.settle(turn, Ok("done".into()));
    let (next, text) = journal.running().unwrap();
    assert_ne!(next, turn);
    assert_eq!(text, "next");
    assert_eq!(journal.pending_inputs().follow_ups, [CommandId(3)]);
    let promoted = journal.snapshot();
    let [.., answer, event] = promoted.recent.as_slice() else {
        panic!("missing answer and promotion");
    };
    assert!(matches!(&answer.change, Change::Answer { text, .. } if text == "done"));
    assert_eq!(answer.turn, Some(turn));
    assert_eq!(event.change, Change::Promoted(CommandId(2)));
    assert_eq!(event.turn, Some(next));
    assert_eq!(answer.revision, event.revision);
    assert_eq!(journal.execution_receipt(), Some(receipt.clone()));
    assert_eq!(
        journal.submit(CommandId(4), follow(turn, promoted.revision)),
        Err(Error::Conflict)
    );
    assert_eq!(journal.receipt(CommandId(4)), None);
    assert_eq!(journal.submit(CommandId(2), command), Ok(receipt.clone()));
    assert_eq!(journal.receipt(CommandId(2)), Some(receipt));
    assert_eq!(journal.snapshot(), promoted);
    journal.settle(next, Ok("answered".into()));
    let answer = &journal.events[journal.events.len() - 2];
    assert_eq!(answer.turn, Some(next));
    assert_eq!(
        journal.branch_prompt(&answer.cursor, "branch").unwrap(),
        "next\nbranch"
    );
}

#[test]
fn execution_lookup_survives_the_recent_event_window() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    for n in 0..RECENT_LIMIT {
        journal
            .submit(
                CommandId(n as u128 + 2),
                Command::Steer {
                    turn,
                    text: "later".into(),
                },
            )
            .unwrap();
    }
    journal.hold();
    assert!(
        journal
            .snapshot()
            .recent
            .iter()
            .all(|e| e.change != Change::Accepted(CommandId(1)))
    );
    assert_eq!(journal.execution_receipt().unwrap().command, CommandId(1));
}

#[test]
fn stopping_suppresses_late_answers_and_holds_the_queue() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    let queued = journal
        .submit(
            CommandId(2),
            Command::FollowUp {
                text: "later".into(),
            },
        )
        .unwrap();
    assert_eq!(queued.turn, None);
    let stop = Command::Stop { turn };
    let receipt = journal.submit(CommandId(3), stop.clone()).unwrap();
    assert!(journal.is_stopping());
    assert_eq!(journal.running(), None);
    assert_eq!(journal.submit(CommandId(3), stop.clone()), Ok(receipt));
    assert_eq!(journal.submit(CommandId(4), stop.clone()), Err(Error::Busy));
    journal.settle(turn, Ok("late".into()));
    let held = journal.snapshot();
    assert_eq!(held.status, Status::Held(turn));
    assert_eq!(held.recent.last().unwrap().change, Change::Stopped);
    assert_eq!(journal.execution_receipt(), journal.receipt(CommandId(1)));
    journal
        .submit(
            CommandId(4),
            Command::Resume {
                turn,
                expected: held.revision,
            },
        )
        .unwrap();
    journal.settle(turn, Ok("done".into()));
    let (next, text) = journal.running().unwrap();
    assert_ne!(next, turn);
    assert_eq!(text, "later");
    assert_eq!(journal.execution_receipt(), Some(queued.clone()));
    assert_eq!(journal.receipt(CommandId(2)), Some(queued));
    assert_eq!(journal.submit(CommandId(5), stop), Err(Error::Conflict));
    journal.settle(turn, Ok("duplicate".into()));
    assert_eq!(journal.snapshot().status, Status::Running(next));
    assert_eq!(
        journal
            .events
            .iter()
            .filter(|row| matches!(row.change, Change::Answer { .. }))
            .count(),
        1
    );
}

#[test]
fn steering_is_consumed_once_per_boundary_before_follow_ups() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    for (id, text) in [(2, "one"), (3, "two")] {
        journal
            .submit(
                CommandId(id),
                Command::Steer {
                    turn,
                    text: text.into(),
                },
            )
            .unwrap();
    }
    journal
        .submit(
            CommandId(4),
            Command::FollowUp {
                text: "next".into(),
            },
        )
        .unwrap();
    journal.settle(turn, Ok("stale".into()));
    assert_eq!(journal.running(), Some((turn, "question\none".into())));
    journal.settle(turn, Ok("stale".into()));
    assert_eq!(journal.running(), Some((turn, "question\none\ntwo".into())));
    journal.settle(turn, Ok("final".into()));
    assert_eq!(journal.running().unwrap().1, "next");
}

#[test]
fn failed_work_holds_follow_ups_and_queue_capacity_does_not_block_retries() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    let follow = Command::FollowUp {
        text: "later".into(),
    };
    for id in 2..2 + QUEUE_LIMIT as u128 {
        journal.submit(CommandId(id), follow.clone()).unwrap();
    }
    assert_eq!(
        journal.submit(CommandId(100), follow.clone()),
        Err(Error::Busy)
    );
    assert!(journal.receipt(CommandId(100)).is_none());
    assert!(journal.submit(CommandId(2), follow).is_ok());
    journal.settle(turn, Err("offline".into()));
    assert_eq!(journal.snapshot().status, Status::Held(turn));
    assert_eq!(journal.snapshot().recent.len(), RECENT_LIMIT);
}

#[test]
fn cursors_are_exclusive_and_scoped_to_one_feed_incarnation() {
    let mut journal = Journal::new(SessionId(1));
    let empty = journal.snapshot().cursor;
    ask(&mut journal);
    let first = journal.next(None).unwrap().unwrap();
    assert_eq!(journal.next(Some(&empty)), Ok(Some(first.clone())));
    assert_eq!(journal.next(Some(&first.cursor)), Ok(None));
    let forged = Cursor(format!(
        "0.{}",
        first.cursor.as_str().split_once('.').unwrap().1
    ));
    assert_eq!(journal.next(Some(&forged)), Err(Error::ExpiredCursor));
    for session in [SessionId(1), SessionId(2)] {
        let mut other = Journal::new(session);
        ask(&mut other);
        assert_eq!(other.next(Some(&first.cursor)), Err(Error::ExpiredCursor));
    }
}

#[test]
fn response_trace_preserves_event_bytes_and_reservation_link() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    journal
        .prepared(turn, 1, (4, "body".into()), Default::default(), None, None)
        .unwrap();
    journal.bind_response(turn, 1, [0x71; 32]).unwrap();
    let full = journal.trace_json(None, None).unwrap();
    let rows = concat!(
        r#"[{"seq":1,"commit":1,"turn":1,"kind":"accepted"},"#,
        r#"{"seq":2,"commit":2,"turn":1,"kind":"reserved"},"#,
        r#"{"seq":3,"commit":2,"turn":1,"kind":"prepared"},"#,
        r#"{"seq":4,"commit":3,"turn":1,"kind":"response_bound","links":[2]}]"#,
    );
    let expected = format!(
        r#"{{"v":1,"kind":"trace","from_origin":true,"through_head":true,"events":{rows},"blake3":"{}"}}"#,
        blake3::hash(rows.as_bytes()).to_hex()
    );
    assert_eq!(full, expected.as_bytes());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn verified_trace_updates_page_forward_from_the_requested_cursor() {
    use super::writer::{Mutation, Writer};
    use crate::session::Session;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let (writer, mut journal) = Writer::open(dir.clone(), "trace-updates".into())
        .await
        .unwrap();
    let id = journal.id();
    let origin = journal.cursor(0);
    assert_eq!(
        Session::trace_updates(dir.clone(), id, origin.clone()).await,
        Ok(None)
    );

    for index in 0..70_u64 {
        let mutation = match index % 3 {
            0 => Mutation::Submit(
                CommandId(index.into()),
                Command::Ask {
                    text: "private".into(),
                },
            ),
            1 => Mutation::Reserve(journal.running().unwrap().0, index / 3 + 1),
            _ => Mutation::Settle(journal.running().unwrap().0, Ok("private".into())),
        };
        writer.append(&mut journal, mutation).await.unwrap();
    }

    let mut after = origin;
    let mut start = 0;
    for (end, count) in [(32, 32), (64, 32), (70, 6)] {
        let page = Session::trace_updates(dir.clone(), id, after.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page.through, journal.cursor(end));
        assert_eq!(page.older, (start > 0).then(|| after.clone()));
        assert!(page.json.len() <= 64 * 1024);
        assert_eq!(
            page.json,
            journal
                .trace_json(Some(&after), Some(&page.through))
                .unwrap()
        );
        let trace: serde_json::Value = serde_json::from_slice(&page.json).unwrap();
        assert_eq!(trace["events"].as_array().unwrap().len(), count);
        assert_eq!(trace["from_origin"], start == 0);
        assert_eq!(trace["through_head"], end == 70);
        let text = std::str::from_utf8(&page.json).unwrap();
        assert!(!text.contains("private") && !text.contains(page.through.as_str()));
        after = page.through;
        start = end;
    }
    assert_eq!(
        Session::trace_updates(dir.clone(), id, after.clone()).await,
        Ok(None)
    );

    let turn = journal.running().unwrap().0;
    writer
        .append(&mut journal, Mutation::Reserve(turn, 24))
        .await
        .unwrap();
    let next = Session::trace_updates(dir.clone(), id, after.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.through, journal.cursor(71));
    assert_eq!(next.older, Some(after.clone()));
    assert_eq!(
        next.json,
        journal
            .trace_json(Some(&after), Some(&next.through))
            .unwrap()
    );
    for invalid in [
        Journal::persistent(SessionId(id.0 ^ 1)).cursor(0),
        Cursor("1.invalid".into()),
        journal.cursor(72),
    ] {
        assert_eq!(
            Session::trace_updates(dir.clone(), id, invalid).await,
            Err(Error::ExpiredCursor)
        );
    }
    writer.close().await.unwrap();
}

#[test]
fn trace_updates_fit_the_byte_limit_without_skipping_events() {
    let mut journal = Journal::new(SessionId(1));
    for revision in 1..=2 {
        journal.append(
            Revision(revision),
            None,
            Change::Answer {
                text: "private".into(),
                cites: vec![crate::session::EvidenceId(1); 8_000],
            },
        );
    }
    let origin = journal.cursor(0);
    assert_eq!(journal.trace_json(None, None), Err(Error::Denied));
    let first = journal.trace_updates(&origin).unwrap().unwrap();
    assert_eq!(first.through, journal.cursor(1));
    assert_eq!(first.older, None);
    assert!(first.json.len() <= 64 * 1024);
    assert_eq!(
        first.json,
        journal
            .trace_json(Some(&origin), Some(&first.through))
            .unwrap()
    );

    let next = journal.trace_updates(&first.through).unwrap().unwrap();
    assert_eq!(next.through, journal.cursor(2));
    assert_eq!(next.older, Some(first.through.clone()));
    assert!(next.json.len() <= 64 * 1024);
    assert_eq!(
        next.json,
        journal
            .trace_json(Some(&first.through), Some(&next.through))
            .unwrap()
    );
    assert_eq!(journal.trace_updates(&next.through), Ok(None));

    journal.append(
        Revision(3),
        None,
        Change::Answer {
            text: String::new(),
            cites: vec![crate::session::EvidenceId(1); 14_000],
        },
    );
    assert_eq!(journal.trace_updates(&next.through), Err(Error::Denied));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn verified_trace_pages_remain_contiguous_when_the_journal_advances() {
    use super::writer::{Mutation, Writer};
    use crate::session::Session;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let (writer, mut journal) = Writer::open(dir.clone(), "trace-pages".into())
        .await
        .unwrap();
    let id = journal.id();
    let origin = journal.cursor(0);
    let empty = Session::trace_page(dir.clone(), id, None).await.unwrap();
    assert_eq!(empty.through, origin);
    assert_eq!(empty.older, None);
    assert_eq!(empty.json, journal.trace_json(None, None).unwrap());

    for index in 0..306_u64 {
        let mutation = match index % 3 {
            0 => Mutation::Submit(
                CommandId(index.into()),
                Command::Ask {
                    text: "private".into(),
                },
            ),
            1 => Mutation::Reserve(journal.running().unwrap().0, index / 3 + 1),
            _ => Mutation::Settle(journal.running().unwrap().0, Ok("private".into())),
        };
        writer.append(&mut journal, mutation).await.unwrap();
    }

    assert_eq!(
        Session::trace_json(dir.clone(), id, None, None).await,
        Err(Error::Denied)
    );
    let head = Session::trace_page(dir.clone(), id, None).await.unwrap();
    assert_eq!(head.through, journal.cursor(306));
    assert_eq!(head.older, Some(journal.cursor(50)));
    assert!(head.json.len() <= 64 * 1024);
    assert_eq!(
        head.json,
        journal
            .trace_json(Some(&journal.cursor(50)), Some(&journal.cursor(306)))
            .unwrap()
    );
    let text = std::str::from_utf8(&head.json).unwrap();
    assert!(!text.contains("private") && !text.contains(head.through.as_str()));

    writer
        .append(
            &mut journal,
            Mutation::Submit(CommandId(306), Command::Ask { text: "new".into() }),
        )
        .await
        .unwrap();
    let previous = Session::trace_page(dir.clone(), id, head.older.clone())
        .await
        .unwrap();
    assert_eq!(previous.through, journal.cursor(50));
    assert_eq!(previous.older, None);
    assert_eq!(
        previous.json,
        journal.trace_json(None, Some(&journal.cursor(50))).unwrap()
    );
    let repeated = Session::trace_page(dir.clone(), id, Some(head.through))
        .await
        .unwrap();
    assert_eq!(repeated.older, head.older);
    let decode = |bytes: &[u8]| serde_json::from_slice::<serde_json::Value>(bytes).unwrap();
    assert_eq!(
        decode(&repeated.json)["events"],
        decode(&head.json)["events"]
    );
    assert_eq!(decode(&repeated.json)["through_head"], false);

    let origin_page = Session::trace_page(dir, id, Some(origin)).await.unwrap();
    assert_eq!(origin_page.older, None);
    assert_eq!(decode(&origin_page.json)["events"], serde_json::json!([]));
    assert_eq!(decode(&origin_page.json)["through_head"], false);
    writer.close().await.unwrap();
}

#[test]
fn trace_pages_reject_foreign_malformed_and_future_cursors() {
    let mut journal = Journal::persistent(SessionId(1));
    ask(&mut journal);
    let foreign = Journal::persistent(SessionId(2)).cursor(1);
    for invalid in [foreign, Cursor("1.invalid".into()), journal.cursor(2)] {
        assert_eq!(
            journal.trace_page(Some(&invalid)),
            Err(Error::ExpiredCursor)
        );
    }
}

#[test]
fn trace_page_hides_links_to_older_events() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    journal
        .prepared(
            turn,
            1,
            (4, "private".into()),
            Default::default(),
            None,
            None,
        )
        .unwrap();
    for revision in 3..257 {
        journal.append(Revision(revision), None, Change::GuestComplete);
    }
    journal.bind_response(turn, 1, [0x71; 32]).unwrap();
    let page = journal.trace_page(None).unwrap();
    assert_eq!(page.older, Some(journal.cursor(2)));
    let json: serde_json::Value = serde_json::from_slice(&page.json).unwrap();
    let rows = json["events"].as_array().unwrap();
    assert_eq!(rows.len(), 256);
    assert_eq!(rows.last().unwrap()["kind"], "response_bound");
    assert_eq!(rows.last().unwrap()["links"], serde_json::json!([null]));
}

#[test]
fn trace_page_boundary_survives_the_extra_byte_when_through_head_becomes_false() {
    let mut journal = Journal::new(SessionId(1));
    journal.append(
        Revision(1),
        None,
        Change::Failed {
            code: String::new(),
        },
    );
    journal.append(
        Revision(2),
        None,
        Change::Answer {
            text: String::new(),
            cites: vec![crate::session::EvidenceId(1); 13_056],
        },
    );
    assert_eq!(journal.trace_json(None, None).unwrap().len(), 64 * 1024);
    let page = journal.trace_page(None).unwrap();
    journal.append(Revision(3), None, Change::Stopped);
    let pinned = journal.trace_page(Some(&page.through)).unwrap();
    assert_eq!(pinned.older, page.older);
}

#[test]
fn trace_page_falls_back_to_the_byte_limit_without_skipping_events() {
    let mut journal = Journal::new(SessionId(1));
    for revision in 1..=2 {
        journal.append(
            Revision(revision),
            None,
            Change::Answer {
                text: "private".into(),
                cites: vec![crate::session::EvidenceId(1); 8_000],
            },
        );
    }
    assert_eq!(journal.trace_json(None, None), Err(Error::Denied));
    let page = journal.trace_page(None).unwrap();
    assert!(page.json.len() <= 64 * 1024);
    assert_eq!(page.through, journal.cursor(2));
    assert_eq!(page.older, Some(journal.cursor(1)));
    let json: serde_json::Value = serde_json::from_slice(&page.json).unwrap();
    assert_eq!(json["events"].as_array().unwrap().len(), 1);
    assert_eq!(json["from_origin"], false);
    assert_eq!(json["through_head"], true);
    let previous = journal.trace_page(page.older.as_ref()).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&previous.json).unwrap();
    assert_eq!(json["events"].as_array().unwrap().len(), 1);
    assert_eq!(json["from_origin"], true);
    assert_eq!(json["through_head"], false);
    assert_eq!(previous.older, None);

    journal.append(
        Revision(3),
        None,
        Change::Answer {
            text: String::new(),
            cites: vec![crate::session::EvidenceId(1); 14_000],
        },
    );
    assert_eq!(journal.trace_page(None), Err(Error::Denied));
}

#[test]
fn delivery_kind_selects_the_event_at_each_cursor() {
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    journal
        .prepared(
            turn,
            1,
            (4, "private body".into()),
            Default::default(),
            None,
            None,
        )
        .unwrap();
    journal.bind_response(turn, 1, [0x71; 32]).unwrap();
    journal
        .submit(CommandId(2), Command::Stop { turn })
        .unwrap();

    assert_eq!(journal.events[1].revision, journal.events[2].revision);
    assert_eq!(journal.events[4].revision, journal.events[5].revision);
    for (index, expected) in [
        (5, "stop_requested"),
        (0, "accepted"),
        (2, "prepared"),
        (1, "reserved"),
        (3, "response_bound"),
        (4, "accepted"),
    ] {
        assert_eq!(
            journal.delivery_kind(&journal.events[index].cursor),
            Ok(expected)
        );
    }
    assert_eq!(
        journal.delivery_kind(&journal.snapshot().cursor),
        Ok("stop_requested")
    );

    let trace: serde_json::Value =
        serde_json::from_slice(&journal.trace_json(None, None).unwrap()).unwrap();
    let rows = trace["events"].as_array().unwrap();
    assert_eq!(rows.len(), journal.events.len());
    for (event, row) in journal.events.iter().zip(rows) {
        assert_eq!(
            journal.delivery_kind(&event.cursor).unwrap(),
            row["kind"].as_str().unwrap()
        );
    }
}

#[test]
fn delivery_kind_rejects_zero_invalid_foreign_and_out_of_range_cursors() {
    let mut journal = Journal::new(SessionId(1));
    let zero = journal.snapshot().cursor;
    assert_eq!(journal.delivery_kind(&zero), Err(Error::ExpiredCursor));
    ask(&mut journal);
    let mut same_session = Journal::new(SessionId(1));
    let mut other_session = Journal::new(SessionId(2));
    ask(&mut same_session);
    ask(&mut other_session);

    for cursor in [
        zero,
        "1.invalid".parse().unwrap(),
        same_session.snapshot().cursor,
        other_session.snapshot().cursor,
        journal.cursor(journal.events.len() + 1),
    ] {
        assert_eq!(journal.delivery_kind(&cursor), Err(Error::ExpiredCursor));
    }
}

#[test]
fn history_recovers_events_before_the_snapshot_and_preserves_commit_positions() {
    let mut journal = Journal::new(SessionId(42));
    let turn = ask(&mut journal);
    for id in 2..=RECENT_LIMIT as u128 - 1 {
        journal
            .submit(
                CommandId(id),
                Command::FollowUp {
                    text: "later".into(),
                },
            )
            .unwrap();
    }
    // Two events in the same revision cross the page boundary.
    journal
        .submit(CommandId(50), Command::Stop { turn })
        .unwrap();
    let first = journal.history(None).unwrap();
    assert_eq!(first.events.len(), RECENT_LIMIT);
    assert!(first.more);
    let second = journal.history(Some(&first.next)).unwrap();
    assert!(!second.more);
    assert_eq!(second.events[0].change, Change::StopRequested);
    assert_eq!(
        first.events.last().unwrap().revision,
        second.events[0].revision
    );
    assert_eq!([first.events, second.events].concat(), journal.events);
    let empty = journal.history(Some(&second.next)).unwrap();
    assert!(empty.events.is_empty() && !empty.more);
    assert_eq!(empty.next, second.next);
    assert_eq!(
        Journal::new(SessionId(43)).history(Some(&first.next)),
        Err(Error::ExpiredCursor)
    );
    let forged = "1.invalid".parse().unwrap();
    assert_eq!(journal.history(Some(&forged)), Err(Error::ExpiredCursor));
}

#[test]
fn branch_paths_keep_only_selected_user_turns_and_applied_steering() {
    let mut journal = Journal::new(SessionId(7));
    let root = ask(&mut journal);
    journal
        .submit(
            CommandId(2),
            Command::Steer {
                turn: root,
                text: "corrected".into(),
            },
        )
        .unwrap();
    journal
        .submit(
            CommandId(20),
            Command::SteerAt {
                turn: root,
                expected: journal.head(),
                text: "checked".into(),
            },
        )
        .unwrap();
    journal.settle(root, Ok("unused".into()));
    journal.settle(root, Ok("unused".into()));
    journal.settle(root, Ok("hidden model text".into()));
    let start = journal.snapshot();
    let branch = |from: &Cursor, expected, text: &str| Command::Branch {
        from: from.clone(),
        expected,
        text: text.into(),
    };
    for invalid in [
        branch(&start.cursor, Revision(0), "stale"),
        branch(&start.cursor, start.revision, "  "),
        branch(&start.cursor, start.revision, &"x".repeat(2048)),
        branch(&start.cursor, start.revision, &"\u{1}".repeat(400)),
        branch(&start.recent[0].cursor, start.revision, "non-answer"),
        branch(
            &Journal::new(SessionId(8)).cursor(1),
            start.revision,
            "foreign",
        ),
    ] {
        assert!(journal.submit(CommandId(3), invalid).is_err());
        assert_eq!(journal.snapshot(), start);
    }
    let left = branch(&start.cursor, start.revision, "left");
    let receipt = journal.submit(CommandId(3), left.clone()).unwrap();
    assert_eq!(
        journal.running().unwrap().1,
        "question\ncorrected\nchecked\nleft"
    );
    assert!(matches!(
        journal.submit(
            CommandId(4),
            branch(&start.cursor, journal.head(), "overlap")
        ),
        Err(Error::Conflict)
    ));
    journal
        .submit(
            CommandId(21),
            Command::SteerAt {
                turn: receipt.turn.unwrap(),
                expected: journal.head(),
                text: "left correction".into(),
            },
        )
        .unwrap();
    journal.settle(receipt.turn.unwrap(), Ok("unused".into()));
    journal.settle(receipt.turn.unwrap(), Ok("left answer".into()));
    let parent = journal.snapshot();
    let right = journal
        .submit(
            CommandId(4),
            branch(&start.cursor, parent.revision, "right"),
        )
        .unwrap();
    assert_eq!(
        journal.running().unwrap().1,
        "question\ncorrected\nchecked\nright"
    );
    journal.settle(right.turn.unwrap(), Ok("right answer".into()));
    assert_eq!(journal.submit(CommandId(3), left.clone()), Ok(receipt));
    assert_eq!(journal.submit(CommandId(5), left), Err(Error::Conflict));
    let nested = journal
        .submit(
            CommandId(5),
            branch(&parent.cursor, journal.head(), "nested"),
        )
        .unwrap();
    assert_eq!(
        journal.running().unwrap().1,
        "question\ncorrected\nchecked\nleft\nleft correction\nnested"
    );
    journal.hold();
    assert_eq!(
        journal.submit(CommandId(6), branch(&start.cursor, journal.head(), "held")),
        Err(Error::Conflict)
    );
    assert_eq!(journal.receipt(CommandId(5)), Some(nested));
}

#[test]
fn a_promoted_question_can_start_its_own_path() {
    let mut journal = Journal::new(SessionId(7));
    let root = ask(&mut journal);
    journal
        .submit(
            CommandId(2),
            Command::FollowUp {
                text: "promoted".into(),
            },
        )
        .unwrap();
    journal.settle(root, Ok("first".into()));
    journal.settle(journal.running().unwrap().0, Ok("second".into()));
    let parent = journal.snapshot();
    journal
        .submit(
            CommandId(3),
            Command::Branch {
                from: parent.cursor,
                expected: parent.revision,
                text: "child".into(),
            },
        )
        .unwrap();
    assert_eq!(journal.running().unwrap().1, "promoted\nchild");
}

#[test]
fn withdrawal_keeps_fifo_order_and_original_receipts_but_cannot_race_delivery() {
    let mut journal = Journal::new(SessionId(14));
    let turn = ask(&mut journal);
    let steer = |text: &str| Command::Steer {
        turn,
        text: text.into(),
    };
    let follow = |text: &str| Command::FollowUp { text: text.into() };
    let withdraw = |id, expected| Command::Withdraw {
        command: CommandId(id),
        expected,
    };
    let command = steer("remove");
    let original = journal.submit(CommandId(2), command.clone()).unwrap();
    journal.submit(CommandId(3), steer("keep")).unwrap();
    let checked = Command::SteerAt {
        turn,
        expected: journal.head(),
        text: "remove checked".into(),
    };
    let checked_receipt = journal.submit(CommandId(20), checked.clone()).unwrap();
    journal.submit(CommandId(4), follow("first")).unwrap();
    journal.submit(CommandId(5), follow("skip")).unwrap();
    journal.submit(CommandId(6), follow("last")).unwrap();
    let queue = journal.pending_inputs();
    assert_eq!(queue.steering, [CommandId(2), CommandId(3), CommandId(20)]);
    let remove = withdraw(2, queue.revision);
    let receipt = journal.submit(CommandId(7), remove.clone()).unwrap();
    assert_eq!(
        journal.submit(CommandId(8), withdraw(5, queue.revision)),
        Err(Error::Conflict)
    );
    journal
        .submit(CommandId(8), withdraw(5, journal.head()))
        .unwrap();
    journal
        .submit(CommandId(21), withdraw(20, journal.head()))
        .unwrap();
    assert_eq!(journal.pending_inputs().steering, [CommandId(3)]);
    assert_eq!(
        journal.pending_inputs().follow_ups,
        [CommandId(4), CommandId(6)]
    );
    assert_eq!(journal.submit(CommandId(2), command), Ok(original));
    assert_eq!(journal.submit(CommandId(20), checked), Ok(checked_receipt));
    assert_eq!(journal.submit(CommandId(7), remove), Ok(receipt));
    let before = journal.head();
    journal.settle(turn, Ok("answer".into()));
    assert_eq!(journal.running().unwrap().1, "question\nkeep");
    for expected in [before, journal.head()] {
        assert_eq!(
            journal.submit(CommandId(9), withdraw(3, expected)),
            Err(Error::Conflict)
        );
    }
    journal.settle(turn, Ok("done".into()));
    assert_eq!(journal.running().unwrap().1, "first");
    assert_eq!(
        journal.submit(CommandId(9), withdraw(4, journal.head())),
        Err(Error::Conflict)
    );
    assert_eq!(journal.pending_inputs().follow_ups, [CommandId(6)]);
}

#[test]
fn usage_preserves_large_totals_and_distinguishes_absent_reports_from_zero() {
    let mut journal = Journal::new(SessionId(1));
    assert_eq!(journal.usage().unwrap().first_missing, None);
    let counts = [Some((u64::MAX - 1, 1)), None, Some((0, 0)), Some((8, 4))];
    for (i, usage) in counts.into_iter().enumerate() {
        let turn = journal
            .submit(
                CommandId(i as u128 + 1),
                Command::Ask {
                    text: "inspect".into(),
                },
            )
            .unwrap()
            .turn
            .unwrap();
        let n = i as u64 + 1;
        journal.reserve(turn, n).unwrap();
        let active = journal.usage().unwrap();
        assert_eq!(active.outstanding, Some(n));
        assert!(!active.reconciliation_required);
        journal
            .terminal(
                turn,
                crate::model::stream::Terminal {
                    text: "done".into(),
                    calls: vec![],
                    usage: usage.map(|(i, o)| crate::model::stream::TokenUsage(i, o, None)),
                },
            )
            .unwrap();
    }
    let usage = journal.usage().unwrap();
    assert_eq!(usage.input_tokens, u128::from(u64::MAX) + 7);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.first_missing, Some(2));
    assert_eq!(
        (usage.reservations, usage.reports, usage.missing_reports),
        (4, 3, 1)
    );
    assert_eq!(usage.outstanding, None);
}

#[test]
fn trace_links_branch_and_queue_parents_without_exporting_command_data() {
    use serde_json::{Value, json};
    let mut journal = Journal::new(SessionId(1));
    let turn = ask(&mut journal);
    journal
        .submit(
            CommandId(u128::MAX),
            Command::FollowUp {
                text: "PRIVATE".into(),
            },
        )
        .unwrap();
    journal.settle(turn, Ok("PRIVATE".into()));
    let parent = journal.events[2].cursor.clone();
    let next = journal.running().unwrap().0;
    journal.settle(next, Ok("PRIVATE".into()));
    journal
        .submit(
            CommandId(5),
            Command::Branch {
                from: parent.clone(),
                expected: journal.head(),
                text: "PRIVATE".into(),
            },
        )
        .unwrap();
    let full = journal.trace_json(None, None).unwrap();
    let output = std::str::from_utf8(&full).unwrap();
    assert!(!output.contains("PRIVATE"));
    assert!(!output.contains(parent.as_str()));
    assert!(!output.contains(&u128::MAX.to_string()));
    let trace: Value = serde_json::from_slice(&full).unwrap();
    let rows = &trace["events"];
    assert_eq!(rows[3]["kind"], "promoted");
    assert_eq!(rows[3]["links"], json!([2]));
    assert_eq!(rows[2]["commit"], rows[3]["commit"]);
    assert_ne!(rows[2]["turn"], rows[3]["turn"]);
    assert_eq!(rows[6]["kind"], "branched");
    assert_eq!(rows[6]["links"], json!([3]));
    let partial: Value =
        serde_json::from_slice(&journal.trace_json(Some(&parent), None).unwrap()).unwrap();
    assert_eq!(partial["events"][0]["links"], json!([null]));
    assert_eq!(partial["events"][3]["links"], json!([null]));
}
