use super::*;
use serde_json::json;

struct Mock {
    text: &'static str,
    revision: &'static str,
}

impl Files for Mock {
    fn files(&self, _: &CancellationToken) -> Result<(Vec<String>, bool), Fault> {
        Ok((vec!["src.rs".into()], true))
    }
    fn source(
        &self,
        path: &str,
        remaining: &mut usize,
        _: &CancellationToken,
    ) -> Result<Source, Fault> {
        if path != "src.rs" {
            return Err(Fault::Denied);
        }
        *remaining = remaining.checked_sub(self.text.len()).ok_or(Fault::Limit)?;
        Ok(Source {
            text: self.text.into(),
            revision: self.revision.into(),
        })
    }
}

fn inspector(text: &'static str, revision: &'static str) -> Inspector {
    Inspector::new(Box::new(Mock { text, revision }))
}

const DATA: &str = "hello\nhello\n";
const GREP: &str = r#"{"query":"hello"}"#;

#[test]
fn restart_restores_handles_and_charges_each_rechecked_path_once() {
    let mut first = inspector(DATA, "v1");
    let hits = first.execute("grep", GREP).unwrap();
    assert_eq!(hits.items.len(), 2);
    let bytes = serde_json::to_vec(&first.ledger()).unwrap();
    let mut second = inspector(DATA, "v1");
    second
        .restore(serde_json::from_slice(&bytes).unwrap())
        .unwrap();
    assert_eq!(second.ledger(), first.ledger());
    second.revalidate([&hits]).unwrap();
    assert_eq!(second.bytes_read(), 2 * DATA.len());
    assert_eq!(second.calls(), 1);
    assert_eq!(second.restore(first.ledger()), Err(Fault::Stale));
    let page = second
        .execute(
            "read",
            &json!({"handle":hits.items[0].handle,"count":1}).to_string(),
        )
        .unwrap();
    let mut next = inspector(DATA, "v1");
    next.restore(second.ledger()).unwrap();
    next.revalidate([&page]).unwrap();
    let tail = next
        .execute("read", &json!({"handle":page.next,"count":1}).to_string())
        .unwrap();
    assert_eq!(tail.items[0].start, 6);
    assert_eq!(tail.text.as_deref(), Some("hello\n"));
    assert_eq!(next.bytes_read(), 5 * DATA.len());
    assert_eq!(next.calls(), 3);
}

