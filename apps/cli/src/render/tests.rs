use super::*;

fn event(cursor: &str, change: Change) -> Committed {
    Committed {
        turn: Some("2".parse().unwrap()),
        revision: "8".parse().unwrap(),
        cursor: serde_json::from_value(json!(cursor)).unwrap(),
        change,
    }
}

fn render(json: bool, write: impl FnOnce(&mut Renderer<Vec<u8>>)) -> String {
    let mut renderer = Renderer::new(Vec::new(), json, u128::MAX.to_string().parse().unwrap());
    write(&mut renderer);
    String::from_utf8(renderer.writer).unwrap()
}

fn records(text: &str) -> Vec<Value> {
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn response_digest_stays_out_of_live_and_default_history_output() {
    let row = event(
        "c3",
        Change::ResponseBound {
            attempt: 7,
            digest: [0x0b; 32],
        },
    );
    let page = HistoryPage {
        next: row.cursor.clone(),
        events: vec![row.clone()],
        more: false,
    };
    let live = records(&render(true, |r| r.event(&row).unwrap()));
    assert_eq!(live[0]["kind"], "response_bound");
    assert_eq!(live[0]["payload"], json!({"attempt":"7"}));
    for compact in [false, true] {
        let public = records(&render(true, |r| r.history(&page, compact, false).unwrap()));
        assert_eq!(public[0], live[0]);
        let private = records(&render(true, |r| r.history(&page, compact, true).unwrap()));
        assert_eq!(private[0]["payload"]["response_digest"], "0b".repeat(32));
    }
}

#[test]
fn terminal_identifies_the_command_before_admission() {
    let command = CommandId(u128::MAX - 1);
    let output = render(false, |r| r.opened(command).unwrap());
    assert_eq!(
        output,
        format!("Session {}  Command {command}\n", u128::MAX)
    );
}

#[test]
fn discarded_preparation_does_not_report_an_attempt() {
    let rows = records(&render(true, |r| {
        r.event(&event("c8", Change::PreparationDiscarded)).unwrap();
    }));
    assert_eq!(rows[0]["kind"], "preparation_discarded");
    assert_eq!(rows[0]["payload"], json!({}));
}

#[test]
fn not_sent_identifies_the_cancelled_reservation_before_stop() {
    let rows = records(&render(true, |r| {
        r.event(&event("c11", Change::NotSent(u64::MAX))).unwrap();
        r.event(&event("c12", Change::Stopped)).unwrap();
    }));
    assert_eq!(rows[0]["kind"], "not_sent");
    assert_eq!(rows[0]["payload"], json!({"attempt":u64::MAX.to_string()}));
    assert_eq!(rows[1]["kind"], "stopped");
}

#[test]
fn http_429_reports_deadlines_and_missing_delays_without_scheduling_a_retry() {
    for (seconds, deadline) in [
        (None, None),
        (Some(0), None),
        (Some(u64::MAX), None),
        (Some(17), Some(u64::MAX)),
    ] {
        let change = Change::Http429(kaji_runtime::session::Http429 {
            retry_after_seconds: seconds,
            not_before_unix_sec: deadline,
        });
        let write = |r: &mut Renderer<Vec<u8>>| r.event(&event("c11", change.clone())).unwrap();
        let rows = records(&render(true, write));
        assert_eq!(rows[0]["kind"], "http_429");
        let mut expected = json!({"retry_after_seconds":seconds.map(|n| n.to_string())});
        if let Some(deadline) = deadline {
            expected["not_before_unix_sec"] = json!(deadline.to_string());
        }
        assert_eq!(rows[0]["payload"], expected);
        let plain = render(false, write);
        assert!(plain.contains("HTTP 429") && plain.contains("No retry scheduled"));
        assert_eq!(plain.contains("Retry-After"), seconds.is_some());
        if let Some(deadline) = deadline {
            assert!(plain.contains(&format!("not before Unix second {deadline}")));
        } else if seconds.is_some_and(|delay| delay > 0) {
            assert!(plain.contains("Replacement approval blocked"));
        } else {
            assert!(plain.contains("No numeric minimum"));
        }
    }
}

#[test]
fn committed_positions_are_distinct_and_drafts_have_no_cursor() {
    let text = render(true, |r| {
        r.opened(CommandId(7)).unwrap();
        r.event(&event("c11", Change::Accepted(CommandId(7))))
            .unwrap();
        r.event(&event("c12", Change::Resumed(CommandId(7))))
            .unwrap();
        r.preview(&Preview {
            turn: "2".parse().unwrap(),
            attempt: 3,
            text: "checking".into(),
        })
        .unwrap();
    });
    let rows = records(&text);
    assert_eq!(rows.len(), 4);
    assert!(
        rows.iter()
            .all(|row| row["v"] == 1 && row["session"] == u128::MAX.to_string())
    );
    assert_eq!(rows[0]["kind"], "opened");
    assert_eq!(rows[0]["payload"]["command"], "7");
    for (row, kind, cursor) in [(&rows[1], "accepted", "c11"), (&rows[2], "resumed", "c12")] {
        assert_eq!(row["kind"], kind);
        assert_eq!(row["turn"], "2");
        assert_eq!(row["revision"], 8);
        assert_eq!(row["cursor"], cursor);
        assert_eq!(row["payload"], json!({"command":"7"}));
    }
    assert_eq!(rows[3]["kind"], "preview");
    assert_eq!(rows[3]["payload"]["attempt"], "3");
    for ephemeral in [&rows[0], &rows[3]] {
        assert!(ephemeral.get("revision").is_none() && ephemeral.get("cursor").is_none());
    }
}

#[test]
fn snapshot_preserves_two_citations_then_answer_and_reports_high_water() {
    let source = |id: &str, path: &str| Change::Source {
        evidence: id.parse().unwrap(),
        path: path.into(),
        first: 2,
        last: 4,
        start: 10,
        end: 38,
        revision: "abc".into(),
    };
    let answer = event(
        "c13",
        Change::Answer {
            text: "Exit code 2.".into(),
            cites: vec!["5".parse().unwrap(), "6".parse().unwrap()],
        },
    );
    let view = Snapshot {
        status: Status::Finished(answer.turn.unwrap()),
        cursor: answer.cursor.clone(),
        revision: answer.revision,
        recent: vec![
            event("c11", source("5", "src/main.rs")),
            event("c12", source("6", "tests/cli.rs")),
            answer,
        ],
    };
    let rows = records(&render(true, |r| r.snapshot(&view).unwrap()));
    assert_eq!(
        rows.iter()
            .map(|row| row["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["source", "source", "answer", "status"]
    );
    assert_eq!(
        rows[0]["payload"],
        json!({"evidence":"5","path":"src/main.rs","first":2,"last":4,"start":10,"end":38,"revision":"abc"})
    );
    assert_eq!(rows[1]["payload"]["path"], "tests/cli.rs");
    assert_eq!(
        rows[2]["payload"],
        json!({"text":"Exit code 2.","cites":["5","6"]})
    );
    assert_eq!(rows[3]["payload"]["status"], "finished");
    assert_eq!(rows[3]["cursor"], "c13");
    assert_eq!(rows[3]["revision"], 8);
    let terminal = render(false, |r| r.snapshot(&view).unwrap());
    let lines: Vec<_> = terminal.lines().collect();
    assert_eq!(lines[0], "Sources");
    assert!(lines[1].contains("[5] src/main.rs:2-4"));
    assert!(lines[2].contains("[6] tests/cli.rs:2-4"));
    assert!(lines[3].contains("Exit code 2. [5] [6]"));
    assert!(lines[4].contains("finished  revision 8  cursor c13"));
}

#[test]
fn rejected_completions_expose_only_their_public_reason() {
    for code in [
        "length_stop",
        "refusal",
        "steering_changed",
        "guest_intent_mismatch",
        "guest_ledger_mismatch",
    ] {
        let failure = event("c1", Change::Failed { code: code.into() });
        let json = render(true, |r| r.event(&failure).unwrap());
        assert_eq!(records(&json)[0]["payload"]["code"], code);
        let text = render(false, |r| r.event(&failure).unwrap());
        assert_eq!(text.trim(), format!("Failed  {code}"));
    }
}

#[test]
fn escaped_controls_cannot_add_records_and_private_failures_stay_private() {
    let untrusted = "café\n\r\x1b[31m\u{9b}m\u{202e}\u{2028}";
    for json in [true, false] {
        let output = render(json, |r| {
            r.preview(&Preview {
                turn: "2".parse().unwrap(),
                attempt: 4,
                text: untrusted.into(),
            })
            .unwrap();
            r.event(&event(
                "c1",
                Change::Prepared {
                    bytes: 50,
                    digest: "PRIVATE".into(),
                },
            ))
            .unwrap();
            r.event(&event(
                "c2",
                Change::Failed {
                    code: "Authorization: Bearer PRIVATE".into(),
                },
            ))
            .unwrap();
        });
        assert_eq!(output.lines().count(), 3);
        assert!(!output.contains("PRIVATE"));
        assert!(output.contains("runtime_failure"));
        assert!(output.contains("café"));
        assert!(!output.contains(['\x1b', '\r', '\u{9b}', '\u{202e}', '\u{2028}']));
        if json {
            assert_eq!(records(&output)[0]["payload"]["text"], untrusted);
        }
    }
}

#[test]
fn flush_failure_is_reported_before_acknowledgment() {
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    let mut renderer = Renderer::new(Closed, true, "1".parse().unwrap());
    assert_eq!(
        renderer
            .event(&event("c1", Change::Stopped))
            .unwrap_err()
            .kind(),
        io::ErrorKind::BrokenPipe
    );
}

#[test]
fn cache_coverage_distinguishes_unknown_from_zero_hits() {
    use kaji_runtime::session::{CacheSummary, UsageSummary};
    let head = event("head", Change::Stopped);
    let mut summary = UsageSummary {
        revision: head.revision,
        cursor: head.cursor,
        reservations: 2,
        reports: 0,
        reviewed_reports: 0,
        missing_reports: 2,
        first_missing: Some(1),
        input_tokens: 0,
        output_tokens: 0,
        cache: CacheSummary::default(),
        outstanding: None,
        reconciliation_required: false,
    };
    let plain = |s: &UsageSummary| render(false, |r| r.usage(s).unwrap());
    let absent = plain(&summary);
    assert!(absent.contains("Cache split unknown"));
    assert!(!absent.contains("0 cached"));
    summary.reports = 2;
    summary.missing_reports = 0;
    summary.first_missing = None;
    summary.input_tokens = 60;
    summary.cache = CacheSummary {
        classified_reports: 1,
        disputed_reports: 1,
        cached_tokens: 0,
        uncached_tokens: 50,
        unclassified_tokens: 10,
    };
    let partial = plain(&summary);
    assert!(partial.contains("Cache split  1/2 reservations"));
    assert!(partial.contains("0 cached, 50 uncached, 10 unclassified"));
    summary.cache.cached_tokens = 20;
    summary.cache.uncached_tokens = 30;
    assert!(plain(&summary).contains("20 cached, 30 uncached, 10 unclassified"));
}
