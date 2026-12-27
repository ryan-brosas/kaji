//! Offline model of a provider adapter's normalized call stream and route policy.
use std::collections::BTreeMap;

const MAX_TEXT_BYTES: usize = 64 * 1024;
const MAX_WIRE_ID_BYTES: usize = 256;
const MAX_CALLS: usize = 64;
const MAX_ARGUMENT_BYTES: usize = 1024;

/// Assembles one attempt. An error or finish closes it, and events for other IDs
/// are ignored. Limits are 65,536 text bytes, 256 bytes per wire ID, 64 calls,
/// and 1,024 argument bytes per call.
///
/// ```
/// use kaji_provider_experiment::{Attempt, Event};
/// let mut attempt = Attempt::new(7);
/// attempt.push(7, Event::Start(0, "call-7")).unwrap();
/// attempt.push(7, Event::Delta(0, r#"{"id":7}"#)).unwrap();
/// attempt.push(7, Event::End(0)).unwrap();
/// let completion = attempt.push(7, Event::Finish).unwrap().unwrap();
/// assert_eq!(completion.calls[0], ("call-7".into(), r#"{"id":7}"#.into()));
/// ```
#[derive(Debug)]
pub struct Attempt {
    id: u64,
    closed: bool,
    draft: String,
    calls: BTreeMap<u32, Call>,
}

#[derive(Debug)]
struct Call {
    wire_id: String,
    args: String,
    ended: bool,
}

