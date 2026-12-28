use super::{dispatch::Files, workspace::Source, *};
use serde_json::json;
use std::{fs, process::Command};
use tokio_util::sync::CancellationToken;

impl Inspector {
    pub(crate) fn simulated() -> Self {
        Self::new(Box::new(Remote))
    }
}

struct Remote;
impl Files for Remote {
    fn files(&self, _: &CancellationToken) -> Result<(Vec<String>, bool), Fault> {
        Ok((vec!["tests/cli.rs".into()], true))
    }
    fn source(
        &self,
        path: &str,
        remaining: &mut usize,
        _: &CancellationToken,
    ) -> Result<Source, Fault> {
        assert_eq!(path, "tests/cli.rs");
        let text = "fn remote_only() {}\n".to_string();
        *remaining -= text.len();
        Ok(Source {
            text,
            revision: "remote".into(),
        })
    }
}

#[test]
fn remote_needs_no_controller_root() {
    let mut inspector = Inspector::simulated();
    let page = inspector
        .execute("grep", r#"{"query":"remote_only"}"#)
        .unwrap();
    let result = inspector
        .execute(
            "read",
            &json!({"handle":page.items[0].handle,"count":1}).to_string(),
        )
        .unwrap();
    assert_eq!(result.text.as_deref(), Some("fn remote_only() {}\n"));
    assert_eq!(inspector.calls(), 2);
}

#[test]
fn rejected_attempts_charge_calls_but_reveal_nothing() {
    let mut inspector = Inspector::simulated();
    for (name, args) in [
        ("shell", "{}"),
        ("grep", r#"{"query":"x","query":"y"}"#),
        ("read", r#"{"handle":"x","count":65}"#),
        ("find", r#"{"glob":"../*"}"#),
        ("grep", r#"{"query":"x","path":"secret"}"#),
    ] {
        assert_eq!(inspector.execute(name, args), Err(Fault::Denied));
    }
    assert_eq!(inspector.calls(), 5);
    assert_eq!(inspector.bytes_read(), 0);
    inspector.cancellation()();
    assert_eq!(
        inspector.execute("find", r#"{"glob":"**"}"#),
        Err(Fault::Cancelled)
    );
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    #[test]
    fn shuffled_git_tree_scopes_hits_and_rejects_drift() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(dir)
                .status()
                .unwrap()
                .success()
        );
        let marker = "PRIVATE_UNRELATED_LINE";
        let main = include_str!("../../../../tests/fixtures/inspect/repo/src/main.rs");
        let test = format!(
            "{}\n// {marker}\n",
            include_str!("../../../../apps/cli/tests/cli.rs")
        );
        for (folder, name, text) in [
            ("beta", "branch.rs", main),
            ("notes", "unrelated.txt", marker),
            ("alpha", "cover.rs", &test),
        ] {
            fs::create_dir(dir.join(folder)).unwrap();
            fs::write(dir.join(folder).join(name), text).unwrap();
        }
        let mut scan = Inspector::open(dir, vec!["alpha".into(), "beta".into()]).unwrap();
        let found = scan.execute("find", r#"{"glob":"**/*.rs"}"#).unwrap();
        assert_eq!(
            found
                .items
                .iter()
                .map(|s| s.path.as_str())
                .collect::<Vec<_>>(),
            ["alpha/cover.rs", "beta/branch.rs"]
        );
        let hit = scan
            .execute("grep", r#"{"query":"eprintln!(\"Invalid arguments."}"#)
            .unwrap()
            .items
            .remove(0);
        let branch = scan
            .execute("read", &json!({"handle":hit.handle,"count":2}).to_string())
            .unwrap();
        assert!(branch.text.unwrap().contains("ExitCode::from(2)"));
        let test_hit = scan
            .execute("grep", r#"{"query":"fn rejects_extra_arguments"}"#)
            .unwrap()
            .items
            .remove(0);
        let cover = scan
            .execute(
                "read",
                &json!({"handle":test_hit.handle,"count":3}).to_string(),
            )
            .unwrap();
        assert!(cover.text.unwrap().contains("Some(2)"));
        let mut direct = Inspector::open(dir, vec!["alpha/cover.rs".into()]).unwrap();
        let hit = direct
            .execute("grep", r#"{"query":"fn rejects_extra_arguments"}"#)
            .unwrap()
            .items
            .remove(0);
        let request = json!({"handle":hit.handle,"count":3}).to_string();
        let page = direct.execute("read", &request).unwrap();
        assert!(page.text.as_ref().unwrap().contains("Some(2)"));
        assert!(!serde_json::to_string(&page).unwrap().contains(marker));
        assert_eq!(direct.calls(), 2);
        assert_eq!(direct.bytes_read(), 2 * test.len());
        println!(
            "direct trace: {} logical operations, {} physical bytes",
            direct.calls(),
            direct.bytes_read()
        );
        assert_eq!(scan.execute("read", &request), Err(Fault::Denied));
        fs::write(dir.join("alpha/cover.rs"), "changed").unwrap();
        assert_eq!(direct.execute("read", &request), Err(Fault::Stale));
    }

    #[test]
    fn paged_hits_and_long_utf8_line_resume_at_exact_bytes() {
        let root = tempfile::tempdir().unwrap();
        let text = format!("{}{}", "x\n".repeat(33), "界".repeat(4000));
        fs::write(root.path().join("file"), &text).unwrap();
        let mut inspector = Inspector::open(root.path(), vec!["file".into()]).unwrap();
        let first = inspector.execute("grep", r#"{"query":"x"}"#).unwrap();
        assert_eq!(first.items.len(), 32);
        let after = first.next.unwrap();
        assert_eq!(
            inspector.execute("grep", &json!({"query":"y","after":after}).to_string()),
            Err(Fault::Denied)
        );
        let last = inspector
            .execute("grep", &json!({"query":"x","after":after}).to_string())
            .unwrap();
        assert_eq!(last.items[0].line, 33);
        assert!(last.complete);
        let page = inspector
            .execute(
                "read",
                &json!({"handle":last.items[0].handle,"line":34,"count":1}).to_string(),
            )
            .unwrap();
        let next = inspector
            .execute("read", &json!({"handle":page.next,"count":1}).to_string())
            .unwrap();
        assert_eq!(page.items[0].end, next.items[0].start);
        assert_eq!(page.text.unwrap() + &next.text.unwrap(), "界".repeat(4000));
    }

    #[test]
    fn continuation_rechecks_the_whole_prefix() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("src");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a"), "x".repeat(32)).unwrap();
        fs::write(dir.join("b"), "x").unwrap();
        let mut inspector = Inspector::open(root.path(), vec!["src".into()]).unwrap();
        let first = inspector.execute("grep", r#"{"query":"x"}"#).unwrap();
        assert_eq!(first.partial, [Partial::PageLimit]);
        fs::write(dir.join("a"), "changed").unwrap();
        assert_eq!(
            inspector.execute("grep", &json!({"query":"x","after":first.next}).to_string()),
            Err(Fault::Stale)
        );
    }
}

#[cfg(all(feature = "guest", target_os = "linux"))]
#[test]
fn direct_and_guest_share_the_line_limit_byte_limit_and_continuation() {
    let dir = tempfile::tempdir().unwrap();
    for text in [
        "sample\n".repeat(65),
        format!("{}\nend\n", "界".repeat(4000)),
    ] {
        fs::write(dir.path().join("sample"), &text).unwrap();
        let mut inspector = Inspector::open(dir.path(), vec!["sample".into()]).unwrap();
        let files = inspector.execute("find", r#"{"glob":"sample"}"#).unwrap();
        let read = |n| json!({"handle":files.items[0].handle,"line":1,"count":n}).to_string();
        assert_eq!(inspector.execute("read", &read(65)), Err(Fault::Denied));
        let direct = inspector.execute("read", &read(64)).unwrap();
        let guest = crate::program::run(
            dir.path(),
            vec!["sample".into()],
            r#"let f=kaji.file("sample").await?; Ok(kaji.read_at(f,1,64).await?)"#,
        )
        .unwrap();
        let page = guest.evidence.last().unwrap();
        assert_eq!(page.text, direct.text);
        assert_eq!(page.items[0].start, direct.items[0].start);
        assert_eq!(page.items[0].end, direct.items[0].end);
        assert!(!page.complete && page.next.is_some());
        let body = direct.text.unwrap();
        assert!(body.len() <= 8192 && body.lines().count() <= 64);
        let tail = inspector
            .execute(
                "read",
                &json!({"handle":direct.next.unwrap(),"count":64}).to_string(),
            )
            .unwrap();
        assert_eq!(body + &tail.text.unwrap(), text);
    }
}
