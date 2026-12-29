use super::{Catalog, QueryProgram, RunFile, ToolSummary, query_receipt};
use crate::program::{Error, Report, revisions};
use std::{
    cell::Cell,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
};

const SOURCE: &str = r#"{ let q = kaji.import_query("docs.lookup").await?; Ok(q) }"#;
const OTHER: &str = r#"{ let q = kaji.import_query("docs.lookup").await?; Ok(q.len() > 0) }"#;
const BINDING: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const QUERY: &str = "needle";

fn program(source: &str) -> QueryProgram {
    QueryProgram::compile(source, "docs.lookup").unwrap()
}

mod discovery {
    use super::*;

    const SEARCH_SOURCE: &str = r#"{ Ok(kaji.tool_search("docs.")) }"#;

    #[test]
    fn private_listing_rejects_ambiguous_shared_and_oversized_input() {
        use crate::program::import::read_listing;
        let f = Fixture::new();
        let file = f.private.join("list.json");
        fs::write(&file, "{}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_listing(&file).is_none());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_listing(&file), Some(serde_json::json!({})));
        std::os::unix::fs::symlink(&file, &f.run).unwrap();
        assert!(read_listing(&f.run).is_none());
        fs::write(&file, r#"{"catalog":"a","catalog":"b"}"#).unwrap();
        assert!(read_listing(&file).is_none());
        fs::write(&file, format!("{{}}{}", " ".repeat(256 * 1024))).unwrap();
        assert!(read_listing(&file).is_none());
        fs::write(&file, "{}").unwrap();
        fs::hard_link(&file, f.private.join("second")).unwrap();
        assert!(read_listing(&file).is_none());
    }

    fn entry(alias: &str) -> ToolSummary {
        ToolSummary {
            alias: alias.to_owned(),
            digest: BINDING.into(),
            input: Some("term".into()),
            output: None,
        }
    }

    fn catalog(tools: Vec<ToolSummary>) -> Option<Catalog> {
        Catalog::new(BINDING, "docs", &serde_json::json!({}), tools)
    }

    fn pair() -> Vec<ToolSummary> {
        vec![entry("docs.a"), entry("docs.z")]
    }

    #[test]
    fn session_catalog_keeps_local_programs_and_cannot_invoke_imports() {
        use crate::guest::{validate, validate_for};
        let catalog = catalog(pair()).unwrap();
        let ordinary = r#"{ Ok(kaji.grep(kaji.payload("q")).await?) }"#;
        let raw = serde_json::json!({"source":ordinary, "payloads":{"q":"needle"}}).to_string();
        let local = validate(&raw).unwrap();
        let grants = crate::inspector::Grants {
            inspector: None,
            catalog: Some(catalog),
        };
        let compile = |wire: &str| validate_for(wire, &grants);
        assert_eq!(compile(&raw).unwrap().id(), local.id());
        let raw = |source| serde_json::json!({"source":source}).to_string();
        assert!(validate(&raw(SEARCH_SOURCE)).is_err());
        assert!(compile(&raw(SEARCH_SOURCE)).is_ok());
        for source in [
            r#"{ Ok(kaji.import_query("docs.a").await?) }"#,
            r#"{ Ok(kaji.import_list("docs.a", "checks").await?) }"#,
            r#"{ Ok(kaji.tool_digest("docs.not_approved")) }"#,
        ] {
            assert!(compile(&raw(source)).is_err());
        }
    }

    #[test]
    fn catalog_digest_and_search_are_independent_of_page_order() {
        let a = catalog(vec![entry("docs.z"), entry("docs.a")]).unwrap();
        let b = catalog(pair()).unwrap();
        assert_eq!(a.digest(), b.digest());

        let fixture = Fixture::new();
        let report = a
            .compile(SEARCH_SOURCE, b.digest())
            .unwrap()
            .run_pinned(&fixture.root, &fixture.revisions)
            .unwrap();
        assert_eq!(report.calls, 0);
        assert_eq!(
            report.result.unwrap(),
            serde_json::json!(["docs.a", "docs.z"])
        );
    }

    #[test]
    fn catalog_rejects_duplicate_aliases() {
        assert!(catalog(vec![entry("docs.z"), entry("docs.z")]).is_none());
    }

    #[test]
    fn catalog_rejects_aliases_outside_the_server_scope() {
        assert!(catalog(vec![entry("other.z")]).is_none());
    }

    #[test]
    fn catalog_rejects_more_than_sixteen_tools() {
        assert!(catalog((0..17).map(|i| entry(&format!("docs.t{i}"))).collect()).is_none());
    }

    #[test]
    fn compilation_rejects_stale_catalog_identity() {
        let approved = catalog(pair()).unwrap();
        let mut changed = pair();
        changed[1].digest = "b".repeat(64);
        let mut input = pair();
        input[0].input = None;
        let mut output = pair();
        output[0].output = Some("answer".into());
        for stale in [
            catalog(changed),
            catalog(input),
            catalog(output),
            catalog(vec![entry("docs.z")]),
            Catalog::new(&"b".repeat(64), "docs", &serde_json::json!({}), pair()),
            Catalog::new(BINDING, "docs", &serde_json::json!({"version":"2"}), pair()),
        ] {
            let stale = stale.unwrap();
            assert!(matches!(
                stale.compile(SEARCH_SOURCE, approved.digest()),
                Err(Error::Runtime("stale_catalog"))
            ));
            assert!(matches!(
                approved.compile(SEARCH_SOURCE, stale.digest()),
                Err(Error::Runtime("stale_catalog"))
            ));
        }
    }

    #[test]
    fn search_returns_null_when_no_alias_matches() {
        let catalog = catalog(pair()).unwrap();
        let fixture = Fixture::new();
        let report = catalog
            .compile(r#"{ Ok(kaji.tool_search("absent")) }"#, catalog.digest())
            .unwrap()
            .run_pinned(&fixture.root, &fixture.revisions)
            .unwrap();
        assert_eq!(report.calls, 0);
        assert_eq!(report.result.unwrap(), serde_json::Value::Null);
    }

    #[test]
    fn discovery_requires_catalog_aware_compilation() {
        assert!(crate::guest::check::compile(SEARCH_SOURCE).is_err());
        assert!(QueryProgram::compile_lookup(SEARCH_SOURCE, "docs.a").is_err());
    }

    #[test]
    fn discovery_in_a_helper_must_be_reachable() {
        let catalog = catalog(pair()).unwrap();
        let fixture = Fixture::new();
        let helper = r#"{ fn field() -> String { kaji.tool_input("docs.a") } Ok(field()) }"#;
        let report = catalog
            .compile(helper, catalog.digest())
            .unwrap()
            .run_pinned(&fixture.root, &fixture.revisions)
            .unwrap();
        assert_eq!(report.calls, 0);
        assert_eq!(report.result.unwrap(), "term");
        assert!(
            catalog
                .compile(&helper.replace("Ok(field())", "Ok(true)"), catalog.digest())
                .is_err()
        );
    }

    #[test]
    fn search_enforces_the_fragment_length_limit() {
        let catalog = catalog(pair()).unwrap();
        let fixture = Fixture::new();
        let fragment = |len| format!(r#"{{ Ok(kaji.tool_search("{}")) }}"#, "x".repeat(len));
        let report = catalog
            .compile(&fragment(129), catalog.digest())
            .unwrap()
            .run_pinned(&fixture.root, &fixture.revisions)
            .unwrap();
        assert_eq!(report.calls, 0);
        assert_eq!(report.result.unwrap(), serde_json::Value::Null);
        assert!(catalog.compile(&fragment(130), catalog.digest()).is_err());
    }

    #[test]
    fn compilation_rejects_invalid_discovery_programs() {
        let catalog = catalog(pair()).unwrap();
        for bad in [
            SOURCE,
            r#"{ Ok(true) }"#,
            r#"{ Ok(kaji.tool_input("docs.other")) }"#,
            r#"{ Ok(kaji.tool_search("bad name")) }"#,
            r#"{ let x = "docs.z"; Ok(kaji.tool_digest(x)) }"#,
        ] {
            assert!(catalog.compile(bad, catalog.digest()).is_err(), "{bad}");
        }
    }
}

#[test]
fn field_imports_require_one_bound_literal_and_a_field_aware_host() {
    let source = r#"{ Ok(kaji.import_field("docs.lookup", "answer").await?) }"#;
    let alias = "docs.lookup";
    let (projected, field) = QueryProgram::compile_lookup(source, alias).unwrap();
    assert_eq!(field.as_deref(), Some("answer"));
    assert!(QueryProgram::compile(source, alias).is_err());
    assert!(crate::guest::check::compile(source).is_err());
    assert!(QueryProgram::compile_lookup(source, "docs.other").is_err());
    let (plain, field) = QueryProgram::compile_lookup(SOURCE, alias).unwrap();
    assert!(field.is_none());
    assert_eq!(
        plain.requirements().image,
        program(SOURCE).requirements().image
    );
    let (renamed, _) =
        QueryProgram::compile_lookup(&source.replace("answer", "value"), alias).unwrap();
    assert_ne!(projected.requirements().image, renamed.requirements().image);
    for invalid in [
        source.replace("answer", "bad key"),
        source.replace("answer", &"a".repeat(65)),
        source.replace("\"answer\"", "kaji.payload(\"field\")"),
        source.replace("import_field", "import_query"),
        source.replace(
            "Ok(",
            "let _x = kaji.import_query(\"docs.lookup\").await?; Ok(",
        ),
    ] {
        assert!(QueryProgram::compile_lookup(&invalid, alias).is_err());
    }
}

fn unexpected_lookup() -> Result<String, &'static str> {
    panic!("must not call lookup")
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    private: PathBuf,
    run: PathBuf,
    revisions: Vec<(String, String)>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let private = dir.path().join("private");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&private).unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(root.join("a"), "needle\n").unwrap();
        fs::write(root.join("b"), "other\n").unwrap();
        let revisions = revisions(&root, vec!["a".into(), "b".into()]).unwrap();
        let run = private.join("run");
        Self {
            _dir: dir,
            root,
            private,
            run,
            revisions,
        }
    }

    fn call(
        &self,
        source: &str,
        binding: &str,
        run: RunFile<'_>,
        lookup: impl FnOnce() -> Result<String, &'static str>,
    ) -> Result<(Report, Option<String>), Error> {
        program(source).run_saved(&self.root, &self.revisions, binding, run, lookup)
    }

    fn record(&self) -> (Report, Option<String>) {
        self.call(SOURCE, BINDING, RunFile::Record(&self.run), || {
            Ok(QUERY.into())
        })
        .unwrap()
    }

    fn replay(&self, run: RunFile<'_>) -> Result<(Report, Option<String>), Error> {
        self.call(SOURCE, BINDING, run, unexpected_lookup)
    }
}

#[test]
fn list_imports_validate_every_item_before_local_search_or_replay() {
    let source = r#"{
        let checks = kaji.import_list("docs.lookup", "checks").await?;
        let mut counts = kaji.collector(8)?;
        for check in checks {
            let hits = kaji.grep_all(check).await?;
            counts.push(hits.len())?;
        }
        Ok(counts)
    }"#;
    let alias = "docs.lookup";
    assert!(QueryProgram::compile_lookup(source, alias).is_err());
    let compile = || {
        let (program, projection) = QueryProgram::compile_projection(source, alias).unwrap();
        assert_eq!(projection, super::Projection::List("checks".into()));
        assert_eq!(
            program.requirements().operations,
            ["grep_all", "import_list"]
        );
        program
    };
    let f = Fixture::new();
    let report = compile()
        .run_pinned(&f.root, &f.revisions, || {
            Ok(r#"["needle","missing","other"]"#.into())
        })
        .unwrap();
    assert_eq!(report.result.unwrap(), serde_json::json!([1, 0, 1]));
    assert_eq!(report.calls, 3);
    for invalid in [
        r#"["needle",""]"#.to_owned(),
        r#"["x",1]"#.into(),
        serde_json::json!(vec!["x"; 9]).to_string(),
        serde_json::json!(["x".repeat(129)]).to_string(),
    ] {
        let f = Fixture::new();
        let run = |mode, callback: fn() -> Result<String, &'static str>| {
            compile().run_saved(&f.root, &f.revisions, BINDING, mode, callback)
        };
        assert!(
            compile()
                .run_saved(
                    &f.root,
                    &f.revisions,
                    BINDING,
                    RunFile::Record(&f.run),
                    || Ok(invalid)
                )
                .is_err()
        );
        assert!(run(RunFile::Record(&f.run), unexpected_lookup).is_err());
        assert!(matches!(
            run(RunFile::Resume(&f.run), unexpected_lookup),
            Err(Error::Runtime("import_uncertain"))
        ));
    }

