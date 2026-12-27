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
    second.revalidate(&hits).unwrap();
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
    next.revalidate(&page).unwrap();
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
        assert_eq!(other.revalidate(&read), Err(Fault::Stale));
        assert_eq!(other.bytes_read(), 3 * DATA.len());
    }
    read.text = Some("forged".into());
    assert_eq!(source.revalidate(&read), Err(Fault::Denied));
    source.reset();
    assert_eq!(source.revalidate(&hits), Err(Fault::Denied));
    let fresh = source.execute("grep", GREP).unwrap();
    assert_ne!(hits.items[0].handle, fresh.items[0].handle);
    let cancel = CancellationToken::new();
    source.set_cancel(cancel.clone());
    cancel.cancel();
    assert_eq!(source.revalidate(&fresh), Err(Fault::Cancelled));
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
    assert_eq!(target.revalidate(&hits), Err(Fault::Limit));
}
