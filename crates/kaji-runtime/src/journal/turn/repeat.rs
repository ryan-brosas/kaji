//! Consecutive calls in a turn, including calls hidden by context folding.
//! Replay the bounded call list instead of persisting a second counter.
use super::Turn;

#[derive(Default)]
pub(crate) struct Repeats {
    last: Option<String>,
    count: usize,
}

impl Turn {
    pub(crate) fn repeats(&self) -> Result<Repeats, &'static str> {
        let mut repeats = Repeats::default();
        for call in self.batches.iter().flat_map(|batch| &batch.calls) {
            repeats.observe(&call.name, &call.arguments)?;
        }
        Ok(repeats)
    }
}

impl Repeats {
    pub(crate) fn observe(&mut self, name: &str, raw: &str) -> Result<(), &'static str> {
        if name != "fabric_exec" {
            *self = Self::default();
            return Ok(());
        }
        let current = crate::guest::fingerprint(raw)?;
        if self.last.as_ref() != Some(&current) {
            self.count = 0;
            self.last = Some(current);
        }
        self.count += 1;
        Ok(())
    }

    pub(crate) fn warning(&self) -> Option<String> {
        (self.count >= 3).then(||format!(
            " You have repeated the same fabric_exec program and inputs {} times. The sixth identical call will be blocked. Change your approach or finish.",
            self.count
        ))
    }

    pub(crate) fn blocked(&self) -> bool {
        self.count >= 6
    }
}

#[test]
fn matches_fabric_repeat_guard_on_reordered_and_changed_payloads() {
    // da33bf1, src/repeat-guard.ts. Each row is count, warn, block.
    let mut guard = Repeats::default();
    let mut results = vec![];
    for raw in [
        r#"{"source":"a"}"#,
        r#"{"source":"a","payloads":{}}"#,
        r#"{"source":"a"}"#,
        r#"{"source":"a","payloads":{"x":"1","y":"2"}}"#,
        r#"{"source":"a","payloads":{"y":"2","x":"1"}}"#,
        r#"{"source":"a","payloads":{"x":"1","y":"2"}}"#,
        r#"{"source":"a","payloads":{"x":"1","y":"2"}}"#,
        r#"{"source":"a","payloads":{"x":"1","y":"2"}}"#,
        r#"{"source":"a","payloads":{"x":"1","y":"2"}}"#,
        r#"{"source":"a","payloads":{"x":"2","y":"2"}}"#,
        r#"{"source":"b","payloads":{"x":"2","y":"2"}}"#,
    ] {
        guard.observe("fabric_exec", raw).unwrap();
        results.push((guard.count, guard.warning().is_some(), guard.blocked()));
    }
    assert_eq!(
        serde_json::to_string(&results).unwrap(),
        "[[1,false,false],[2,false,false],[3,true,false],[1,false,false],[2,false,false],[3,true,false],[4,true,false],[5,true,false],[6,true,true],[1,false,false],[1,false,false]]"
    );
}