/// A normalized stream event. Indices preserve declaration order even if calls end out of order.
#[derive(Debug)]
pub enum Event<'a> {
    /// Append text to the draft.
    Text(&'a str),
    /// Start a call at the slot with its provider wire ID.
    Start(u32, &'a str),
    /// Append an argument fragment to a started call.
    Delta(u32, &'a str),
    /// End a started call.
    End(u32),
    /// Complete the whole response once all calls have ended.
    Finish,
    /// Abandon this attempt.
    Interrupted,
}

/// A completed draft and unvalidated calls in slot order.
#[derive(Debug, PartialEq, Eq)]
pub struct Completion {
    /// Accumulated text.
    pub text: String,
    /// Provider wire ID and raw argument string for each call.
    /// Callers must parse and validate the arguments before use.
    pub calls: Vec<(String, String)>,
}

impl Attempt {
    /// Start an empty attempt with the given ID.
    pub fn new(id: u64) -> Self {
        Self {
            id,
            closed: false,
            draft: String::new(),
            calls: BTreeMap::new(),
        }
    }

    /// Apply one event. Only a successful finish returns a completion.
    /// Invalid transitions, limit violations and interruption close the attempt.
    pub fn push(&mut self, id: u64, event: Event<'_>) -> Result<Option<Completion>, &'static str> {
        if self.closed || id != self.id {
            return Ok(None);
        }
        // Keep the attempt closed on every error or finish.
        self.closed = true;
        match event {
            Event::Text(text) => {
                if text.len() > MAX_TEXT_BYTES - self.draft.len() {
                    return Err("text exceeds limit");
                }
                self.draft.push_str(text);
            }
            Event::Start(index, wire_id) => {
                if wire_id.is_empty()
                    || wire_id.len() > MAX_WIRE_ID_BYTES
                    || self.calls.contains_key(&index)
                    || self.calls.values().any(|call| call.wire_id == wire_id)
                {
                    return Err("invalid or duplicate identity");
                }
                if self.calls.len() >= MAX_CALLS {
                    return Err("too many calls");
                }
                self.calls.insert(
                    index,
                    Call {
                        wire_id: wire_id.into(),
                        args: String::new(),
                        ended: false,
                    },
                );
            }
            Event::Delta(index, piece) => {
                let call = self.calls.get_mut(&index).ok_or("missing start")?;
                if call.ended || piece.len() > MAX_ARGUMENT_BYTES - call.args.len() {
                    return Err("unexpected delta");
                }
                call.args.push_str(piece);
            }
            Event::End(index) => {
                let call = self.calls.get_mut(&index).ok_or("missing start")?;
                if call.ended {
                    return Err("duplicate end");
                }
                call.ended = true;
            }
            Event::Interrupted => return Err("interrupted"),
            Event::Finish => {
                if self.calls.values().any(|call| !call.ended) {
                    return Err("incomplete call");
                }
                if self.calls.is_empty() && self.draft.is_empty() {
                    return Err("empty completion");
                }
                let calls = std::mem::take(&mut self.calls)
                    .into_values()
                    .map(|call| (call.wire_id, call.args))
                    .collect();
                return Ok(Some(Completion {
                    text: std::mem::take(&mut self.draft),
                    calls,
                }));
            }
        }
        self.closed = false;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{Attempt, Completion, Event, Event::*};
    use serde_json::Value;

    // The fixture catalog contains only lookup({id: u64}). No delta yields a call.
    #[derive(Debug, PartialEq)]
    struct Commit {
        text: String,
        calls: Vec<(String, u64)>,
    }

    fn lookup(
        attempt: &mut Attempt,
        id: u64,
        event: Event<'_>,
    ) -> Result<Option<Commit>, &'static str> {
        let Some(Completion { text, calls }) = attempt.push(id, event)? else {
            return Ok(None);
        };
        let mut validated = Vec::with_capacity(calls.len());
        for (wire_id, args) in calls {
            let v: Value = serde_json::from_str(&args).map_err(|_| "bad JSON")?;
            let obj = v.as_object().filter(|m| m.len() == 1).ok_or("schema")?;
            let n = obj.get("id").and_then(Value::as_u64).ok_or("schema")?;
            validated.push((wire_id, n));
        }
        Ok(Some(Commit {
            text,
            calls: validated,
        }))
    }

    #[test]
    fn interleaving_uses_declared_order_and_emits_once() {
        let mut a = Attempt::new(0);
        for event in [
            Start(0, "a"),
            Delta(0, "{\"id\":"),
            Start(1, "b"),
            Delta(1, r#"{"id":2}"#),
            End(1),
            Delta(0, "1}"),
            End(0),
        ] {
            assert_eq!(a.push(0, event), Ok(None));
        }
        assert_eq!(
            lookup(&mut a, 0, Finish).unwrap().unwrap().calls,
            [("a".into(), 1), ("b".into(), 2)]
        );
        assert_eq!(a.push(0, Finish), Ok(None));
    }

    #[test]
    fn incomplete_or_invalid_sibling_blocks_entire_batch() {
        for (raw, ended) in [("{", true), (r#"{"id":"2"}"#, true), (r#"{"id":2}"#, false)] {
            let mut a = Attempt::new(0);
            for e in [
                Start(0, "a"),
                Delta(0, r#"{"id":1}"#),
                End(0),
                Start(1, "b"),
                Delta(1, raw),
            ] {
                assert_eq!(a.push(0, e), Ok(None));
            }
            if ended {
                a.push(0, End(1)).unwrap();
            }
            assert!(lookup(&mut a, 0, Finish).is_err());
            assert_eq!(a.push(0, Finish), Ok(None));
        }
    }

    #[test]
    fn interrupted_attempt_cannot_complete_or_contaminate_its_successor() {
        let mut old = Attempt::new(0);
        for e in [
            Text("draft"),
            Start(0, "a"),
            Delta(0, r#"{"id":1}"#),
            End(0),
        ] {
            assert_eq!(old.push(0, e), Ok(None));
        }
        assert!(old.push(0, Interrupted).is_err());
        assert_eq!(old.push(0, Finish), Ok(None));
        let mut next = Attempt::new(1);
        next.push(1, Text("replacement")).unwrap();
        assert_eq!(next.push(0, Text("late")), Ok(None));
        assert_eq!(next.push(0, Finish), Ok(None));
        assert_eq!(
            lookup(&mut next, 1, Finish).unwrap().unwrap(),
            Commit {
                text: "replacement".into(),
                calls: vec![]
            }
        );
    }

    #[test]
    fn duplicate_wire_id_and_oversized_arguments_close_stream() {
        for e in [Start(1, "a"), Delta(0, &"x".repeat(1025))] {
            let mut a = Attempt::new(0);
            a.push(0, Start(0, "a")).unwrap();
            assert!(a.push(0, e).is_err());
            assert_eq!(a.push(0, Finish), Ok(None));
        }
    }

    #[test]
    fn raw_completion_preserves_slot_order_without_parsing() {
        let mut a = Attempt::new(42);
        for event in [
            Start(9, "later"),
            Delta(9, "not JSON"),
            End(9),
            Start(2, "earlier"),
            Delta(2, r#"{"other":1}"#),
            End(2),
            Text("draft"),
        ] {
            assert_eq!(a.push(42, event), Ok(None));
        }
        assert_eq!(
            a.push(42, Finish).unwrap().unwrap(),
            Completion {
                text: "draft".into(),
                calls: vec![
                    ("earlier".into(), r#"{"other":1}"#.into()),
                    ("later".into(), "not JSON".into()),
                ],
            }
        );
        assert_eq!(a.push(42, Finish), Ok(None));
    }

    #[test]
    fn text_and_wire_id_limits_count_bytes_and_close_on_overflow() {
        let text = "é".repeat(32_768);
        let mut a = Attempt::new(0);
        a.push(0, Text(&text)).unwrap();
        assert_eq!(a.push(0, Finish).unwrap().unwrap().text, text);
        let mut a = Attempt::new(0);
        a.push(0, Text(&text)).unwrap();
        assert!(a.push(0, Text("x")).is_err());
        assert_eq!(a.push(0, Finish), Ok(None));

        let wire_id = "é".repeat(128);
        let mut a = Attempt::new(0);
        a.push(0, Start(0, &wire_id)).unwrap();
        a.push(0, End(0)).unwrap();
        assert_eq!(a.push(0, Finish).unwrap().unwrap().calls[0].0, wire_id);
        let mut a = Attempt::new(0);
        assert!(a.push(0, Start(0, &(wire_id + "é"))).is_err());
        assert_eq!(a.push(0, Finish), Ok(None));
    }

    #[test]
    fn argument_limit_applies_to_accumulated_bytes() {
        let fragment = "é".repeat(256);
        let mut a = Attempt::new(0);
        a.push(0, Start(0, "a")).unwrap();
        a.push(0, Delta(0, &fragment)).unwrap();
        a.push(0, Delta(0, &fragment)).unwrap();
        a.push(0, End(0)).unwrap();
        assert_eq!(a.push(0, Finish).unwrap().unwrap().calls[0].1.len(), 1024);

        let mut a = Attempt::new(0);
        a.push(0, Start(0, "a")).unwrap();
        a.push(0, Delta(0, &fragment)).unwrap();
        a.push(0, Delta(0, &fragment)).unwrap();
        assert!(a.push(0, Delta(0, "x")).is_err());
        assert_eq!(a.push(0, Finish), Ok(None));
    }

    #[test]
    fn call_limit_accepts_64_and_rejects_the_next_call() {
        let mut complete = Attempt::new(0);
        let mut overflow = Attempt::new(0);
        for i in 0..64 {
            let wire_id = format!("call-{i}");
            complete.push(0, Start(i, &wire_id)).unwrap();
            complete.push(0, End(i)).unwrap();
            overflow.push(0, Start(i, &wire_id)).unwrap();
        }
        assert_eq!(complete.push(0, Finish).unwrap().unwrap().calls.len(), 64);
        assert_eq!(overflow.push(0, Start(64, "extra")), Err("too many calls"));
        assert_eq!(overflow.push(0, Finish), Ok(None));
    }

    #[test]
    fn invalid_call_transitions_close_stream() {
        for event in [Start(0, "different"), Delta(1, "{}"), End(1)] {
            let mut a = Attempt::new(0);
            a.push(0, Start(0, "a")).unwrap();
            assert!(a.push(0, event).is_err());
            assert_eq!(a.push(0, Finish), Ok(None));
        }
        let mut a = Attempt::new(0);
        a.push(0, Start(0, "a")).unwrap();
        a.push(0, End(0)).unwrap();
        assert!(a.push(0, Delta(0, "{}")).is_err());
        assert_eq!(a.push(0, Finish), Ok(None));
    }

    #[derive(Clone, Copy)]
    struct Route {
        name: &'static str,
        allowed: bool,
        tools: bool,
        window: u32,
    }
    const GOOD: Route = Route {
        name: "secondary",
        allowed: true,
        tools: true,
        window: 8192,
    };
    #[derive(Clone, Copy, PartialEq)]
    enum Failure {
        TransientBeforeOutput,
        Auth,
        Cancelled,
        UnknownOutcome,
    }
    fn fallback(
        routes: &[Route],
        failure: Failure,
        remaining: u8,
        pinned: bool,
    ) -> Option<&'static str> {
        if failure != Failure::TransientBeforeOutput || remaining == 0 || pinned {
            return None;
        }
        routes
            .iter()
            .find(|r| r.allowed && r.tools && r.window >= 8192)
            .map(|r| r.name)
    }

    #[test]
    fn fallback_requires_policy_capabilities_and_headroom() {
        let blocked = [
            Route {
                allowed: false,
                ..GOOD
            },
            Route {
                tools: false,
                ..GOOD
            },
            Route {
                window: 8191,
                ..GOOD
            },
        ];
        assert_eq!(
            fallback(&blocked, Failure::TransientBeforeOutput, 1, false),
            None
        );
        assert_eq!(
            fallback(&[GOOD], Failure::TransientBeforeOutput, 1, false),
            Some("secondary")
        );
    }

    #[test]
    fn no_silent_reroute_after_auth_cancel_uncertainty_or_explicit_pin() {
        for f in [Failure::Auth, Failure::Cancelled, Failure::UnknownOutcome] {
            assert_eq!(fallback(&[GOOD], f, 1, false), None);
        }
        assert_eq!(
            fallback(&[GOOD], Failure::TransientBeforeOutput, 0, false),
            None
        );
        assert_eq!(
            fallback(&[GOOD], Failure::TransientBeforeOutput, 1, true),
            None
        );
    }
}
