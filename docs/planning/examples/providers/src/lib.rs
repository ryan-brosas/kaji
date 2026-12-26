//! Offline model of a provider adapter's normalized call stream and route policy.
#[cfg(test)]
mod tests {
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    #[derive(Debug, Default)]
    struct Attempt {
        id: u64,
        closed: bool,
        draft: String,
        calls: BTreeMap<u32, Call>,
        ids: BTreeSet<String>,
    }
    #[derive(Debug)]
    struct Call {
        wire_id: String,
        args: String,
        ended: bool,
    }

    enum Event<'a> {
        Text(&'a str),
        Start(u32, &'a str),
        Delta(u32, &'a str),
        End(u32),
        Finish,
        Interrupted,
    }
    use Event::*;

    // The fixture catalog contains only lookup({id: u64}). A successful commit
    // returns a batch for the dispatcher. No delta individually yields a call.
    #[derive(Debug, PartialEq)]
    struct Commit {
        text: String,
        calls: Vec<(String, u64)>,
    }

    impl Attempt {
        fn push(&mut self, id: u64, event: Event<'_>) -> Result<Option<Commit>, &'static str> {
            if self.closed || id != self.id {
                return Ok(None);
            }
            // Fail closed on any early error in the transition.
            self.closed = true;
            match event {
                Text(t) => self.draft.push_str(t),
                Start(index, wire_id) => {
                    if wire_id.is_empty()
                        || self.calls.contains_key(&index)
                        || !self.ids.insert(wire_id.into())
                    {
                        return Err("duplicate or empty identity");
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
                Delta(index, piece) => {
                    let c = self.calls.get_mut(&index).ok_or("missing start")?;
                    if c.ended || c.args.len() + piece.len() > 1024 {
                        return Err("unexpected delta");
                    }
                    c.args.push_str(piece);
                }
                End(index) => {
                    let c = self.calls.get_mut(&index).ok_or("missing start")?;
                    if c.ended {
                        return Err("duplicate end");
                    }
                    c.ended = true;
                }
                Interrupted => return Err("interrupted"),
                Finish => {
                    let mut calls = Vec::new();
                    for c in self.calls.values() {
                        if !c.ended {
                            return Err("incomplete call");
                        }
                        let v: Value = serde_json::from_str(&c.args).map_err(|_| "bad JSON")?;
                        let obj = v.as_object().filter(|m| m.len() == 1).ok_or("schema")?;
                        let n = obj.get("id").and_then(Value::as_u64).ok_or("schema")?;
                        calls.push((c.wire_id.clone(), n));
                    }
                    if calls.is_empty() && self.draft.is_empty() {
                        return Err("empty completion");
                    }
                    return Ok(Some(Commit {
                        text: self.draft.clone(),
                        calls,
                    }));
                }
            }
            self.closed = false;
            Ok(None)
        }
    }

    #[test]
    fn interleaving_uses_declared_order_and_emits_once() {
        let mut a = Attempt::default();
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
            a.push(0, Finish).unwrap().unwrap().calls,
            [("a".into(), 1), ("b".into(), 2)]
        );
        assert_eq!(a.push(0, Finish), Ok(None));
    }

    #[test]
    fn incomplete_or_invalid_sibling_blocks_entire_batch() {
        for (raw, ended) in [("{", true), (r#"{"id":"2"}"#, true), (r#"{"id":2}"#, false)] {
            let mut a = Attempt::default();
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
            assert!(a.push(0, Finish).is_err());
            assert_eq!(a.push(0, Finish), Ok(None));
        }
    }

    #[test]
    fn interrupted_attempt_cannot_complete_or_contaminate_its_successor() {
        let mut old = Attempt::default();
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
        let mut next = Attempt {
            id: 1,
            ..Default::default()
        };
        next.push(1, Text("replacement")).unwrap();
        assert_eq!(next.push(0, Text("late")), Ok(None));
        assert_eq!(next.push(0, Finish), Ok(None));
        assert_eq!(
            next.push(1, Finish).unwrap().unwrap(),
            Commit {
                text: "replacement".into(),
                calls: vec![]
            }
        );
    }

    #[test]
    fn duplicate_wire_id_and_oversized_arguments_close_stream() {
        for e in [Start(1, "a"), Delta(0, &"x".repeat(1025))] {
            let mut a = Attempt::default();
            a.push(0, Start(0, "a")).unwrap();
            assert!(a.push(0, e).is_err());
            assert_eq!(a.push(0, Finish), Ok(None));
        }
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