    compile()
        .run_saved(
            &f.root,
            &f.revisions,
            BINDING,
            RunFile::Record(&f.run),
            || Ok(r#"["needle"]"#.into()),
        )
        .unwrap();
    let (replayed, _) = compile()
        .run_saved(
            &f.root,
            &f.revisions,
            BINDING,
            RunFile::Resume(&f.run),
            unexpected_lookup,
        )
        .unwrap();
    assert_eq!(replayed.result.unwrap(), serde_json::json!([1]));
    let saved = fs::read_to_string(&f.run).unwrap();
    let (id, _) = saved.split_once('\n').unwrap();
    // Keep the same record identity and recompute its receipt for each payload.
    for (invalid, reason) in [
        (r#"["needle",1]"#, "invalid_import_list"),
        (r#"["needle",""]"#, "invalid_import_query"),
        (r#"["needle", "other"]"#, "invalid_import_list"),
    ] {
        fs::write(
            &f.run,
            format!("{id}\n{}\n{invalid}", query_receipt(id, invalid)),
        )
        .unwrap();
        assert!(matches!(
            compile().run_saved(
                &f.root,
                &f.revisions,
                BINDING,
                RunFile::Resume(&f.run),
                unexpected_lookup,
            ),
            Err(Error::Runtime(code)) if code == reason
        ));
    }
}

#[test]
fn pending_is_written_before_lookup_and_excludes_competing_runs() {
    let f = Fixture::new();
    let calls = Cell::new(0);
    let (report, receipt) = f
        .call(SOURCE, BINDING, RunFile::Record(&f.run), || {
            calls.set(calls.get() + 1);
            assert!(fs::metadata(&f.run).unwrap().len() > 0);
            for attempt in [RunFile::Record(&f.run), RunFile::Resume(&f.run)] {
                assert!(f.replay(attempt).is_err());
            }
            Ok(QUERY.into())
        })
        .unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(report.result.unwrap(), serde_json::json!(QUERY));
    assert_eq!(receipt, Some(query_receipt(BINDING, QUERY)));
    let (replayed, replayed_receipt) = f.replay(RunFile::Resume(&f.run)).unwrap();
    assert_eq!(replayed.result.unwrap(), serde_json::json!(QUERY));
    assert_eq!(replayed_receipt, receipt);
}

#[test]
fn completed_report_replay_checks_private_data_bounds_and_grants() {
    let mut f = Fixture::new();
    fs::write(f.root.join("a"), "needle PRIVATE_LOCAL\n").unwrap();
    f.revisions = revisions(&f.root, vec!["a".into(), "b".into()]).unwrap();
    let source = r#"{
        let q = kaji.import_query("docs.lookup").await?;
        let hit = kaji.grep(q).await?;
        Ok(kaji.read(hit, 1).await?)
    }"#;
    let legacy = f.private.join("decision");
    f.call(source, BINDING, RunFile::Record(&legacy), || {
        Ok(QUERY.into())
    })
    .unwrap();
    let decision = fs::read_to_string(&legacy).unwrap();
    assert!(decision.ends_with(&format!("\n{QUERY}")));
    assert!(!decision.contains("PRIVATE_LOCAL") && !decision.contains("report-v1"));

    let (report, receipt) = program(source)
        .record_report(&f.root, &f.revisions, BINDING, &f.run, || Ok(QUERY.into()))
        .unwrap();
    assert_eq!(report.calls, 2);
    assert_eq!(report.evidence.len(), 2);
    let expected = serde_json::to_value(&report).unwrap();
    let saved = fs::read_to_string(&f.run).unwrap();
    assert!(saved.contains("PRIVATE_LOCAL"));
    let resume = || f.call(source, BINDING, RunFile::Resume(&f.run), unexpected_lookup);
    let (replayed, replayed_receipt) = resume().unwrap();
    assert_eq!(serde_json::to_value(&replayed).unwrap(), expected);
    assert_eq!(replayed_receipt, receipt);
    let mut fresh = crate::actions::Inspector::open(&f.root, vec!["a".into(), "b".into()]).unwrap();
    let read = serde_json::json!({
        "handle": replayed.evidence[0].items[0].handle, "count": 1
    });
    assert_eq!(
        fresh.execute("read", &read.to_string()),
        Err(crate::actions::Fault::Denied)
    );

    let mut corrupt = saved.as_bytes().to_vec();
    corrupt.push(b'!');
    for bytes in [
        saved.as_bytes()[..saved.len() / 2].to_vec(),
        corrupt,
        vec![0; 2 * 1024 * 1024 + 1],
    ] {
        fs::write(&f.run, bytes).unwrap();
        assert!(resume().is_err());
    }

    let (id, tail) = saved.split_once('\n').unwrap();
    let (_, payload) = tail.split_once('\n').unwrap();
    let original: serde_json::Value =
        serde_json::from_str(payload.strip_prefix("report-v1\n").unwrap()).unwrap();
    for kind in ["few-calls", "many-calls", "bytes", "revision"] {
        let mut data = original.clone();
        match kind {
            "few-calls" => data[1]["calls"] = serde_json::json!(0),
            "many-calls" => data[1]["calls"] = serde_json::json!(1_000_000),
            "bytes" => data[1]["bytes_read"] = serde_json::json!(usize::MAX),
            _ => data[1]["evidence"][0]["items"][0]["revision"] = serde_json::json!("forged"),
        }
        let payload = format!("report-v1\n{data}");
        fs::write(
            &f.run,
            format!("{id}\n{}\n{payload}", query_receipt(id, &payload)),
        )
        .unwrap();
        let result = resume();
        if kind == "revision" {
            assert!(matches!(
                result,
                Err(Error::Workspace(crate::actions::Fault::Stale))
            ));
        } else {
            assert!(
                matches!(result, Err(Error::Runtime("invalid_import_run"))),
                "{kind}"
            );
        }
    }
    fs::write(&f.run, &saved).unwrap();
    assert!(resume().is_ok());

    let interrupted = f.private.join("interrupted-report");
    let calls = Cell::new(0);
    assert!(
        program(source)
            .record_report(&f.root, &f.revisions, BINDING, &interrupted, || {
                calls.set(calls.get() + 1);
                Err("synthetic_interruption")
            })
            .is_err()
    );
    assert_eq!(calls.get(), 1);
    assert!(matches!(
        f.call(
            source,
            BINDING,
            RunFile::Resume(&interrupted),
            unexpected_lookup
        ),
        Err(Error::Runtime("import_uncertain"))
    ));
    fs::write(f.root.join("b"), "changed\n").unwrap();
    assert!(matches!(
        resume(),
        Err(Error::Workspace(crate::actions::Fault::Stale))
    ));
}

#[test]
fn interrupted_lookup_cannot_be_retried_or_resumed() {
    let f = Fixture::new();
    let calls = Cell::new(0);
    assert!(
        f.call(SOURCE, BINDING, RunFile::Record(&f.run), || {
            calls.set(calls.get() + 1);
            Err("synthetic_interruption")
        })
        .is_err()
    );
    assert_eq!(calls.get(), 1);
    assert!(fs::metadata(&f.run).unwrap().len() > 0);
    assert!(f.replay(RunFile::Record(&f.run)).is_err());
    assert!(f.replay(RunFile::Resume(&f.run)).is_err());
}

#[test]
fn sharing_the_run_during_lookup_withholds_the_answer() {
    let f = Fixture::new();
    let alias = f.private.join("alias");
    let result = f.call(SOURCE, BINDING, RunFile::Record(&f.run), || {
        fs::hard_link(&f.run, &alias).unwrap();
        Ok(QUERY.into())
    });
    assert!(matches!(result, Err(Error::Runtime("import_uncertain"))));
    assert!(!fs::read_to_string(&alias).unwrap().contains(QUERY));
    fs::remove_file(alias).unwrap();
    assert!(matches!(
        f.replay(RunFile::Resume(&f.run)),
        Err(Error::Runtime("import_uncertain"))
    ));
}

#[test]
fn replay_is_scoped_to_binding_image_root_and_all_revisions() {
    let mut f = Fixture::new();
    f.record();
    for (source, binding) in [(SOURCE, "b".repeat(64)), (OTHER, BINDING.into())] {
        assert!(
            f.call(source, &binding, RunFile::Resume(&f.run), unexpected_lookup)
                .is_err()
        );
    }
    assert!(f.replay(RunFile::Resume(&f.run)).is_ok());
    let moved = f.root.with_file_name("moved");
    fs::rename(&f.root, &moved).unwrap();
    let original = std::mem::replace(&mut f.root, moved);
    assert_eq!(
        revisions(&f.root, vec!["a".into(), "b".into()]).unwrap(),
        f.revisions
    );
    assert!(f.replay(RunFile::Resume(&f.run)).is_err());
    fs::rename(&f.root, &original).unwrap();
    f.root = original;
    fs::write(f.root.join("b"), "changed\n").unwrap();
    let changed = revisions(&f.root, vec!["a".into(), "b".into()]).unwrap();
    assert_ne!(changed, f.revisions);
    f.revisions = changed;
    assert!(f.replay(RunFile::Resume(&f.run)).is_err());
}

#[test]
fn replay_rejects_copied_torn_and_tampered_records() {
    for damage in ["copy", "torn", "tampered"] {
        let f = Fixture::new();
        f.record();
        let path = if damage == "copy" {
            let copy = f.private.join("copy");
            fs::copy(&f.run, &copy).unwrap();
            copy
        } else {
            let mut file = OpenOptions::new().append(true).open(&f.run).unwrap();
            if damage == "torn" {
                let len = file.metadata().unwrap().len();
                assert!(len > 1);
                file.set_len(len / 2).unwrap();
            } else {
                file.write_all(b"!").unwrap();
            }
            f.run.clone()
        };
        assert!(f.replay(RunFile::Resume(&path)).is_err(), "{damage}");
        if damage == "copy" {
            assert!(f.replay(RunFile::Resume(&f.run)).is_ok());
        }
    }
}

#[test]
fn unsafe_paths_and_permissions_prevent_lookup_and_replay() {
    let f = Fixture::new();
    f.record();
    fs::set_permissions(&f.private, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(f.replay(RunFile::Resume(&f.run)).is_err());
    let new_run = f.private.join("new");
    assert!(f.replay(RunFile::Record(&new_run)).is_err());
    assert!(!new_run.exists());
    fs::set_permissions(&f.private, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&f.run, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(f.replay(RunFile::Resume(&f.run)).is_err());
    let inside = f.root.join("run");
    assert!(f.replay(RunFile::Record(&inside)).is_err());
    assert!(!inside.exists());
}

#[test]
fn invalid_bindings_are_rejected_before_lookup() {
    let f = Fixture::new();
    for (index, binding) in ["".into(), "a".repeat(63), "A".repeat(64), "g".repeat(64)]
        .iter()
        .enumerate()
    {
        let path = f.private.join(format!("invalid-{index}"));
        assert!(
            f.call(SOURCE, binding, RunFile::Record(&path), unexpected_lookup)
                .is_err()
        );
        assert!(!path.exists());
    }
}