#[test]
fn scan_checkpoint_survives_serialization_and_detects_changed_source() {
    let data = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let mut original = inspector(data, "v1");
    let first = original.execute("grep", r#"{"query":"a"}"#).unwrap();
    let raw = json!({"query":"a","after":first.next}).to_string();
    let bytes = serde_json::to_vec(&original.ledger()).unwrap();
    let mut restored = inspector(data, "v1");
    restored
        .restore(serde_json::from_slice(&bytes).unwrap())
        .unwrap();
    assert_eq!(
        restored.execute("grep", &raw).unwrap().items.len(),
        data.len() - 32
    );
    let mut changed = inspector(data, "v2");
    changed.restore(original.ledger()).unwrap();
    assert_eq!(changed.execute("grep", &raw), Err(Fault::Stale));
}

#[test]
fn check_exact_text_and_issued_page_before_disclosure() {
    let mut source = inspector(DATA, "v1");
    let hits = source.execute("grep", GREP).unwrap();
    let mut read = source
        .execute(
            "read",
            &json!({"handle":hits.items[0].handle,"count":1}).to_string(),
        )
        .unwrap();
    for (text, version) in [(DATA, "v2"), ("hallo\nhello\n", "v1")] {
        let mut other = inspector(text, version);
        other.restore(source.ledger()).unwrap();
        assert_eq!(other.revalidate([&read]), Err(Fault::Stale));
        assert_eq!(other.bytes_read(), 3 * DATA.len());
    }
    read.text = Some("forged".into());
    assert_eq!(source.revalidate([&read]), Err(Fault::Denied));
    source.reset();
    assert_eq!(source.revalidate([&hits]), Err(Fault::Denied));
    let fresh = source.execute("grep", GREP).unwrap();
    assert_ne!(hits.items[0].handle, fresh.items[0].handle);
    let cancel = CancellationToken::new();
    source.set_cancel(cancel.clone());
    cancel.cancel();
    assert_eq!(source.revalidate([&fresh]), Err(Fault::Cancelled));
}

#[test]
fn invalid_or_exhausted_checkpoint_never_grants_additional_reads() {
    let mut source = inspector(DATA, "v1");
    let hits = source.execute("grep", GREP).unwrap();
    let mut target = inspector(DATA, "v1");
    let mut bad = source.ledger();
    bad.remaining = BYTES + 1;
    assert_eq!(target.restore(bad), Err(Fault::Limit));
    let mut bad = source.ledger();
    bad.calls = 0;
    assert_eq!(target.restore(bad), Err(Fault::Limit));
    let mut bad = source.ledger();
    let (_, span) = bad.refs.pop_last().unwrap();
    bad.refs.insert("r0000000000000000".into(), span);
    assert_eq!(target.restore(bad), Err(Fault::Denied));
    let mut empty = source.ledger();
    empty.remaining = 0;
    target.restore(empty).unwrap();
    assert_eq!(target.revalidate([&hits]), Err(Fault::Limit));
}

#[test]
fn direct_hold_records_one_debit_without_prepaying_the_retry() {
    let mut source = inspector(DATA, "v1");
    let hits = source.execute("grep", GREP).unwrap();
    let original = source.ledger();
    let (calls, bytes) = original.costs();
    for (next_calls, next_bytes, error) in [
        (calls - 1, bytes, Fault::Denied),
        (calls, bytes + 1, Fault::Denied),
        (calls + 2, bytes, Fault::Denied),
        (calls + 1, bytes - 1, Fault::Denied),
        (CALLS + 1, bytes, Fault::Denied),
        (calls + 1, BYTES + 1, Fault::Limit),
    ] {
        let mut ledger = original.clone();
        assert_eq!(ledger.hold_read(next_calls, next_bytes, false), Err(error));
        assert_eq!(ledger, original);
    }

    let mut no_bytes = original.clone();
    no_bytes.hold_read(calls + 1, bytes, false).unwrap();
    assert_eq!(no_bytes.costs(), (calls + 1, bytes));
    let mut held = original.clone();
    held.hold_read(calls + 1, bytes + DATA.len(), false)
        .unwrap();
    assert_eq!(held.refs, original.refs);
    assert_eq!(held.pages, original.pages);
    let raw = json!({"handle":hits.items[0].handle,"count":1}).to_string();
    let mut resumed = inspector(DATA, "v1");
    resumed.restore(held).unwrap();
    assert_eq!(
        resumed.execute("read", &raw).unwrap().text.as_deref(),
        Some("hello\n")
    );
    assert_eq!(
        resumed.ledger().costs(),
        (calls + 2, bytes + 2 * DATA.len())
    );

    let mut exhausted = original.clone();
    exhausted.hold_read(calls + 1, BYTES, false).unwrap();
    let mut resumed = inspector(DATA, "v1");
    resumed.restore(exhausted).unwrap();
    assert_eq!(resumed.execute("read", &raw), Err(Fault::Limit));
    assert_eq!(resumed.ledger().costs(), (calls + 2, BYTES));
    let mut last_call = original.clone();
    last_call.calls = CALLS - 1;
    last_call.hold_read(CALLS, bytes, false).unwrap();
    assert_eq!(last_call.costs(), (CALLS, bytes));
    assert_eq!(
        last_call.hold_read(CALLS + 1, bytes, false),
        Err(Fault::Denied)
    );
    let mut resumed = inspector(DATA, "v1");
    resumed.restore(last_call.clone()).unwrap();
    assert_eq!(resumed.execute("read", &raw), Err(Fault::Limit));
    assert_eq!(resumed.ledger(), last_call);

    #[cfg(feature = "guest")]
    {
        let mut reserved = original.clone();
        reserved
            .hold_guest(&[("grep", GREP)], calls + 1, bytes)
            .unwrap();
        assert!(reserved.has_reservation());
        let saved = reserved.clone();
        assert_eq!(
            reserved.hold_read(calls + 2, bytes + 1, false),
            Err(Fault::Denied)
        );
        assert_eq!(reserved, saved);
    }
}

#[test]
fn direct_pair_limits_and_two_debit_holds_share_the_same_boundary() {
    let minimum = 2 * super::super::workspace::MAX_FILE;
    for (calls, remaining, allowed) in [
        (CALLS - 2, minimum, true),
        (CALLS - 1, minimum, false),
        (CALLS - 2, minimum - 1, false),
    ] {
        let mut ledger = Ledger {
            calls,
            remaining,
            ..Ledger::default()
        };
        assert_eq!(ledger.can_pair(), allowed);
        let before = ledger.clone();
        let (_, bytes) = before.costs();
        assert_eq!(
            ledger.hold_read(calls + 2, bytes, false),
            Err(Fault::Denied)
        );
        assert_eq!(ledger, before);
        if allowed {
            ledger.hold_read(calls + 2, bytes, true).unwrap();
            assert_eq!(ledger.costs(), (calls + 2, bytes));
            assert_eq!(ledger.refs, before.refs);
            assert_eq!(ledger.pages, before.pages);
        } else {
            assert_eq!(ledger.hold_read(calls + 2, bytes, true), Err(Fault::Denied));
            assert_eq!(ledger, before);
            ledger.hold_read(calls + 1, bytes, true).unwrap();
            assert_eq!(ledger.costs(), (calls + 1, bytes));
        }
    }
    #[cfg(feature = "guest")]
    {
        let mut reserved = Ledger::default();
        reserved.hold_guest(&[("grep", GREP)], 1, 0).unwrap();
        assert!(!reserved.can_pair());
        let before = reserved.clone();
        assert_eq!(reserved.hold_read(3, 0, true), Err(Fault::Denied));
        assert_eq!(reserved, before);
    }
}

#[test]
fn direct_pair_callback_and_final_result_account_for_their_own_reads() {
    let text = "hello first\nhello second\n";
    let mut inspector = inspector(text, "v1");
    let hits = inspector.execute("grep", GREP).unwrap();
    let args: [String; 2] =
        std::array::from_fn(|i| json!({"handle":hits.items[i].handle,"count":1}).to_string());
    let original = inspector.ledger();
    let (calls, bytes) = original.costs();
    let mut callback = None;
    let (last_index, last) = inspector
        .direct_reads([("a", &args[0]), ("b", &args[1])], |index, page, ledger| {
            callback = Some((index, page, ledger));
        })
        .unwrap();
    let (first_index, first, checkpoint) = callback.unwrap();
    assert_ne!(first_index, last_index);
    let other_count = json!({"handle":hits.items[first_index].handle, "count":2}).to_string();
    let wire = ["a", "b"][first_index];
    assert!(checkpoint.proves_read(&original, (wire, &args[first_index]), &first));
    assert!(!checkpoint.proves_read(&original, (wire, &other_count), &first));
    assert!(!checkpoint.proves_read(&original, ("other", &args[first_index]), &first));
    for (index, page) in [(first_index, &first), (last_index, &last)] {
        assert_eq!(page.items[0].line, index + 1);
        assert_eq!(
            page.text.as_deref(),
            Some(["hello first\n", "hello second\n"][index])
        );
    }
    assert_eq!(checkpoint.costs(), (calls + 1, bytes + text.len()));
    assert_eq!(checkpoint.pages.len(), original.pages.len() + 1);
    assert!(checkpoint.refs.contains_key(&first.items[0].handle));
    assert!(!checkpoint.refs.contains_key(&last.items[0].handle));
    let complete = inspector.ledger();
    assert_eq!(complete.costs(), (calls + 2, bytes + 2 * text.len()));
    assert_eq!(complete.pages.len(), original.pages.len() + 2);
    assert!(complete.refs.contains_key(&last.items[0].handle));
}

#[test]
fn direct_pair_retains_a_success_but_never_dispatches_an_invalid_handle() {
    let mut inspector = inspector(DATA, "v1");
    let hits = inspector.execute("grep", GREP).unwrap();
    let first = json!({"handle":hits.items[0].handle,"count":1}).to_string();
    let second = json!({"handle":hits.items[1].handle,"count":1}).to_string();
    let bad_line = json!({"handle":hits.items[0].handle,"line":99,"count":1}).to_string();
    let original = inspector.ledger();
    let (calls, bytes) = original.costs();
    let mut callback = None;
    assert_eq!(
        inspector.direct_reads([("a", &bad_line), ("b", &second)], |index, page, ledger| {
            callback = Some((index, page, ledger));
        }),
        Err(Fault::Denied)
    );
    let (index, page, checkpoint) = callback.unwrap();
    assert_eq!(index, 1);
    assert_eq!(page.items[0].line, 2);
    assert!(
        checkpoint.costs() == (calls + 1, bytes + DATA.len())
            || checkpoint.costs() == (calls + 2, bytes + 2 * DATA.len())
    );
    let complete = inspector.ledger();
    assert_eq!(complete.costs(), (calls + 2, bytes + 2 * DATA.len()));
    assert_eq!(complete.refs, checkpoint.refs);
    assert_eq!(complete.pages, checkpoint.pages);
    assert_eq!(complete.pages.len(), original.pages.len() + 1);

    let invalid = r#"{"handle":"missing","count":1}"#;
    for args in [[first.as_str(), invalid], [invalid, first.as_str()]] {
        let mut called = false;
        assert_eq!(
            inspector.direct_reads([("a", args[0]), ("b", args[1])], |_, _, _| called = true),
            Err(Fault::Denied)
        );
        assert!(!called);
        assert_eq!(inspector.ledger(), complete);
    }
}

#[cfg(feature = "guest")]
#[test]
fn guest_hold_rejects_impossible_charges_without_changing_the_ledger() {
    let mut inspector = inspector(DATA, "v1");
    inspector.execute("grep", GREP).unwrap();
    let original = inspector.ledger();
    let (calls, bytes) = original.costs();
    let waiting = [("grep", GREP), ("find", r#"{"glob":"*.rs"}"#)];
    for (name, next_calls, next_bytes) in [
        ("fewer calls", calls - 1, bytes + 1),
        ("fewer bytes", calls + 2, bytes - 1),
        ("too many calls", CALLS + 1, bytes + 1),
        ("too many bytes", calls + 2, BYTES + 1),
        ("partial pair", calls + 1, bytes + 1),
        ("double pair", calls + 4, bytes + 1),
        ("no change", calls, bytes),
    ] {
        let mut ledger = original.clone();
        assert!(
            ledger.hold_guest(&waiting, next_calls, next_bytes).is_err(),
            "{name}"
        );
        assert_eq!(ledger, original, "{name}");
    }
    for invalid in [&[][..], &[waiting[0], waiting[1], waiting[0]][..]] {
        let mut ledger = original.clone();
        assert!(
            ledger
                .hold_guest(invalid, calls + invalid.len().max(1), bytes + 1)
                .is_err()
        );
        assert_eq!(ledger, original);
    }
    let mut held = original.clone();
    held.hold_guest(&waiting, calls + 2, bytes + 1).unwrap();
    let saved = held.clone();
    assert!(held.hold_guest(&waiting, calls + 4, bytes + 2).is_err());
    assert_eq!(held, saved);
}

#[cfg(feature = "guest")]
#[test]
fn guest_hold_reserves_exactly_the_ordered_waiting_pair() {
    let mut source = inspector(DATA, "v1");
    source.execute("grep", GREP).unwrap();
    let original = source.ledger();
    let (calls, bytes) = original.costs();
    let waiting = [("grep", GREP), ("find", r#"{"glob":"*.rs"}"#)];
    let mut held = original.clone();
    held.hold_guest(&waiting, calls, bytes + 4).unwrap();
    assert!(!held.has_reservation());
    held.hold_guest(&waiting, calls + 2, bytes + 4).unwrap();
    let reserved = held.reserved_lane;
    held.hold_guest(&waiting, calls + 2, bytes + 6).unwrap();
    assert_eq!(held.costs(), (calls + 2, bytes + 6));
    assert_eq!(held.reserved_lane, reserved);
    assert_eq!(held.refs, original.refs);
    assert_eq!(held.pages, original.pages);

    let mut resumed = inspector(DATA, "v1");
    resumed.restore(held.clone()).unwrap();
    assert!(resumed.matches_reservation(&waiting));
    assert!(!resumed.matches_reservation(&[waiting[0]]));
    let reversed = [waiting[1], waiting[0]];
    assert!(!resumed.matches_reservation(&reversed));
    assert!(!resumed.matches_reservation(&[("grep", GREP), ("find", r#"{"glob":"other*"}"#)]));
    assert_eq!(resumed.guest_call("grep", GREP), Err(Fault::Denied));
    assert_eq!(resumed.pair(reversed), Err(Fault::Denied));
    assert_eq!(resumed.ledger(), held);
    let replies = resumed.pair(waiting).unwrap();
    assert_eq!(replies.len(), 2);
    assert!(replies.iter().all(|(_, result, _)| result.is_ok()));
    assert_eq!(resumed.calls(), calls + 2);
    assert!(!resumed.has_reservation());
}

#[cfg(feature = "guest")]
#[test]
fn guest_duplicate_reservation_requires_the_exact_valid_trace_argument() {
    let valid = json!({"trace":"a".repeat(64)}).to_string();
    let other = json!({"trace":"b".repeat(64)}).to_string();
    let mut held = Ledger::default();
    held.hold_guest(&[("duplicates", &valid)], 1, 0).unwrap();
    let mut resumed = inspector(DATA, "v1");
    resumed.restore(held.clone()).unwrap();
    assert!(resumed.matches_reservation(&[("duplicates", &valid)]));
    assert!(!resumed.matches_reservation(&[("duplicates", &other)]));
    assert_eq!(resumed.guest_duplicates(&other), Err(Fault::Denied));
    assert_eq!(resumed.ledger(), held);

    let malformed = r#"{"trace":"not-a-trace"}"#;
    let bad = Ledger {
        calls: 1,
        reserved_lane: Some(lane_key(("duplicates", malformed))),
        ..Ledger::default()
    };
    let mut resumed = inspector(DATA, "v1");
    resumed.restore(bad.clone()).unwrap();
    assert!(!resumed.matches_reservation(&[("duplicates", malformed)]));
    assert_eq!(resumed.guest_duplicates(malformed), Err(Fault::Denied));
    assert_eq!(resumed.ledger(), bad);
}

#[cfg(feature = "guest")]
mod pair {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex, mpsc};

    // Both reads must enter before the first can finish. That worker drops
    // the last sender on thread exit, after its result has been queued.
    struct OrderedReads {
        first: usize,
        faults: [Option<Fault>; 2],
        panics: [bool; 2],
        entries: Mutex<[usize; 2]>,
        entered: Condvar,
        sender: Mutex<Option<mpsc::Sender<()>>>,
        done: Mutex<mpsc::Receiver<()>>,
    }

    impl Files for OrderedReads {
        fn files(&self, _: &CancellationToken) -> Result<(Vec<String>, bool), Fault> {
            panic!("paired reads must use issued handles")
        }
        fn source(
            &self,
            path: &str,
            remaining: &mut usize,
            cancel: &CancellationToken,
        ) -> Result<Source, Fault> {
            thread_local! {
                static DONE:std::cell::OnceCell<mpsc::Sender<()>>=const{std::cell::OnceCell::new()};
            }
            let lane = match path {
                "src.rs" => 0,
                "right.rs" => 1,
                _ => panic!("unexpected path {path}"),
            };
            let mut entries = self.entries.lock().unwrap();
            entries[lane] += 1;
            if lane == self.first {
                let (entries, _) = self
                    .entered
                    .wait_timeout_while(entries, Duration::from_secs(5), |n| n[1 - lane] == 0)
                    .unwrap();
                assert_eq!(*entries, [1, 1]);
                DONE.with(|done| {
                    done.set(self.sender.lock().unwrap().take().unwrap())
                        .unwrap()
                });
            } else {
                self.entered.notify_one();
                drop(entries);
                assert_eq!(
                    self.done
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5)),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                );
            }
            let revision = match self.faults[lane] {
                Some(Fault::Cancelled) => {
                    cancel.cancel();
                    return Err(Fault::Cancelled);
                }
                Some(Fault::Stale) => "v2",
                Some(fault) => return Err(fault),
                None => "v1",
            };
            *remaining -= DATA.len();
            if self.panics[lane] {
                panic!("injected panic after read charge");
            }
            Ok(Source {
                text: DATA.into(),
                revision: revision.into(),
            })
        }
    }

    fn prepared(
        first: usize,
        faults: [Option<Fault>; 2],
        count: usize,
    ) -> (Inspector, [String; 2], Arc<OrderedReads>) {
        prepared_with_panics(first, faults, [false; 2], count)
    }

    fn prepared_with_panics(
        first: usize,
        faults: [Option<Fault>; 2],
        panics: [bool; 2],
        count: usize,
    ) -> (Inspector, [String; 2], Arc<OrderedReads>) {
        let mut i = inspector(DATA, "v1");
        let hits = i.execute("grep", GREP).unwrap();
        let mut right = hits.items[1].clone();
        right.path = "right.rs".into();
        i.ledger
            .refs
            .insert(right.handle.clone(), Reference::File(right));
        let (tx, rx) = mpsc::channel();
        let reads = Arc::new(OrderedReads {
            first,
            faults,
            panics,
            entries: Mutex::default(),
            entered: Condvar::new(),
            sender: Mutex::new(Some(tx)),
            done: Mutex::new(rx),
        });
        i.files = reads.clone();
        let args = std::array::from_fn(|n| {
            json!({"handle":hits.items[n].handle,"count":count}).to_string()
        });
        (i, args, reads)
    }

    #[test]
    fn right_settles_first_and_only_the_missing_lane_can_resume() {
        let (mut i, [left, right], _) = prepared(1, [None, None], 1);
        let replies = i.pair([("read", &left), ("read", &right)]).unwrap();
        let [(1, Ok(first), checkpoint), (0, Ok(last), complete)] = replies.as_slice() else {
            panic!("wrong completion order: {replies:?}")
        };
        assert_eq!(first.items[0].path, "right.rs");
        assert_eq!(last.items[0].path, "src.rs");
        assert_eq!(checkpoint.calls, 3);
        assert_eq!(checkpoint.pages.len(), 2);
        assert!(checkpoint.refs.contains_key(&first.items[0].handle));
        assert!(!checkpoint.refs.contains_key(&last.items[0].handle));
        assert_eq!(complete, &i.ledger());
        assert_eq!(complete.calls, 3);
        assert_eq!(complete.pages.len(), 3);
        assert!(!i.has_reservation());
        assert_eq!(i.bytes_read(), 3 * DATA.len());

        let mut resumed = inspector(DATA, "v1");
        let saved = serde_json::to_vec(checkpoint).unwrap();
        resumed
            .restore(serde_json::from_slice(&saved).unwrap())
            .unwrap();
        assert!(resumed.has_reservation());
        assert_eq!(resumed.resume_lane("read", &right), Err(Fault::Denied));
        assert_eq!(resumed.execute("read", &left), Err(Fault::Denied));
        assert_eq!(resumed.resume_lane("read", &left).unwrap().text, last.text);
        assert_eq!(resumed.resume_lane("read", &left), Err(Fault::Denied));
        assert_eq!(resumed.calls(), 3);
        assert_eq!(resumed.bytes_read(), 4 * DATA.len());
        assert!(!resumed.has_reservation());
    }

    #[test]
    fn cancellation_after_right_settlement_preserves_its_page_and_both_charges() {
        let (mut i, [left, right], _) = prepared(1, [Some(Fault::Cancelled), None], 1);
        let replies = i.pair([("read", &left), ("read", &right)]).unwrap();
        assert!(matches!(replies.as_slice(), [(1, Ok(_), _)]));
        assert_eq!(i.calls(), 3);
        assert_eq!(i.bytes_read(), 2 * DATA.len());
        assert_eq!(i.ledger.pages.len(), 2);
        assert!(i.matches_reservation(&[("read", &left)]));
    }

    #[test]
    fn interrupted_pair_reserves_both_requests_in_input_order_at_the_call_limit() {
        let mut i = inspector(DATA, "v1");
        i.ledger.calls = CALLS - 2;
        let calls = [("grep", GREP), ("find", r#"{"glob":"*.rs"}"#)];
        i.cancel.cancel();
        assert!(i.pair(calls).unwrap().is_empty());
        let saved = i.ledger();
        let mut resumed = inspector(DATA, "v1");
        resumed.restore(saved.clone()).unwrap();
        assert_eq!(resumed.pair([calls[1], calls[0]]), Err(Fault::Denied));
        assert_eq!(resumed.guest_call("grep", GREP), Err(Fault::Denied));
        assert_eq!(resumed.ledger(), saved);
        let results = resumed.pair(calls).unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|(_, result, _)| result.is_ok()));
        assert!(!resumed.has_reservation());
        assert_eq!(resumed.calls(), CALLS);
        assert_eq!(resumed.pair(calls), Err(Fault::Limit));
    }

    #[test]
    fn cancelled_first_search_reopens_with_one_prepaid_call() {
        let mut i = inspector(DATA, "v1");
        i.cancel.cancel();
        assert_eq!(i.guest_call("grep", GREP), Err(Fault::Cancelled));
        let mut resumed = inspector(DATA, "v1");
        resumed.restore(i.ledger()).unwrap();
        assert!(resumed.matches_reservation(&[("grep", GREP)]));
        assert_eq!(resumed.guest_call("grep", GREP).unwrap().items.len(), 2);
        assert_eq!(resumed.calls(), 1);
        assert_eq!(resumed.bytes_read(), DATA.len());
        assert!(!resumed.has_reservation());
    }

    #[test]
    fn faults_settle_in_completion_order_and_keep_the_successful_page() {
        for first in [0, 1] {
            for (faults, pages, bytes) in [
                ([Some(Fault::Denied), None], 2, 2 * DATA.len()),
                ([None, Some(Fault::Stale)], 2, 3 * DATA.len()),
                ([Some(Fault::Denied), Some(Fault::Stale)], 1, 2 * DATA.len()),
            ] {
                let (mut i, [left, right], reads) = prepared(first, faults, 3);
                let replies = i.pair([("read", &left), ("read", &right)]).unwrap();
                assert_eq!(*reads.entries.lock().unwrap(), [1, 1]);
                assert_eq!(replies.len(), 2);
                for ((lane, result, ledger), expected) in replies.iter().zip([first, 1 - first]) {
                    assert_eq!(*lane, expected);
                    assert_eq!(result.as_ref().err(), faults[expected].as_ref());
                    assert_eq!(ledger.calls, 3);
                    assert_eq!(BYTES - ledger.remaining, bytes);
                    assert_eq!(ledger.has_reservation(), expected == first);
                    if let Ok(page) = result {
                        assert_eq!(page.items[0].path, ["src.rs", "right.rs"][expected]);
                        assert_eq!(page.text.as_deref(), Some([DATA, "hello\n"][expected]));
                        assert!(
                            i.ledger
                                .pages
                                .contains(&Proof::Read(page_digest(page).unwrap()))
                        );
                    }
                }
                assert_eq!(i.ledger.pages.len(), pages);
                assert_eq!(i.ledger, replies[1].2);
                assert!(!i.has_reservation());
            }
        }
    }

    #[test]
    fn worker_panics_preserve_sibling_receipts_and_both_read_charges() {
        for first in [0, 1] {
            for panics in [[true, false], [false, true], [true, true]] {
                let (mut i, [left, right], reads) =
                    prepared_with_panics(first, [None, None], panics, 1);
                let calls = [("read", left.as_str()), ("read", right.as_str())];
                let mut expected = i.ledger();
                expected.calls += 2;
                expected.remaining -= 2 * DATA.len();
                let replies = i.pair(calls).unwrap();
                assert_eq!(*reads.entries.lock().unwrap(), [1, 1]);
                assert_eq!(replies.len(), 2);

                for (position, (lane, result, ledger)) in replies.iter().enumerate() {
                    assert_eq!(*lane, [first, 1 - first][position]);
                    if panics[*lane] {
                        assert_eq!(*result, Err(Fault::Unsupported));
                    } else {
                        let page = result.as_ref().unwrap();
                        let span = &page.items[0];
                        assert_eq!(span.path, ["src.rs", "right.rs"][*lane]);
                        assert_eq!(page.text.as_deref(), Some("hello\n"));
                        expected.pages.push(Proof::Read(page_digest(page).unwrap()));
                        expected
                            .refs
                            .insert(span.handle.clone(), Reference::File(span.clone()));
                        if let Some(next) = &page.next {
                            let offset = &ledger.refs[next];
                            assert!(matches!(offset, Reference::Offset(_)));
                            expected.refs.insert(next.clone(), offset.clone());
                        }
                    }
                    expected.reserved_lane = (position == 0).then(|| lane_key(calls[1 - lane]));
                    assert_eq!(*ledger, expected);
                }
                assert_eq!(i.ledger(), expected);
                assert!(!i.has_reservation());
                assert_eq!(i.resume_lane("read", &left), Err(Fault::Denied));
                assert_eq!(i.resume_lane("read", &right), Err(Fault::Denied));
            }
        }
    }

    #[test]
    fn admission_resolves_both_handles_before_io() {
        let mut i = inspector(DATA, "v1");
        assert_eq!(
            i.pair([
                ("grep", GREP),
                ("read", r#"{"handle":"unknown","count":1}"#)
            ]),
            Err(Fault::Denied)
        );
        assert_eq!(i.calls(), 2);
        assert_eq!(i.bytes_read(), 0);
        i.ledger.calls = 31;
        assert_eq!(i.pair([("grep", GREP); 2]), Err(Fault::Limit));
        assert_eq!(i.calls(), 31);
        assert_eq!(i.bytes_read(), 0);
    }

    #[test]
    fn scans_share_the_remaining_bytes_without_overspending() {
        let mut i = inspector(DATA, "v1");
        i.ledger.remaining = 2 * DATA.len() - 1;
        let replies = i
            .pair([("find", r#"{"glob":"*.rs"}"#), ("grep", GREP)])
            .unwrap();
        for (n, result, _) in replies {
            let page = result.unwrap();
            if n == 0 {
                assert_eq!(page.items.len(), 1)
            } else {
                assert_eq!(page.partial, [Partial::SourceLimit]);
            }
        }
        assert_eq!(i.ledger.remaining, DATA.len() - 1);
        assert_eq!(i.calls(), 2);
    }
}

#[test]
fn a_complete_miss_requires_the_same_sources_after_reopen() {
    let mut original = inspector("other", "before");
    let miss = original.execute("grep", GREP).unwrap();
    assert!(miss.complete && miss.items.is_empty());
    let bytes = serde_json::to_vec(&original.ledger()).unwrap();
    let mut changed = inspector(DATA, "after");
    changed
        .restore(serde_json::from_slice(&bytes).unwrap())
        .unwrap();
    assert_eq!(changed.revalidate([&miss]), Err(Fault::Stale));
    assert_eq!(changed.calls(), 1);
    assert_eq!(changed.bytes_read(), "other".len() + DATA.len());
}

#[cfg(target_os = "linux")]
#[test]
fn unique_hit_depends_on_nonmatching_files_and_directory_membership() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("a"), "hello").unwrap();
    std::fs::write(src.join("b"), "other").unwrap();
    let mut i = Inspector::open(root.path(), vec!["src".into()]).unwrap();
    let hit = i.execute("grep", GREP).unwrap();
    assert!(hit.complete && hit.items.len() == 1);
    i.revalidate([&hit]).unwrap();
    assert_eq!(i.bytes_read(), 20);
    std::fs::write(src.join("b"), "hello").unwrap();
    assert_eq!(i.revalidate([&hit]), Err(Fault::Stale));
    let miss = i.execute("find", r#"{"glob":"src/*.rs"}"#).unwrap();
    assert!(miss.complete && miss.items.is_empty());
    std::fs::write(src.join("c.rs"), "hello").unwrap();
    assert_eq!(i.revalidate([&miss]), Err(Fault::Stale));
    assert_eq!(i.calls(), 2);
}

#[test]
fn legacy_digest_cannot_authorize_a_search_even_with_an_identical_new_miss() {
    let mut original = inspector("other", "v1");
    let miss = original.execute("grep", GREP).unwrap();
    let mut old = serde_json::to_value(original.ledger()).unwrap();
    old["pages"] = json!([page_digest(&miss).unwrap()]);
    let mut restored = inspector("other", "v1");
    restored
        .restore(serde_json::from_value(old).unwrap())
        .unwrap();
    assert_eq!(restored.revalidate([&miss]), Err(Fault::Denied));
    assert_eq!(restored.execute("grep", GREP).unwrap(), miss);
    assert_eq!(restored.revalidate([&miss]), Err(Fault::Denied));
}

#[test]
fn validation_rejects_invalid_handles_and_globs_without_io() {
    let i = inspector(DATA, "v1");
    let ledger = i.ledger();
    ledger.validate("grep", GREP).unwrap();
    for (name, args) in [
        ("find", r#"{"glob":"["}"#),
        ("read", r#"{"handle":"unknown","count":1}"#),
        ("grep", r#"{"query":"x","after":"unknown"}"#),
    ] {
        assert_eq!(ledger.validate(name, args), Err(Fault::Denied));
    }
    assert_eq!(i.ledger(), Ledger::default());
}

#[test]
fn complete_searches_share_coverage_only_within_one_pass() {
    let mut i = inspector(DATA, "v1");
    let hits = i.execute("grep", GREP).unwrap();
    let miss = i.execute("grep", r#"{"query":"nothing"}"#).unwrap();
    i.revalidate([&hits, &miss]).unwrap();
    assert_eq!(i.bytes_read(), 3 * DATA.len());
    i.revalidate([&miss, &hits]).unwrap();
    assert_eq!(i.bytes_read(), 4 * DATA.len());
    let mut invalid = hits.clone();
    invalid.items[0].start += 1;
    assert_eq!(i.revalidate([&hits, &invalid]), Err(Fault::Denied));
    assert_eq!(i.calls(), 2);
}

#[test]
fn a_fresh_scan_cannot_vouch_for_a_different_source_revision() {
    let mut first = inspector(DATA, "v1");
    let old = first.execute("grep", GREP).unwrap();
    let mut current = inspector(DATA, "v2");
    current.restore(first.ledger()).unwrap();
    let fresh = current.execute("grep", GREP).unwrap();
    assert_eq!(current.revalidate([&fresh, &old]), Err(Fault::Stale));
}

#[test]
fn model_page_budget_counts_both_layers_of_json_escaping() {
    let sample = "π\t\r\u{08}\u{0c}\u{1f}\\\"\n";
    let cost = serde_json::to_string(&json!(sample).to_string())
        .unwrap()
        .len()
        - serde_json::to_string(&json!("").to_string()).unwrap().len();
    let text = format!("{sample}{}", "x".repeat(MODEL_TEXT_TARGET - cost));
    assert_eq!(model_read_len(&text, 2), Ok(text.len()));
    assert_eq!(model_read_len(&(text + "x"), 2), Ok(sample.len()));
    assert_eq!(
        model_read_len(&format!("{}\nnext", "x".repeat(4200)), 2),
        Ok(4201)
    );
    assert_eq!(model_read_len(&"x".repeat(8193), 1), Err(Fault::Limit));
    assert_eq!(model_read_len("", 1), Ok(0));
}

// The second source fails after a first page has begun to accumulate. A
// second variant delivers a read just as ownership of the call is revoked.
struct InterruptedWorkspace {
    cancel_at_reply: bool,
}

impl Files for InterruptedWorkspace {
    fn files(&self, _: &CancellationToken) -> Result<(Vec<String>, bool), Fault> {
        Ok((vec!["src.rs".into(), "unavailable.rs".into()], true))
    }

    fn source(
        &self,
        path: &str,
        remaining: &mut usize,
        cancel: &CancellationToken,
    ) -> Result<Source, Fault> {
        if path == "unavailable.rs" {
            return Err(Fault::Denied);
        }
        let source = Mock {
            text: DATA,
            revision: "v1",
        }
        .source(path, remaining, cancel)?;
        if self.cancel_at_reply {
            cancel.cancel();
        }
        Ok(source)
    }
}

#[test]
fn interrupted_workspaces_keep_charges_without_publishing_unreturned_handles() {
    for cancel_at_reply in [false, true] {
        let mut first = inspector(DATA, "v1");
        let hits = first.execute("grep", GREP).unwrap();
        let raw = json!({"handle":hits.items[0].handle,"count":1}).to_string();
        let before = first.ledger();
        first.files = std::sync::Arc::new(InterruptedWorkspace { cancel_at_reply });
        if cancel_at_reply {
            assert_eq!(first.execute("read", &raw), Err(Fault::Cancelled));
        } else {
            assert_eq!(first.execute("grep", GREP), Err(Fault::Denied));
        }
        assert_eq!(first.calls(), 2);
        assert_eq!(first.bytes_read(), 2 * DATA.len());
        let mut reopened = inspector(DATA, "v1");
        let record = serde_json::to_vec(&first.ledger()).unwrap();
        reopened
            .restore(serde_json::from_slice(&record).unwrap())
            .unwrap();
        assert_eq!(reopened.ledger.refs, before.refs);
        assert_eq!(reopened.ledger.pages, before.pages);
        let page = reopened.execute("read", &raw).unwrap();
        assert_eq!(page.text.as_deref(), Some("hello\n"));
        assert!(page.next.is_some());
    }
}

#[cfg(feature = "guest")]
#[test]
fn a_resumed_lane_keeps_only_the_successful_siblings_handles_after_failure() {
    let mut original = inspector(DATA, "v1");
    let pair = original.pair([("grep", GREP); 2]).unwrap();
    let (_, page, saved) = &pair[0];
    assert_eq!(page.as_ref().unwrap().items.len(), 2);
    let mut resumed = Inspector::new(Box::new(InterruptedWorkspace {
        cancel_at_reply: false,
    }));
    resumed.restore(saved.clone()).unwrap();
    assert_eq!(resumed.resume_lane("grep", GREP), Err(Fault::Denied));
    assert!(!resumed.has_reservation());
    assert_eq!(resumed.calls(), 2);
    assert_eq!(resumed.bytes_read(), 3 * DATA.len());
    assert_eq!(resumed.ledger.refs, saved.refs);
    assert_eq!(resumed.ledger.pages, saved.pages);
}
