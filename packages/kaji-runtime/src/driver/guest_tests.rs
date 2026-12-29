//! SQLite cuts in a real owner, including both possible first join receipts.
use super::*;
use crate::{
    actions::{Fault, Ledger, Page},
    session::{Change, ModelProfile, OpenOptions, Response, Revision, Status, Target},
};
use serde_json::json;
use std::{
    env, fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

const DEPENDENT: &str = r#"{
    let line = kaji.grep("fn rejects_extra_arguments").await?;
    let page = kaji.read(line, 3).await?;
    Ok(page)
}"#;
const MIXED: &str = r#"{
    let branch = kaji.grep("fn replay(").await?;
    let test = kaji.grep("fn runs_example(").await?;
    let mut pages = kaji.collector(2)?;
    for lane in kaji.join2(kaji.read(branch, 3), kaji.read(test, 3)).await? {
        match lane {
            Ok(page) => pages.push(page)?,
            Err(error) => return Err(error),
        }
    }
    Ok(pages)
}"#;

const COLLECTIONS: &str = r#"{
    let mut pages = kaji.collector(2)?;
    for file in kaji.find("**/*.rs").await?.into_iter().rev().take(2) {
        let Some(hit) = kaji.lookup_in(file, "fn replay(").await? else { continue; };
        pages.push(kaji.read(hit, 3).await?)?;
    }
    Ok(pages)
}"#;

const NAMED: &str = r#"{
    struct Settings { lines: u64 }
    enum Decision { Read(Hit), Skip }
    fn choose(hit: Option<Hit>) -> Decision {
        match hit {
            Some(h) => Decision::Read(h),
            None => Decision::Skip,
        }
    }
    let mut pages = kaji.collector(2)?;
    for file in kaji.find("**/*.rs").await?.into_iter().rev().take(2) {
        let settings = Settings { lines: 3 };
        let decision = choose(kaji.lookup_in(file, "fn replay(").await?);
        let count = settings.lines;
        match decision {
            Decision::Read(hit) => pages.push(kaji.read(hit, count).await?)?,
            Decision::Skip => continue,
        }
    }
    Ok(pages)
}"#;

type Lane = (usize, Result<Page, Fault>, usize, Ledger);

// Only the isolated crash child forces settlement order. Both workers still
// use the production dispatcher, and each checkpoint is built after ordering.
pub(crate) fn order(mut lanes: Vec<Lane>) -> Vec<Lane> {
    if let Ok(first) = env::var("KAJI_GUEST_FIRST") {
        let first: usize = first.parse().unwrap();
        lanes.sort_by_key(|lane| lane.0 != first);
    }
    lanes
}

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (file, contents) in [
        (
            "src/main.rs",
            include_str!("../../../../tests/fixtures/inspect/repo/src/main.rs"),
        ),
        (
            "tests/cli.rs",
            include_str!("../../../../apps/cli/tests/cli.rs"),
        ),
    ] {
        let path = root.path().join("repo").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    root
}

fn ask(mixed: bool) -> Command {
    Command::Ask {
        text: if mixed {
            "Show the first three lines of replay and runs_example."
        } else {
            "Does rejects_extra_arguments check stderr or only the exit code?"
        }
        .into(),
    }
}

fn batch(calls: Vec<(String, String, String)>) -> Response {
    Response {
        text: String::new(),
        calls,
        usage: Some((80, 12)),
        interrupted: false,
    }
}

async fn open(root: &Path, mixed: bool, guest: Option<&str>) -> Session {
    try_open(root, mixed, guest).await.unwrap()
}

fn recorded_turn(mixed: bool, guest: Option<&str>) -> Vec<Response> {
    let mut script = if let Some(source) = guest {
        vec![batch(vec![(
            "block".into(),
            "fabric_exec".into(),
            json!({"source":source}).to_string(),
        )])]
    } else {
        let queries = if mixed {
            vec!["fn replay(", "fn runs_example("]
        } else {
            vec!["fn rejects_extra_arguments"]
        };
        let mut grep = vec![];
        let mut read = vec![];
        for (index, query) in queries.iter().enumerate() {
            grep.push((
                format!("grep-{index}"),
                "grep".into(),
                json!({"query":query}).to_string(),
            ));
            read.push((
                format!("read-{index}"),
                "read".into(),
                json!({"handle":format!("$hit:{index}"),"count":3}).to_string(),
            ));
        }
        vec![batch(grep), batch(read)]
    };
    script.push(Response {
        text: if mixed {
            "Here are the two requested excerpts."
        } else {
            "Only exit code 2 is asserted."
        }
        .into(),
        ..batch(vec![])
    });
    script
}

async fn try_open(root: &Path, mixed: bool, guest: Option<&str>) -> Result<Session, Error> {
    let script = recorded_turn(mixed, guest);
    let mut paths = vec!["tests/cli.rs".to_owned()];
    if mixed {
        paths.push("src/main.rs".to_owned());
    }
    let state = root.join(if guest.is_some() { "guest" } else { "direct" });
    Session::recorded(root.join("repo"), paths, script, Some(state)).await
}

async fn terminal(client: &Client) -> Change {
    terminal_after(client, None).await
}

async fn terminal_after(client: &Client, after: Option<Cursor>) -> Change {
    let include_stopped = after.is_some();
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut feed = client.subscribe(after);
        loop {
            let event = feed.next().await.unwrap().unwrap();
            if matches!(
                event.change,
                Change::Failed { .. } | Change::Answer { .. } | Change::ReconciliationRequired
            ) || (include_stopped && matches!(event.change, Change::Stopped))
            {
                return event.change;
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        let snapshot = client.view.borrow().snapshot();
        panic!(
            "guest turn remained in flight: status={:?} revision={:?}",
            snapshot.status, snapshot.revision
        )
    })
}

fn operations(client: &Client) -> usize {
    serde_json::to_value(&client.view.borrow().turn.ledger).unwrap()["calls"]
        .as_u64()
        .unwrap() as usize
}

fn evidence(client: &Client) -> Vec<Page> {
    client
        .view
        .borrow()
        .turn
        .pages()
        .cloned()
        .map(|mut page| {
            // Opaque handles are issued separately by each inspector. Compare
            // all source identities, offsets, line numbers, coverage and bytes.
            for span in &mut page.items {
                span.handle.clear()
            }
            page.next = page.next.map(|_| String::new());
            page
        })
        .collect()
}

async fn compare(root: &Path, mixed: bool) {
    let children = if mixed { 4 } else { 2 };
    let guest = open(root, mixed, Some(if mixed { MIXED } else { DEPENDENT })).await;
    let direct = open(root, mixed, None).await;
    direct
        .client
        .submit(CommandId(1), ask(mixed))
        .await
        .unwrap();
    for (session, sends) in [(&guest, 2), (&direct, 3)] {
        let change = terminal(&session.client).await;
        assert!(
            matches!(&change,Change::Answer{cites,..} if cites.len()==children/2),
            "{change:?}"
        );
        let Change::Answer { cites, .. } = change else {
            unreachable!()
        };
        let snapshot = session.client.snapshot().await.unwrap();
        let mut sources: Vec<_> = snapshot
            .recent
            .iter()
            .filter_map(|event| match &event.change {
                Change::Source {
                    evidence,
                    path,
                    first,
                    last,
                    start,
                    end,
                    revision,
                } => Some((*evidence, path, *first, *last, *start, *end, revision)),
                _ => None,
            })
            .collect();
        assert_eq!(sources.len(), cites.len());
        for (expected, page) in cites
            .into_iter()
            .zip(evidence(&session.client).into_iter().skip(children / 2))
        {
            let index = sources
                .iter()
                .position(|source| source.0 == expected)
                .unwrap();
            let (_, path, first, last, start, end, revision) = sources.swap_remove(index);
            let span = &page.items[0];
            assert_eq!((path, revision), (&span.path, &span.revision));
            assert_eq!((first, last), (span.line, span.line + 2));
            assert_eq!((start, end), (span.start, span.end));
            let file = fs::read_to_string(root.join("repo").join(path)).unwrap();
            assert_eq!(&file[start..end], page.text.as_deref().unwrap());
        }
        assert_eq!(operations(&session.client), children);
        assert_eq!(session.client.view.borrow().turn.attempts, sends);
    }
    let pages = evidence(&guest.client);
    assert_eq!(pages.len(), children);
    assert_eq!(pages, evidence(&direct.client));
    let exchanges = guest.client.view.borrow().turn.exchanges().unwrap();
    let [(wire, raw)] = exchanges[0].results.as_slice() else {
        panic!("expected one outer result")
    };
    assert_eq!(wire, "block");
    let output = serde_json::from_str::<serde_json::Value>(raw).unwrap();
    for (i, page) in pages[children / 2..].iter().enumerate() {
        let body = if mixed {
            &output["Ok"][i]
        } else {
            &output["Ok"]
        };
        assert_eq!(body["text"], page.text.as_ref().unwrap().as_str());
    }
    guest.shutdown().await.unwrap();
    direct.shutdown().await.unwrap();
}

#[tokio::test]
async fn uninterrupted_guest_matches_direct_pages() {
    for mixed in [false, true] {
        let dir = fixture();
        let root = dir.path();
        let session = open(root, mixed, Some(if mixed { MIXED } else { DEPENDENT })).await;
        session
            .client
            .submit(CommandId(1), ask(mixed))
            .await
            .unwrap();
        let change = terminal(&session.client).await;
        assert!(matches!(change, Change::Answer { .. }), "{change:?}");
        assert_eq!(
            session.client.snapshot().await.unwrap().revision,
            Revision(if mixed { 13 } else { 10 })
        );
        session.shutdown().await.unwrap();
        compare(root, mixed).await;
    }
}

#[tokio::test]
async fn sdk_discovery_does_not_charge_or_cite_before_a_guest_read() {
    let dir = fixture();
    let mut script = recorded_turn(false, Some(DEPENDENT));
    script.insert(
        0,
        batch(vec![(
            "discovery".into(),
            "fabric_exec".into(),
            json!({"source":r#"{ Ok(kaji.sdk_search("read")) }"#}).to_string(),
        )]),
    );
    let session = Session::recorded(
        dir.path().join("repo"),
        vec!["tests/cli.rs".into()],
        script,
        Some(dir.path().join("discovery")),
    )
    .await
    .unwrap();
    let client = &session.client;
    client.submit(CommandId(1), ask(false)).await.unwrap();
    let Change::Answer { cites, .. } = terminal(client).await else {
        panic!("expected answer")
    };
    let snapshot = client.snapshot().await.unwrap();
    let first = snapshot
        .recent
        .iter()
        .position(|event| matches!(event.change, Change::GuestComplete))
        .unwrap();
    assert!(!snapshot.recent[..first].iter().any(|event| matches!(
        event.change,
        Change::GuestWaiting { .. }
            | Change::GuestSettled { .. }
            | Change::ToolSettled { .. }
            | Change::Source { .. }
    )));
    assert_eq!(history(&snapshot), (vec![1, 2], vec![0, 1]));
    let sources: Vec<_> = snapshot
        .recent
        .iter()
        .filter_map(|event| match &event.change {
            Change::Source { evidence, path, .. } => Some((*evidence, path.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(cites.len(), 1);
    assert_eq!(sources, [(cites[0], "tests/cli.rs")]);

    let exchanges = client.view.borrow().turn.exchanges().unwrap();
    assert_eq!(exchanges.len(), 2);
    let raw = &exchanges[0].results[0].1;
    let output: serde_json::Value = serde_json::from_str(raw).unwrap();
    let entries = output["Ok"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    for (entry, prefix) in entries
        .iter()
        .zip(["kaji.read(", "kaji.read_at(", "kaji.read_next("])
    {
        assert!(entry.as_str().unwrap().starts_with(prefix));
    }
    let costs = client.view.borrow().turn.ledger.costs();
    let pages = evidence(client);
    assert_eq!(costs.0, 2);
    session.shutdown().await.unwrap();
    let control = open(dir.path(), false, Some(DEPENDENT)).await;
    control
        .client
        .submit(CommandId(1), ask(false))
        .await
        .unwrap();
    assert!(matches!(
        terminal(&control.client).await,
        Change::Answer { .. }
    ));
    assert_eq!(control.client.view.borrow().turn.ledger.costs(), costs);
    assert_eq!(evidence(&control.client), pages);
    control.shutdown().await.unwrap();
}

#[cfg(feature = "deepseek")]
#[tokio::test]
async fn catalog_discovery_is_visible_without_reads_and_pinned_on_reopen() {
    use crate::program::import::{Catalog, ToolSummary};
    use serde_json::Value;

    const HANDSHAKE: &str = "PRIVATE_HANDSHAKE_PROSE";
    let catalog = |digest: &str| {
        Catalog::new(
            &"a".repeat(64),
            "docs",
            &json!({"instructions": HANDSHAKE}),
            vec![
                ToolSummary {
                    alias: "docs.view_z".into(),
                    digest: "c".repeat(64),
                    input: None,
                    output: None,
                },
                ToolSummary {
                    alias: "docs.view_a".into(),
                    digest: "b".repeat(64),
                    input: Some("query".into()),
                    output: None,
                },
                ToolSummary {
                    alias: "docs.hidden".into(),
                    digest: digest.repeat(64),
                    input: None,
                    output: None,
                },
            ],
        )
        .unwrap()
    };
    let approved = catalog("b");
    let changed = catalog("d");
    let script = vec![
        batch(vec![(
            "search".into(),
            "fabric_exec".into(),
            json!({"source":r#"{ Ok(kaji.tool_search("view")) }"#}).to_string(),
        )]),
        batch(vec![(
            "input".into(),
            "fabric_exec".into(),
            json!({"source":r#"{ Ok(kaji.tool_input("docs.view_a")) }"#}).to_string(),
        )]),
        Response {
            text: "Catalog inspected.".into(),
            ..batch(vec![])
        },
    ];
    let dir = fixture();
    let options = |target| OpenOptions {
        root: dir.path().join("repo"),
        allowed: vec!["tests/cli.rs".into()],
        allow_directories: false,
        state_dir: dir.path().join("catalog"),
        target,
        profile: ModelProfile::Recorded(script.clone()),
        pause_after_tool: false,
    };
    assert!(
        options(Target::New)
            .with_catalog(&approved, changed.digest())
            .is_err()
    );
    let mut direct = options(Target::New);
    direct.profile = ModelProfile::Recorded(vec![Response {
        text: "direct".into(),
        ..batch(vec![])
    }]);
    assert!(
        Session::open(direct.with_catalog(&approved, approved.digest()).unwrap())
            .await
            .is_err()
    );
    assert!(!dir.path().join("catalog").exists());

    let session = Session::open(
        options(Target::New)
            .with_catalog(&approved, approved.digest())
            .unwrap(),
    )
    .await
    .unwrap();
    let id = session.id();
    let client = &session.client;
    streaming_tests::SENT.set(Some(vec![]));
    client.submit(CommandId(1), ask(false)).await.unwrap();
    let Change::Answer { cites, .. } = terminal(client).await else {
        panic!("expected answer")
    };
    assert!(cites.is_empty());
    assert_eq!(client.view.borrow().turn.ledger.costs(), (0, 0));
    assert!(evidence(client).is_empty());
    let snapshot = client.snapshot().await.unwrap();
    assert_eq!(history(&snapshot), (vec![], vec![]));
    assert!(!snapshot.recent.iter().any(|event| matches!(
        event.change,
        Change::ToolSettled { .. } | Change::Source { .. }
    )));

    let sent = streaming_tests::SENT.take().unwrap();
    assert_eq!(sent.len(), 3);
    for input in &sent {
        assert!(!String::from_utf8_lossy(input).contains(HANDSHAKE));
        let request: Value = serde_json::from_slice(input).unwrap();
        let tools = request["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["function"]["name"], "fabric_exec");
        let system = request["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("tool_search") && system.contains(approved.digest()));
    }
    let result = |index: usize, id: &str| {
        let request: Value = serde_json::from_slice(&sent[index]).unwrap();
        let message = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "tool" && message["tool_call_id"] == id)
            .unwrap();
        serde_json::from_str::<Value>(message["content"].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        result(1, "search"),
        json!({"Ok":["docs.view_a", "docs.view_z"]})
    );
    assert_eq!(result(2, "input"), json!({"Ok":"query"}));
    session.shutdown().await.unwrap();

    let preview = |catalog: &Catalog| {
        let options = options(Target::Existing(id))
            .with_catalog(catalog, catalog.digest())
            .unwrap();
        Session::preview_request(
            options,
            Some(snapshot.cursor.clone()),
            crate::session::RequestFormat::Messages,
            32768,
        )
    };
    let request = String::from_utf8(preview(&approved).await.unwrap()).unwrap();
    assert!(request.contains(approved.digest()) && request.contains("docs.view_z"));
    assert!(!request.contains(HANDSHAKE) && !request.contains("docs.hidden"));
    assert!(preview(&changed).await.is_err());

    let reopened = Session::open(
        options(Target::Existing(id))
            .with_catalog(&approved, approved.digest())
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(reopened.client.snapshot().await.unwrap(), snapshot);
    reopened.shutdown().await.unwrap();
    assert!(
        Session::open(
            options(Target::Existing(id))
                .with_catalog(&changed, changed.digest())
                .unwrap()
        )
        .await
        .is_err()
    );
    assert!(Session::open(options(Target::Existing(id))).await.is_err());
}

#[tokio::test]
async fn explicit_find_bound_returns_complete_granted_files_in_direct_order() {
    for count in [9, 32] {
        let source = if count == 9 {
            r#"{ Ok(kaji.find("**/*.rs", 32).await?) }"#
        } else {
            r#"{ let files = kaji.find("**/*.rs", 32).await?; Ok(files.len()) }"#
        };
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        let expected: Vec<_> = (0..count).map(|i| format!("src/f{i:02}.rs")).collect();
        let allowed: Vec<_> = expected.iter().rev().cloned().collect();
        for path in &allowed {
            fs::write(repo.join(path), "fn example() {}\n").unwrap();
        }
        fs::write(repo.join("src/ungranted.rs"), "fn private() {}\n").unwrap();

        let mut inspector = crate::actions::Inspector::open(&repo, allowed.clone()).unwrap();
        let mut direct = inspector.execute("find", r#"{"glob":"**/*.rs"}"#).unwrap();
        assert!(direct.complete, "{direct:?}");
        assert!(direct.partial.is_empty());
        assert!(direct.next.is_none());
        assert_eq!(
            direct
                .items
                .iter()
                .map(|span| &span.path)
                .collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>()
        );
        for span in &mut direct.items {
            span.handle.clear();
        }

        let session = Session::recorded(
            repo,
            allowed,
            vec![
                batch(vec![(
                    "block".into(),
                    "fabric_exec".into(),
                    json!({"source":source}).to_string(),
                )]),
                Response {
                    text: "Found the files.".into(),
                    ..batch(vec![])
                },
            ],
            None,
        )
        .await
        .unwrap();
        let client = &session.client;
        client
            .submit(
                CommandId(1),
                Command::Ask {
                    text: "List Rust files.".into(),
                },
            )
            .await
            .unwrap();
        let change = terminal(client).await;
        assert!(matches!(change, Change::Answer { .. }), "{change:?}");

        assert_eq!(evidence(client), vec![direct.clone()]);
        let exchanges = client.view.borrow().turn.exchanges().unwrap();
        let [(wire, raw)] = exchanges[0].results.as_slice() else {
            panic!("expected one outer result")
        };
        assert_eq!(wire, "block");
        let output: serde_json::Value = serde_json::from_str(raw).unwrap();
        if count == 32 {
            assert_eq!(output["Ok"], json!(32));
        } else {
            let mut returned: Vec<crate::actions::Span> =
                serde_json::from_value(output["Ok"].clone()).unwrap();
            for span in &mut returned {
                span.handle.clear();
            }
            assert_eq!(returned, direct.items);
        }
        session.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn guest_keeps_intermediate_reads_private_and_returns_the_same_page_as_direct() {
    use serde_json::Value;
    use streaming_tests::SENT;

    const PROGRAM: &str = r#"{
        let log = kaji.grep("fn replay(").await?;
        let test = kaji.grep("fn runs_example(").await?;
        let _ = kaji.read(log, 3).await?;
        Ok(kaji.read(test, 3).await?)
    }"#;
    const MARKER: &str = "PRIVATE_INTERMEDIATE_LOG_486";
    let dir = fixture();
    let log = format!("fn replay() {{\n// {MARKER}\n}}\n");
    let excerpt = "fn runs_example() {\n    check_result();\n}\n";
    fs::write(dir.path().join("repo/src/main.rs"), &log).unwrap();
    fs::write(dir.path().join("repo/tests/cli.rs"), excerpt).unwrap();
    let mut settled = Vec::new();
    for source in [None, Some(PROGRAM)] {
        let session = open(dir.path(), true, source).await;
        let client = &session.client;
        let text = "Inspect replay and runs_example, then return only the test excerpt.";
        SENT.set(Some(vec![]));
        client
            .submit(CommandId(1), Command::Ask { text: text.into() })
            .await
            .unwrap();
        let answer = terminal(client).await;
        let sent = SENT.take().unwrap();
        assert!(matches!(answer, Change::Answer { .. }), "{answer:?}");
        let pages = evidence(client);
        assert_eq!(pages.len(), 4);
        assert_eq!(pages[2].text.as_deref(), Some(log.as_str()));
        assert_eq!(pages[3].text.as_deref(), Some(excerpt));
        {
            let journal = client.view.borrow();
            let (turn, _) = journal.context().unwrap();
            use crate::session::{Recall, RecallQuery};
            for query in [
                RecallQuery::Literal(MARKER),
                RecallQuery::Terms("486 private"),
            ] {
                let action = Recall::Search { after: None };
                let matcher = action.validate(query).unwrap();
                let recall = action
                    .read((session.id(), turn), &journal, &matcher, None)
                    .unwrap();
                assert_eq!(recall.hits.len(), usize::from(source.is_none()));
                assert_eq!(recall.scanned, if source.is_some() { 1 } else { 2 });
            }
            let last = journal.turn.batches.len() - 1;
            let group = journal.turn.exchange(last).unwrap().render(6912).unwrap();
            assert_eq!(
                str::from_utf8(&group).unwrap().contains(MARKER),
                source.is_none()
            );
        }
        assert_eq!(sent.len(), if source.is_some() { 2 } else { 3 });
        let input = sent.last().unwrap();
        assert_eq!(
            str::from_utf8(input).unwrap().contains(MARKER),
            source.is_none()
        );
        let request: Value = serde_json::from_slice(input).unwrap();
        let last = request["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["role"], "tool");
        let result: Value = serde_json::from_str(last["content"].as_str().unwrap()).unwrap();
        let selected = if source.is_some() {
            &result["Ok"]
        } else {
            &result
        };
        assert_eq!(
            selected,
            &json!(client.view.borrow().turn.pages().last().unwrap())
        );
        settled.push(pages);
        session.shutdown().await.unwrap();
    }
    assert_eq!(settled[0], settled[1]);
}

fn history(snapshot: &Snapshot) -> (Vec<u32>, Vec<u32>) {
    let mut charged = Vec::new();
    let mut settled = Vec::new();
    for event in &snapshot.recent {
        match event.change {
            Change::GuestWaiting { charged: n } => charged.push(n),
            Change::GuestSettled { ordinal } => settled.push(ordinal),
            _ => {}
        }
    }
    (charged, settled)
}

async fn resume(session: Session, mixed: bool, cut: u64, first: u32) {
    let client = &session.client;
    let last = if mixed { 13 } else { 10 };
    if cut == 0 {
        assert_eq!(client.snapshot().await.unwrap().status, Status::Idle);
        assert_eq!(client.receipt(CommandId(1)).await.unwrap(), None);
        client.submit(CommandId(1), ask(mixed)).await.unwrap();
        assert!(matches!(terminal(client).await, Change::Answer { .. }));
        return session.shutdown().await.unwrap();
    }
    let receipt = client.receipt(CommandId(1)).await.unwrap().unwrap();
    let turn = receipt.turn.unwrap();
    let before = client.snapshot().await.unwrap();
    assert_eq!(before.revision, Revision(cut + u64::from(cut < last)));
    assert_eq!(
        client.submit(CommandId(1), ask(mixed)).await.unwrap(),
        receipt
    );
    assert_eq!(client.snapshot().await.unwrap(), before);
    let (charges, ordinals) = if mixed {
        (vec![1, 2, 4], vec![0, 1, 2 + first, 3 - first])
    } else {
        (vec![1, 2], vec![0, 1])
    };
    let waiting = if mixed && cut >= 8 {
        3
    } else {
        usize::from(cut >= 4) + usize::from(cut >= 6)
    };
    let settled = usize::from(cut >= 5)
        + usize::from(cut >= 7)
        + usize::from(mixed && cut >= 9)
        + usize::from(mixed && cut >= 10);
    assert_eq!(
        history(&before),
        (charges[..waiting].to_vec(), ordinals[..settled].to_vec())
    );
    let partial_join = mixed && cut == 9;
    assert_eq!(
        client.view.borrow().turn.ledger.has_reservation(),
        partial_join
    );
    assert_eq!(operations(client), settled + usize::from(partial_join));
    assert_eq!(
        client.view.borrow().turn.attempts,
        usize::from(cut >= 2) + usize::from(cut >= last - 1)
    );
    let resume = Command::Resume {
        turn,
        expected: before.revision,
    };
    if cut == 2 || cut == last - 1 {
        assert_eq!(before.status, Status::Uncertain(turn));
        assert_eq!(
            client.submit(CommandId(2), resume).await,
            Err(Error::Conflict)
        );
        assert_eq!(client.snapshot().await.unwrap(), before);
        return session.shutdown().await.unwrap();
    }
    if cut == last {
        assert_eq!(before.status, Status::Finished(turn));
        return session.shutdown().await.unwrap();
    }
    assert_eq!(before.status, Status::Held(turn));
    let accepted = client.submit(CommandId(2), resume.clone()).await.unwrap();
    let change = terminal_after(client, Some(accepted.cursor.clone())).await;
    assert!(matches!(change, Change::Answer { .. }), "{change:?}");
    assert_eq!(client.submit(CommandId(2), resume).await.unwrap(), accepted);
    let after = client.snapshot().await.unwrap();
    let (spent, completed) = history(&after);
    assert_eq!(spent, charges);
    assert_eq!(completed, ordinals);
    assert_eq!(operations(client), ordinals.len());
    assert!(!client.view.borrow().turn.ledger.has_reservation());
    assert_eq!(
        after
            .recent
            .iter()
            .filter(|row| matches!(row.change, Change::GuestComplete))
            .count(),
        1
    );
    session.shutdown().await.unwrap();
}

fn child(root: &Path, mixed: bool, first: u32) -> std::process::Command {
    let mut cmd = std::process::Command::new(env::current_exe().unwrap());
    cmd.env_clear()
        .env("KAJI_MATRIX_ROOT", root)
        .env("KAJI_GUEST_MIXED", mixed.to_string())
        .env("KAJI_GUEST_FIRST", first.to_string())
        .args([
            "--exact",
            "driver::guest_tests::guest_restart_matrix",
            "--nocapture",
        ])
        .stdout(std::process::Stdio::null());
    cmd
}

#[tokio::test]
async fn unavailable_pair_holds_both_reads_until_explicit_resume() {
    let check_costs = |client: &Client, root: &Path, guest: bool| {
        let scan: usize = ["src/main.rs", "tests/cli.rs"]
            .iter()
            .map(|name| fs::read(root.join("repo").join(name)).unwrap().len())
            .sum();
        // Two searches and one check before the next direct request.
        // Guest execution rechecks before each subsequent plan and dispatch.
        let scans = if guest { 5 } else { 3 };
        assert_eq!(client.view.borrow().turn.ledger.costs(), (2, scans * scan));
    };
    if let Some(root) = env::var_os("KAJI_TEST_DENY_PAIR") {
        for guest in [Some(MIXED), None] {
            let session = open(Path::new(&root), true, guest).await;
            let client = &session.client;
            let admission = client.submit(CommandId(1), ask(true)).await.unwrap();
            let outcome = terminal_after(client, Some(admission.cursor)).await;
            assert_eq!(
                outcome,
                Change::Failed {
                    code: "workspace_unavailable".into()
                }
            );
            let held = client.snapshot().await.unwrap();
            assert_eq!(held.status, Status::Held(admission.turn.unwrap()));
            check_costs(client, Path::new(&root), guest.is_some());
            session.shutdown().await.unwrap();
        }
        return;
    }
    let dir = fixture();
    let status = std::process::Command::new(env::current_exe().unwrap())
        .env_clear()
        .env("KAJI_TEST_DENY_PAIR", dir.path())
        .args([
            "--exact",
            "driver::guest_tests::unavailable_pair_holds_both_reads_until_explicit_resume",
            "--nocapture",
        ])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());

    for guest in [Some(MIXED), None] {
        let session = open(dir.path(), true, guest).await;
        let client = &session.client;
        let held = client.snapshot().await.unwrap();
        let Status::Held(turn) = held.status else {
            panic!("lost pending pair")
        };
        check_costs(client, dir.path(), guest.is_some());
        if guest.is_some() {
            assert_eq!(history(&held), (vec![1, 2, 4], vec![0, 1]));
        } else {
            let view = client.view.borrow();
            let pair = view.turn.read_pair().unwrap();
            assert_eq!(
                pair.each_ref().map(|call| call.wire_id.as_str()),
                ["read-0", "read-1"]
            );
        }
        let attempt = client.view.borrow().attempt;
        let resume = Command::Resume {
            turn,
            expected: held.revision,
        };
        let resumed = client.submit(CommandId(2), resume.clone()).await.unwrap();
        let answer = terminal_after(client, Some(resumed.cursor.clone())).await;
        assert!(matches!(answer, Change::Answer { .. }), "{answer:?}");
        assert_eq!(client.submit(CommandId(2), resume).await.unwrap(), resumed);
        assert_eq!(operations(client), 4);
        assert_eq!(client.view.borrow().attempt, attempt + 1);
        if guest.is_some() {
            let (charges, mut ordinals) = history(&client.snapshot().await.unwrap());
            assert_eq!(charges, [1, 2, 4]);
            ordinals.sort_unstable();
            assert_eq!(ordinals, [0, 1, 2, 3]);
        } else {
            let exchanges = client.view.borrow().turn.exchanges().unwrap();
            let ids: Vec<_> = exchanges[1]
                .results
                .iter()
                .map(|(wire, _)| wire.as_str())
                .collect();
            assert_eq!(ids, ["read-0", "read-1"]);
        }
        session.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn guest_restart_matrix() {
    if let Some(root) = env::var_os("KAJI_MATRIX_ROOT") {
        let mixed = env::var("KAJI_GUEST_MIXED").unwrap() == "true";
        let source = match env::var("KAJI_GUEST_PROGRAM").as_deref() {
            Ok("collections") => COLLECTIONS,
            Ok("named") => NAMED,
            _ if mixed => MIXED,
            _ => DEPENDENT,
        };
        let session = open(Path::new(&root), mixed, Some(source)).await;
        if let Ok(cut) = env::var("KAJI_GUEST_RESUME") {
            return resume(
                session,
                mixed,
                cut.parse().unwrap(),
                env::var("KAJI_GUEST_FIRST").unwrap().parse().unwrap(),
            )
            .await;
        }
        session
            .client
            .submit(CommandId(1), ask(mixed))
            .await
            .unwrap();
        panic!("missed crash point: {:?}", terminal(&session.client).await);
    }

    // Repeat the two join commits with the opposite lane finishing first.
    for (mixed, first, cuts) in [(false, 0, 1..=10), (true, 0, 1..=13), (true, 1, 9..=10)] {
        let last = if mixed { 13 } else { 10 };
        for seq in cuts {
            for (side, committed) in [("before", seq - 1), ("after", seq)] {
                let dir = fixture();
                let root = dir.path();
                let effects = root.join("effects");
                fs::File::create_new(&effects).unwrap();
                let cut = format!("{side}-{seq}");
                let status = child(root, mixed, first)
                    .env("KAJI_TEST_CUT", &cut)
                    .status()
                    .unwrap();
                assert_eq!(status.code(), Some(71), "mixed={mixed} first={first} {cut}");
                // Each send follows its reservation and precedes the result commit.
                let trace = || fs::read_to_string(&effects).unwrap();
                let sent = match seq {
                    1 | 2 => "",
                    n if n == last => "send-1\nsend-2\n",
                    _ => "send-1\n",
                };
                assert_eq!(trace(), sent, "{cut}");
                let status = child(root, mixed, first)
                    .env("KAJI_GUEST_RESUME", committed.to_string())
                    .status()
                    .unwrap();
                assert!(status.success(), "mixed={mixed} first={first} {cut}");
                if committed == 2 || committed == last - 1 {
                    assert_eq!(trace(), sent, "{cut}");
                } else {
                    assert_eq!(trace(), "send-1\nsend-2\n", "{cut}");
                    compare(root, mixed).await;
                }
            }
        }
    }
}

#[tokio::test]
async fn only_the_new_local_owner_can_resume_a_partial_join() {
    for first in [0, 1] {
        let dir = fixture();
        let root = dir.path();
        let status = child(root, true, first)
            .env("KAJI_TEST_CUT", "after-9")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(71));

        let owner = open(root, true, Some(MIXED)).await;
        let stale = owner.handle();
        let held = stale.snapshot().await.unwrap();
        let Status::Held(turn) = held.status else {
            panic!("expected a held join")
        };
        assert!(matches!(
            try_open(root, true, Some(MIXED)).await,
            Err(Error::Busy)
        ));
        owner.shutdown().await.unwrap();

        let next = open(root, true, Some(MIXED)).await;
        let command = Command::Resume {
            turn,
            expected: held.revision,
        };
        assert_eq!(
            stale.submit(CommandId(2), command).await,
            Err(Error::Closed)
        );
        let outdated = Command::Resume {
            turn,
            expected: Revision(held.revision.0 - 1),
        };
        assert_eq!(
            next.client.submit(CommandId(2), outdated).await,
            Err(Error::Conflict)
        );
        assert_eq!(next.client.receipt(CommandId(2)).await.unwrap(), None);
        assert_eq!(next.client.snapshot().await.unwrap(), held);
        resume(next, true, 9, first).await;
        compare(root, true).await;
    }
}

#[tokio::test]
async fn changed_source_blocks_dependent_read_on_resume() {
    let dir = fixture();
    let root = dir.path();
    let status = child(root, false, 0)
        .env("KAJI_TEST_CUT", "after-5")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(71));
    fs::write(root.join("repo/tests/cli.rs"), "unrelated").unwrap();
    let session = open(root, false, Some(DEPENDENT)).await;
    let client = &session.client;
    let view = client.snapshot().await.unwrap();
    let Status::Held(turn) = view.status else {
        panic!("expected paused turn")
    };
    client
        .submit(
            CommandId(2),
            Command::Resume {
                turn,
                expected: view.revision,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        terminal(client).await,
        Change::Failed {
            code: "guest_evidence_revoked".into()
        }
    );
    assert_eq!(operations(client), 1);
    assert_eq!(client.view.borrow().turn.attempts, 1);
    assert_eq!(
        history(&client.snapshot().await.unwrap()),
        (vec![1], vec![0])
    );
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_collection_bound_rejects_the_whole_block_before_find() {
    let source = COLLECTIONS.replace("take(2)", "take(33)");
    rejected_before_find(&source, "T008", "33").await;
}

#[tokio::test]
async fn a_bad_second_lane_reports_its_argument_before_either_search_runs() {
    let source = MIXED.replace("kaji.read(test, 3)", "kaji.read(test, \"三\")");
    rejected_before_find(&source, "T002", "\"三\"").await;
}

#[tokio::test]
async fn loop_carried_read_bounds_are_checked_before_any_search() {
    let source = r#"{
        let mut c=kaji.collector(3)?;
        c.push(1)?;
        for take in [false,true] {
            if take {
                if let Some(n)=c.into_iter().nth(1) {
                    let h=kaji.grep("x").await?;
                    let _=kaji.read(h,n).await?;
                }
                break;
            }
            c.push(65)?;
        }
        Ok(true)
    }"#;
    rejected_before_find(source, "T012", "65").await;
}

#[tokio::test]
async fn discarded_join_is_rejected_before_either_lane_runs() {
    let source = r#"{ let _ = kaji.join2(kaji.grep("x"), kaji.grep("y")).await?; Ok(true) }"#;
    rejected_before_find(source, "T003", "_").await;
}

#[tokio::test]
async fn helper_returns_cannot_skip_pending_lanes() {
    let source = r#"{
        fn first(a:Result<Hit,ToolError>, b:Result<Hit,ToolError>) -> Result<Hit,ToolError> {
            for row in [a,b] { return row; }
            Err("empty")
        }
        Ok(first(kaji.grep("x").await, kaji.grep("y").await)?)
    }"#;
    rejected_before_find(source, "T003", "return row").await;
    let nested = source.replace("return row;", "for n in [1] { return row; }");
    rejected_before_find(&nested, "T003", "return row").await;
}

#[tokio::test]
async fn missing_file_input_rejects_the_program_before_the_first_lookup() {
    let source = r#"{
        let files = kaji.find("**/*.rs").await?;
        Ok(kaji.file(kaji.payload("target")).await?)
    }"#;
    rejected_before_find(source, "T010", r#"kaji.payload("target")"#).await;
}

#[tokio::test]
async fn computed_tool_names_are_rejected_before_any_read() {
    let source =
        r#"{ let f=kaji.find("**/*.rs").await?; let name="shell"; Ok(kaji.call(name).await?) }"#;
    rejected_before_find(source, "S001", "call").await;
    let indexed = source.replace("kaji.call(name)", "kaji[name]()");
    rejected_before_find(&indexed, "S001", "kaji[name]().await").await;
}

#[tokio::test]
async fn recursive_helper_is_rejected_before_find() {
    let source = r#"{ fn recurse(v:u64)->u64 {recurse(v)}
        let files=kaji.find("**/*.rs").await?; Ok(recurse(1)) }"#;
    rejected_before_find(source, "N003", "recurse(v)").await;
}

async fn rejected_before_find(source: &str, code: &str, span: &str) {
    let dir = fixture();
    let session = open(dir.path(), true, Some(source)).await;
    let client = &session.client;
    client.submit(CommandId(1), ask(true)).await.unwrap();
    assert_eq!(
        terminal(client).await,
        Change::Failed {
            code: "invalid_call".into()
        }
    );
    let snapshot = client.snapshot().await.unwrap();
    assert!(snapshot.recent.iter().any(|event| matches!(
        &event.change,
        Change::GuestRejected(error) if error.code == code && &source[error.start..error.end] == span
    )));
    assert_eq!(history(&snapshot), (vec![], vec![]));
    assert_eq!(operations(client), 0);
    assert!(evidence(client).is_empty());
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn collection_loop_resumes_after_a_miss_without_repeating_its_search() {
    resume_after_miss("collections", COLLECTIONS).await;
}

#[tokio::test]
async fn named_record_survives_a_process_exit_during_lookup() {
    resume_after_miss("named", NAMED).await;
}

async fn resume_after_miss(program: &str, source: &str) {
    let dir = fixture();
    let root = dir.path();
    let status = child(root, true, 0)
        .env("KAJI_GUEST_PROGRAM", program)
        .env("KAJI_TEST_CUT", "after-7")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(71));
    let session = open(root, true, Some(source)).await;
    let client = &session.client;
    let held = client.snapshot().await.unwrap();
    let Status::Held(turn) = held.status else {
        panic!("expected held turn")
    };
    assert_eq!(history(&held), (vec![1, 2], vec![0, 1]));
    // Receipts stay in the saved guest frame until the whole call finishes.
    assert_eq!(operations(client), 2);
    assert!(evidence(client).is_empty());
    client
        .submit(
            CommandId(2),
            Command::Resume {
                turn,
                expected: held.revision,
            },
        )
        .await
        .unwrap();
    let answer = terminal(client).await;
    assert!(
        matches!(&answer, Change::Answer { cites, .. } if cites.len() == 1),
        "{answer:?}"
    );
    assert_eq!(
        history(&client.snapshot().await.unwrap()),
        (vec![1, 2, 3, 4], vec![0, 1, 2, 3])
    );
    let pages = evidence(client);
    assert_eq!(operations(client), 4);
    assert_eq!(pages.len(), 4);
    assert!(pages[1].complete && pages[1].items.is_empty());
    assert_eq!(pages[2].items[0].path, "src/main.rs");
    assert_eq!(pages[3].items[0].path, "src/main.rs");
    assert!(pages[3].text.as_ref().unwrap().starts_with("fn replay("));
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_fresh_ask_resets_the_guest_repeat_limit_and_warning() {
    let dir = fixture();
    let source = r#"{ Ok(kaji.grep("fn rejects_extra_arguments").await?) }"#;
    let args = json!({"source":source}).to_string();
    let mut script = Vec::new();
    for id in ["first", "second", "third"] {
        script.push(batch(vec![(id.into(), "fabric_exec".into(), args.clone())]));
    }
    script.push(Response {
        text: "Found the test.".into(),
        ..batch(vec![])
    });
    let session = Session::recorded(
        dir.path().join("repo"),
        vec!["tests/cli.rs".into()],
        script,
        Some(dir.path().join("repeats")),
    )
    .await
    .unwrap();
    let client = &session.client;
    for id in [CommandId(1), CommandId(2)] {
        streaming_tests::SENT.set(Some(vec![]));
        let receipt = client.submit(id, ask(false)).await.unwrap();
        let answer = terminal_after(client, Some(receipt.cursor)).await;
        assert!(matches!(answer, Change::Answer { .. }), "{answer:?}");
        assert_eq!(operations(client), 3);
        let sent = streaming_tests::SENT.take().unwrap();
        let warnings: Vec<_> = sent
            .iter()
            .map(|input| {
                str::from_utf8(input)
                    .unwrap()
                    .contains("The sixth identical call")
            })
            .collect();
        assert_eq!(warnings, [false, false, false, true]);
    }
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn repeats_across_exchanges_warn_then_reject_the_whole_sixth_batch() {
    let dir = fixture();
    let source = r#"{ Ok(kaji.grep(kaji.payload("query")).await?) }"#;
    let call = |i| {
        let key = if i <= 3 { "payloads" } else { "strings" };
        let mut value = json!({"query":"fn rejects_extra_arguments"});
        for _ in 0..(i - 1) % 3 {
            value = json!(value.to_string());
        }
        (
            format!("call-{i}"),
            "fabric_exec".into(),
            json!({"source":source, (key):value}).to_string(),
        )
    };
    let mut script: Vec<_> = (1..=5).map(|i| batch(vec![call(i)])).collect();
    script.push(batch(vec![
        call(6),
        (
            "sibling".into(),
            "fabric_exec".into(),
            json!({"source":DEPENDENT}).to_string(),
        ),
    ]));
    let session = Session::recorded(
        dir.path().join("repo"),
        vec!["tests/cli.rs".into()],
        script,
        Some(dir.path().join("repeats")),
    )
    .await
    .unwrap();
    let client = &session.client;
    client.submit(CommandId(1), ask(false)).await.unwrap();
    assert!(matches!(terminal(client).await, Change::Failed { .. }));
    let snapshot = client.snapshot().await.unwrap();
    assert!(
        snapshot.recent.iter().any(
            |event| matches!(&event.change,Change::GuestRejected(d) if d.code=="repeat_limit")
        ),
        "{snapshot:?}"
    );
    assert_eq!(operations(client), 5);
    let turn = client.view.borrow().turn.clone();
    assert_eq!(turn.batches.len(), 5);
    for (i, exchange) in turn.exchanges().unwrap().iter().enumerate() {
        assert_eq!(exchange.calls[0].2, call(i + 1).2);
    }
    let project = |limit| {
        crate::context::for_turn(
            (session.id(), crate::session::TurnId(1)),
            &turn,
            "why?",
            true,
            limit,
            None,
            &Default::default(),
        )
        .unwrap()
    };
    let full = project(65536);
    let folded = project(full.input.len() - 1);
    assert!(folded.fold.is_some());
    for request in [full, folded] {
        let wire: serde_json::Value = serde_json::from_slice(&request.input).unwrap();
        assert!(
            wire["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("5 times")
        );
    }
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn match_list_scope_requires_a_file_before_running_the_first_query() {
    let source =
        r#"{ let hits=kaji.grep_all("value").await?; Ok(kaji.grep_all_in(hits,"second").await?) }"#;
    rejected_before_find(source, "T002", "hits").await;
}

#[tokio::test]
async fn borrowed_lookup_cannot_suspend_even_on_the_missing_path() {
    let src = r#"{ let hits=kaji.grep_all("fn").await?;
        let line=match hits.get(0) {
            Some(hit)=>hit.line,
            None=>{let h=kaji.grep("fallback").await?; 1}
        };
        Ok(line) }"#;
    rejected_before_find(src, "T005", r#"kaji.grep("fallback").await"#).await;
}

#[tokio::test]
async fn an_invalid_fold_blocks_the_initial_search() {
    let src = r#"{ let hits=kaji.grep_all("fn").await?;
        Ok(hits.into_iter().fold(false, |_, hit| hit.line)) }"#;
    rejected_before_find(src, "T002", "hit.line").await;
}

// Installed only in the isolated child. Hold the first pure yield after a
// search until the owner has actually cancelled its blocking task's token.
static AT_YIELD: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();

struct YieldGate {
    ready: tokio::sync::Notify,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    calls: AtomicUsize,
    count: AtomicUsize,
    scheduled: AtomicUsize,
}

static SCHEDULED_YIELD: std::sync::OnceLock<YieldGate> = std::sync::OnceLock::new();

pub(super) fn record_resubmission() {
    if let Some(gate) = SCHEDULED_YIELD.get() {
        gate.scheduled.fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn pause_at_yield(inspector: &crate::actions::Inspector) {
    if let Some(gate) = SCHEDULED_YIELD.get()
        && inspector.calls() == gate.calls.load(Ordering::SeqCst)
        && gate.count.fetch_add(1, Ordering::SeqCst) == 0
    {
        gate.ready.notify_one();
        gate.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
    }
    static FIRST: std::sync::Once = std::sync::Once::new();
    if let Some(ready) = AT_YIELD.get()
        && inspector.calls() == 1
    {
        FIRST.call_once(|| {
            ready.notify_one();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !inspector.cancelled() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
    }
}

#[test]
fn pure_guest_yields_release_the_only_blocking_worker() {
    if env::var_os("KAJI_SCHEDULED_YIELD").is_none() {
        let status = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "driver::guest_tests::pure_guest_yields_release_the_only_blocking_worker",
                "--nocapture",
            ])
            .env("KAJI_SCHEDULED_YIELD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (release, resume) = std::sync::mpsc::channel();
        let gate = SCHEDULED_YIELD.get_or_init(|| YieldGate {
            ready: tokio::sync::Notify::new(),
            release: std::sync::Mutex::new(resume),
            calls: AtomicUsize::new(1),
            count: AtomicUsize::new(0),
            scheduled: AtomicUsize::new(0),
        });
        let dir = fixture();
        let search = r#"let hit = kaji.grep("fn rejects_extra_arguments").await?;"#;
        let spin = r#"
            let mut out = kaji.collector(32)?;
            for n in [1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,
                      17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32] {
                if n == 2 { continue; }
                out.push(n)?;
            }
        "#;
        let result = "Ok(kaji.read(hit, 3).await?)";
        let source = &format!("{{ {search} {spin} {result} }}");
        crate::guest::check::compile(source).unwrap();
        let session = open(dir.path(), false, Some(source)).await;
        let client = &session.client;
        client.submit(CommandId(1), ask(false)).await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), gate.ready.notified())
            .await
            .unwrap();
        assert_eq!(operations(client), 1);
        let probe = tokio::task::spawn_blocking(move || gate.count.load(Ordering::SeqCst));
        release.send(()).unwrap();
        let observed = tokio::time::timeout(Duration::from_secs(10), probe)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(terminal(client).await, Change::Answer { .. }));
        assert_eq!(
            history(&client.snapshot().await.unwrap()),
            (vec![1, 2], vec![0, 1])
        );
        assert_eq!(operations(client), 2);
        assert!(gate.count.load(Ordering::SeqCst) >= 2);
        session.shutdown().await.unwrap();
        assert_eq!(
            observed, 1,
            "the guest retained the blocking worker past its second yield"
        );
        assert_eq!(
            gate.scheduled.load(Ordering::SeqCst),
            gate.count.load(Ordering::SeqCst)
        );

        for (queued, pause) in [(false, false), (true, false), (false, true)] {
            let calls = usize::from(!pause);
            gate.calls.store(calls, Ordering::SeqCst);
            gate.count.store(0, Ordering::SeqCst);
            gate.scheduled.store(0, Ordering::SeqCst);
            let other = fixture();
            let session = if pause {
                // Stop at a pure yield before the first tool. Resume on the
                // same owner must not re-arm the supervised interruption.
                let early = format!("{{ {spin} {search} {result} }}");
                Session::open(OpenOptions {
                    root: other.path().join("repo"),
                    allowed: vec!["tests/cli.rs".into()],
                    allow_directories: false,
                    state_dir: other.path().join("guest"),
                    target: Target::New,
                    profile: ModelProfile::Recorded(recorded_turn(false, Some(&early))),
                    pause_after_tool: true,
                })
                .await
                .unwrap()
            } else {
                open(other.path(), false, Some(source)).await
            };
            let client = &session.client;
            let turn = client
                .submit(CommandId(1), ask(false))
                .await
                .unwrap()
                .turn
                .unwrap();
            tokio::time::timeout(Duration::from_secs(10), gate.ready.notified())
                .await
                .unwrap();
            // Keep this single-thread runtime on the client until the blocking
            // worker has returned. The owner's next poll sees both results ready.
            let remaining = |client: &Client| {
                serde_json::to_value(&client.view.borrow().turn.ledger).unwrap()["remaining"]
                    .as_u64()
                    .unwrap()
            };
            let before = remaining(client);
            let (done, wait) = std::sync::mpsc::channel();
            let (unblock, hold) = std::sync::mpsc::channel();
            let barrier = tokio::task::spawn_blocking(move || {
                done.send(()).unwrap();
                hold.recv_timeout(Duration::from_secs(10)).unwrap();
            });
            release.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            if queued {
                // Keep the next slice queued on the only worker, then stop.
                tokio::time::timeout(Duration::from_secs(10), async {
                    while gate.scheduled.load(Ordering::SeqCst) == 0 {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            }
            client
                .submit(CommandId(2), Command::Stop { turn })
                .await
                .unwrap();
            unblock.send(()).unwrap();
            barrier.await.unwrap();
            let mut feed = client.subscribe(None);
            tokio::time::timeout(Duration::from_secs(10), async {
                while feed.next().await.unwrap().unwrap().change != Change::Stopped {}
            })
            .await
            .unwrap();
            assert_eq!(
                gate.scheduled.load(Ordering::SeqCst),
                usize::from(queued),
                "unexpected scheduling after stop"
            );
            assert_eq!(gate.count.load(Ordering::SeqCst), 1);
            assert_eq!(operations(client), calls);
            if pause {
                let held = client.snapshot().await.unwrap();
                assert_eq!(held.status, Status::Held(turn));
                assert_eq!(history(&held), (vec![], vec![]));
                let resumed = client
                    .submit(
                        CommandId(3),
                        Command::Resume {
                            turn,
                            expected: held.revision,
                        },
                    )
                    .await
                    .unwrap();
                assert!(matches!(
                    terminal_after(client, Some(resumed.cursor)).await,
                    Change::Answer { .. }
                ));
                let finished = client.snapshot().await.unwrap();
                assert_eq!(finished.status, Status::Finished(turn));
                assert_eq!(history(&finished), (vec![1, 2], vec![0, 1]));
                assert_eq!(operations(client), 2);
                session.shutdown().await.unwrap();
                continue;
            }
            session.shutdown().await.unwrap();
            let reopened = open(other.path(), false, Some(source)).await;
            // This session has a grant for tests/cli.rs only.
            let scanned = fs::metadata(other.path().join("repo/tests/cli.rs"))
                .unwrap()
                .len();
            assert_eq!(
                before - remaining(&reopened.client),
                scanned,
                "unrecorded revalidation"
            );
            reopened.shutdown().await.unwrap();
        }
    });
}

#[tokio::test]
async fn stop_at_a_pure_yield_resumes_without_repeating_the_search() {
    if env::var_os("KAJI_STOP_AT_YIELD").is_none() {
        let status = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "driver::guest_tests::stop_at_a_pure_yield_resumes_without_repeating_the_search",
                "--nocapture",
            ])
            .env("KAJI_STOP_AT_YIELD", "1")
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let ready = AT_YIELD.get_or_init(tokio::sync::Notify::new);
    let dir = fixture();
    let source = r#"{
        let hit = kaji.grep("fn rejects_extra_arguments").await?;
        let mut out = kaji.collector(6)?;
        for n in [1,2,3,4,5,6] {
            if n == 2 { continue; }
            if n == 5 { break; }
            out.push(n)?;
        }
        Ok(kaji.read(hit, 3).await?)
    }"#;
    let session = open(dir.path(), false, Some(source)).await;
    let client = &session.client;
    let turn = client
        .submit(CommandId(1), ask(false))
        .await
        .unwrap()
        .turn
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), ready.notified())
        .await
        .unwrap();
    client
        .submit(CommandId(2), Command::Stop { turn })
        .await
        .unwrap();
    let mut feed = client.subscribe(None);
    tokio::time::timeout(Duration::from_secs(10), async {
        while feed.next().await.unwrap().unwrap().change != Change::Stopped {}
    })
    .await
    .unwrap();
    let held = client.snapshot().await.unwrap();
    assert_eq!(held.status, Status::Held(turn));
    assert_eq!(history(&held), (vec![1], vec![0]));
    assert_eq!(operations(client), 1);
    assert_eq!(client.view.borrow().turn.attempts, 1);
    session.shutdown().await.unwrap();

    let session = open(dir.path(), false, Some(source)).await;
    let client = &session.client;
    assert_eq!(client.snapshot().await.unwrap(), held);
    client
        .submit(
            CommandId(3),
            Command::Resume {
                turn,
                expected: held.revision,
            },
        )
        .await
        .unwrap();
    assert!(matches!(terminal(client).await, Change::Answer { .. }));
    let done = client.snapshot().await.unwrap();
    assert_eq!(history(&done), (vec![1, 2], vec![0, 1]));
    assert_eq!(operations(client), 2);
    assert_eq!(client.view.borrow().turn.attempts, 2);
    assert_eq!(
        done.recent
            .iter()
            .filter(|event| matches!(event.change, Change::Stopped))
            .count(),
        1
    );
    session.shutdown().await.unwrap();
}

struct PartialJoinGate {
    ready: tokio::sync::Notify,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

static PARTIAL_JOIN: std::sync::OnceLock<PartialJoinGate> = std::sync::OnceLock::new();

pub(crate) fn pause_partial_join(inspector: &crate::actions::Inspector) {
    static FIRST: std::sync::Once = std::sync::Once::new();
    if let Some(gate) = PARTIAL_JOIN.get() {
        FIRST.call_once(|| {
            gate.ready.notify_one();
            gate.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            assert!(inspector.cancelled());
        });
    }
}

async fn stop_paused_worker(
    client: &Client,
    turn: crate::session::TurnId,
    id: u128,
    release: impl FnOnce(),
) -> Snapshot {
    let stop = client
        .submit(CommandId(id), Command::Stop { turn })
        .await
        .unwrap();
    // A subsequent admission runs only after the owner has cancelled the
    // active worker, so the gate does not race the stop request.
    assert_eq!(
        client
            .submit(
                CommandId(id + 1),
                Command::Resume {
                    turn,
                    expected: stop.revision,
                }
            )
            .await,
        Err(Error::Busy)
    );
    release();
    let mut feed = client.subscribe(Some(stop.cursor));
    tokio::time::timeout(Duration::from_secs(10), async {
        while feed.next().await.unwrap().unwrap().change != Change::Stopped {}
    })
    .await
    .unwrap();
    let stopped = client.snapshot().await.unwrap();
    assert_eq!(stopped.status, Status::Held(turn));
    stopped
}

struct ActiveRead {
    path: String,
    release: std::sync::mpsc::Sender<Option<tokio::sync::oneshot::Sender<()>>>,
}

static ACTIVE_READS: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<ActiveRead>> =
    std::sync::OnceLock::new();

pub(crate) fn trace_read(path: &str, loaded: bool) {
    use std::io::Write;

    if let Some(reads) = ACTIVE_READS.get() {
        if loaded != (env::var("KAJI_ACTIVE_PAIR").unwrap() == "loaded") {
            return;
        }
        // A scoped lane exits only after it queues its result. Dropping this
        // sender lets the owner test stop at that point without a timer.
        thread_local! {
            static EXIT: std::cell::OnceCell<tokio::sync::oneshot::Sender<()>> = const { std::cell::OnceCell::new() };
        }
        let (release, gate) = std::sync::mpsc::channel();
        reads
            .send(ActiveRead {
                path: path.into(),
                release,
            })
            .unwrap();
        if let Some(sender) = gate.recv_timeout(Duration::from_secs(10)).unwrap() {
            EXIT.with(|slot| slot.set(sender).unwrap());
        }
    }
    if !loaded && let Some(trace) = env::var_os("KAJI_READ_TRACE") {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(trace)
            .unwrap();
        file.write_all(format!("{path}\n").as_bytes()).unwrap();
    }
}

async fn paused_reads(
    reads: &mut tokio::sync::mpsc::UnboundedReceiver<ActiveRead>,
    paths: &[&str],
) -> Vec<ActiveRead> {
    let mut active = tokio::time::timeout(Duration::from_secs(10), async {
        let mut active = Vec::new();
        for _ in paths {
            active.push(reads.recv().await.unwrap());
        }
        active
    })
    .await
    .unwrap();
    active.sort_by(|a, b| a.path.cmp(&b.path));
    assert!(
        active
            .iter()
            .map(|r| r.path.as_str())
            .eq(paths.iter().copied())
    );
    active
}

fn release_reads(active: Vec<ActiveRead>) {
    for read in active {
        read.release.send(None).unwrap();
    }
}

#[tokio::test]
async fn direct_read_pair_keeps_declaration_order_after_reverse_completion() {
    if env::var_os("KAJI_DIRECT_PAIR_CHILD").is_none() {
        let mut child = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "driver::guest_tests::direct_read_pair_keeps_declaration_order_after_reverse_completion",
                "--nocapture",
            ])
            .env_clear()
            .env("KAJI_DIRECT_PAIR_CHILD", "1")
            .env("KAJI_ACTIVE_PAIR", "loaded")
            .spawn()
            .unwrap();
        let status = tokio::time::timeout(Duration::from_secs(45), async {
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        if status.is_err() {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert!(status.expect("direct-pair child timed out").success());
        return;
    }

    let (sender, mut reads) = tokio::sync::mpsc::unbounded_channel();
    ACTIVE_READS.set(sender).unwrap();
    for interrupt in [false, true] {
        reverse_reads(&mut reads, interrupt).await;
    }
}

async fn reverse_reads(
    reads: &mut tokio::sync::mpsc::UnboundedReceiver<ActiveRead>,
    interrupt: bool,
) {
    use streaming_tests::SENT;
    let dir = fixture();
    let files = [
        ("src/main.rs", "fn replay() {\n    left();\n}\n"),
        ("tests/cli.rs", "fn runs_example() {\n    right();\n}\n"),
    ];
    for (path, text) in files {
        fs::write(dir.path().join("repo").join(path), text).unwrap();
    }
    let mut session = open(dir.path(), true, None).await;
    let client = session.client.clone();
    SENT.set(Some(vec![]));
    let turn = client
        .submit(CommandId(1), ask(true))
        .await
        .unwrap()
        .turn
        .unwrap();
    let mut active = paused_reads(reads, &[files[0].0, files[1].0]).await;
    let mut feed = client.subscribe(Some(client.snapshot().await.unwrap().cursor));
    let before = client.view.borrow().clone();
    active.pop().unwrap().release.send(None).unwrap();
    assert_eq!(active[0].path, files[0].0);
    let second = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match feed.next().await.unwrap().unwrap().change {
                Change::Source { evidence, path, .. } => {
                    assert_eq!(path, files[1].0);
                    break evidence;
                }
                Change::Failed { code } => panic!("{code}"),
                _ => {}
            }
        }
    })
    .await
    .expect("second read did not settle while the first was held");
    assert!(client.view.borrow().turn.exchanges().is_err());
    // Neither a duplicate receipt nor a receipt moved to the other
    // authorized file can advance replay.
    let mut partial = client.view.borrow().clone();
    let settled = partial.turn.pages().last().unwrap().clone();
    let ledger = partial.turn.ledger.clone();
    let slot = |wire: &str| Mutation::ReadSlot(turn, wire.into(), settled.clone(), ledger.clone());
    assert_eq!(slot("read-1").apply(&mut partial), Err(Error::Conflict));
    assert_eq!(
        slot("read-0").apply(&mut before.clone()),
        Err(Error::Conflict)
    );
    assert_eq!(
        slot("unknown").apply(&mut before.clone()),
        Err(Error::Conflict)
    );
    let (calls, bytes) = client.view.borrow().turn.ledger.costs();
    assert_eq!(calls, 3);
    if interrupt {
        let id = session.id();
        let shutdown = tokio::spawn(session.shutdown());
        client.commands.closed().await;
        release_reads(active);
        shutdown.await.unwrap().unwrap();
        Session::verify(dir.path().join("direct"), id)
            .await
            .unwrap();
        session = open(dir.path(), true, None).await;
        let held = session.client.snapshot().await.unwrap();
        assert_eq!(held.status, Status::Held(turn));
        let saved = session.client.view.borrow().turn.clone();
        assert_eq!(saved.ledger.costs(), (4, bytes + files[0].1.len()));
        assert_eq!(saved.pending().unwrap().wire_id, "read-0");
        assert!(saved.read_pair().is_none());
        assert_eq!(saved.pages().count(), 3);
        assert!(reads.try_recv().is_err());
        session
            .client
            .submit(
                CommandId(2),
                Command::Resume {
                    turn,
                    expected: held.revision,
                },
            )
            .await
            .unwrap();
        active = paused_reads(reads, &[files[0].0]).await;
    }
    release_reads(active);
    let client = &session.client;
    let answer = terminal(client).await;
    assert_eq!(operations(client), 4 + usize::from(interrupt));
    let Change::Answer { cites, .. } = answer else {
        panic!("expected answer: {answer:?}")
    };
    let snapshot = client.snapshot().await.unwrap();
    let sources: Vec<_> = snapshot
        .recent
        .iter()
        .filter_map(|event| match &event.change {
            Change::Source { evidence, path, .. } => Some((*evidence, path.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0], (second, files[1].0));
    assert_eq!(sources[1].1, files[0].0);
    assert_eq!(cites, vec![sources[1].0, second]);

    // Recall is chronological even though the provider sees wire order.
    use crate::session::{Recall, RecallQuery};
    let search = Recall::Search { after: None };
    let matcher = search.validate(RecallQuery::Literal("fn ")).unwrap();
    let recall = search
        .read((session.id(), turn), &client.view.borrow(), &matcher, None)
        .unwrap();
    assert_eq!(recall.hits.len(), 2);
    assert_eq!(recall.hits[0].evidence, sources[1].0);
    assert_eq!(recall.hits[1].evidence, second);

    let exchanges = client.view.borrow().turn.exchanges().unwrap();
    let results = &exchanges[1].results;
    assert_eq!(results.len(), 2);
    let sent = SENT.take().unwrap();
    assert_eq!(sent.len(), 3);
    let request: serde_json::Value = serde_json::from_slice(sent.last().unwrap()).unwrap();
    let messages: Vec<_> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| {
            message["tool_call_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("read-"))
        })
        .collect();
    assert_eq!(messages.len(), 2);
    for (index, ((path, text), id)) in files.iter().zip(["read-0", "read-1"]).enumerate() {
        let (wire, raw) = &results[index];
        assert_eq!(wire.as_str(), id);
        assert_eq!(messages[index]["tool_call_id"], id);
        assert_eq!(messages[index]["content"].as_str().unwrap(), raw.as_str());
        let page: Page = serde_json::from_str(raw).unwrap();
        assert_eq!(page.items[0].path.as_str(), *path);
        assert_eq!(page.text.as_deref(), Some(*text));
    }
    assert!(reads.try_recv().is_err());
    tokio::time::timeout(Duration::from_secs(10), session.shutdown())
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn busy_join_does_not_block_another_owner_with_one_blocking_thread() {
    if env::var_os("KAJI_QUIET_OWNER_CHILD").is_none() {
        let status = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "driver::guest_tests::busy_join_does_not_block_another_owner_with_one_blocking_thread",
                "--nocapture",
            ])
            .env("KAJI_QUIET_OWNER_CHILD", "1")
            .env("KAJI_ACTIVE_PAIR", "loaded")
            .env_remove("KAJI_GUEST_FIRST")
            .env_remove("KAJI_MATRIX_ROOT")
            .env_remove("KAJI_READ_TRACE")
            .env_remove("KAJI_TEST_CUT")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let busy_dir = fixture();
            let quiet_dir = fixture();
            let busy = open(busy_dir.path(), true, Some(MIXED)).await;
            let quiet = open(quiet_dir.path(), false, Some(DEPENDENT)).await;
            let (sender, mut reads) = tokio::sync::mpsc::unbounded_channel();
            ACTIVE_READS.set(sender).unwrap();

            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            let turn =
                tokio::time::timeout_at(deadline, busy.client.submit(CommandId(1), ask(true)))
                    .await
                    .unwrap()
                    .unwrap()
                    .turn
                    .unwrap();
            let active = tokio::time::timeout_at(
                deadline,
                paused_reads(&mut reads, &["src/main.rs", "tests/cli.rs"]),
            )
            .await
            .expect("busy reads did not start");
            let progress = tokio::time::timeout_at(deadline, async {
                quiet.client.submit(CommandId(1), ask(false)).await.unwrap();
                release_reads(paused_reads(&mut reads, &["tests/cli.rs"]).await);
                terminal(&quiet.client).await
            })
            .await;

            let held = stop_paused_worker(&busy.client, turn, 2, || release_reads(active)).await;
            assert_eq!(history(&held), (vec![1, 2, 4], vec![0, 1]));
            assert!(
                matches!(progress, Ok(Change::Answer { .. })),
                "quiet owner did not finish while busy reads were held: {progress:?}"
            );
            quiet.shutdown().await.unwrap();

            let saved = busy.client.view.borrow().turn.ledger.clone();
            let guest = busy.client.view.borrow().turn.guest.clone().unwrap();
            let saved_ledger = serde_json::to_value(&saved).unwrap();
            assert!(saved.has_reservation());
            assert_eq!(saved_ledger["calls"], 4);
            assert_eq!(saved_ledger["pages"].as_array().unwrap().len(), 2);
            assert!(!saved_ledger["refs"].as_object().unwrap().is_empty());
            let guest_json = serde_json::to_value(&guest).unwrap();
            let waiting: Vec<_> = guest_json["waiting"]
                .as_array()
                .unwrap()
                .iter()
                .map(|intent| intent["ordinal"].as_u64().unwrap())
                .collect();
            assert_eq!(waiting, [2, 3]);
            let bytes = ["src/main.rs", "tests/cli.rs"].map(|path| {
                fs::metadata(busy_dir.path().join("repo").join(path))
                    .unwrap()
                    .len()
            });
            let tree = bytes[0] + bytes[1];
            let remaining = |ledger: &serde_json::Value| ledger["remaining"].as_u64().unwrap();
            let initial = serde_json::to_value(Ledger::default()).unwrap();
            assert_eq!(remaining(&initial) - remaining(&saved_ledger), 7 * tree);

            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            busy.client
                .submit(
                    CommandId(4),
                    Command::Resume {
                        turn,
                        expected: held.revision,
                    },
                )
                .await
                .unwrap();
            let active = tokio::time::timeout_at(
                deadline,
                paused_reads(&mut reads, &["src/main.rs", "tests/cli.rs"]),
            )
            .await
            .expect("resumed busy reads did not start");
            let client = busy.client.clone();
            let shutdown = tokio::spawn(busy.shutdown());
            tokio::time::timeout_at(deadline, client.commands.closed())
                .await
                .expect("owner did not begin shutdown");
            assert!(matches!(
                tokio::time::timeout_at(deadline, try_open(busy_dir.path(), true, Some(MIXED)))
                    .await
                    .expect("second owner did not try to open"),
                Err(Error::Busy)
            ));
            assert!(!shutdown.is_finished());
            release_reads(active);
            tokio::time::timeout(Duration::from_secs(5), shutdown)
                .await
                .expect("shutdown did not drain")
                .unwrap()
                .unwrap();
            let reopened = open(busy_dir.path(), true, Some(MIXED)).await;
            let client = &reopened.client;
            let snapshot = client.snapshot().await.unwrap();
            assert_eq!(snapshot.status, Status::Held(turn));
            assert_eq!(history(&snapshot), history(&held));
            assert_eq!(operations(client), 4);
            let recovered = client.view.borrow().turn.ledger.clone();
            let recovered_ledger = serde_json::to_value(&recovered).unwrap();
            for key in ["calls", "pages", "refs", "reserved_lane"] {
                assert_eq!(recovered_ledger[key], saved_ledger[key], "{key}");
            }
            // One search revalidation and both file loads were spent on resume.
            assert_eq!(
                remaining(&saved_ledger) - remaining(&recovered_ledger),
                tree + bytes[0] + bytes[1]
            );
            assert_eq!(client.view.borrow().turn.guest.as_ref(), Some(&guest));
            assert!(
                client.view.borrow().turn.exchanges().unwrap()[0]
                    .results
                    .is_empty()
            );
            assert!(reads.try_recv().is_err());
            reopened.shutdown().await.unwrap();

            let reopened = open(busy_dir.path(), true, Some(MIXED)).await;
            assert_eq!(reopened.client.snapshot().await.unwrap(), snapshot);
            assert_eq!(reopened.client.view.borrow().turn.ledger, recovered);
            assert_eq!(
                reopened.client.view.borrow().turn.guest.as_ref(),
                Some(&guest)
            );
            assert!(reads.try_recv().is_err());
            reopened.shutdown().await.unwrap();
        });
}

#[tokio::test]
async fn shutdown_preserves_a_direct_read_debit_before_its_receipt() {
    if env::var_os("KAJI_DIRECT_READ_CHILD").is_none() {
        let status = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "driver::guest_tests::shutdown_preserves_a_direct_read_debit_before_its_receipt",
                "--nocapture",
            ])
            .env_clear()
            .env("KAJI_DIRECT_READ_CHILD", "1")
            .env("KAJI_ACTIVE_PAIR", "loaded")
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let (sender, mut reads) = tokio::sync::mpsc::unbounded_channel();
    ACTIVE_READS.set(sender).unwrap();
    let dir = fixture();
    let root = dir.path();
    let session = open(root, false, None).await;
    let id = session.id();
    let client = session.client.clone();
    let turn = client
        .submit(CommandId(1), ask(false))
        .await
        .unwrap()
        .turn
        .unwrap();
    let active = paused_reads(&mut reads, &["tests/cli.rs"]).await;
    let before = client.snapshot().await.unwrap();
    assert_eq!(before.status, Status::Running(turn));
    assert_eq!(evidence(&client).len(), 1);
    let costs = client.view.borrow().turn.ledger.costs();
    assert_eq!(costs.0, 1);
    assert!(costs.1 > 0);
    let file_bytes =
        usize::try_from(fs::metadata(root.join("repo/tests/cli.rs")).unwrap().len()).unwrap();

    let done = tokio::spawn(session.shutdown());
    tokio::time::timeout(Duration::from_secs(5), client.commands.closed())
        .await
        .unwrap();
    assert!(matches!(
        try_open(root, false, None).await,
        Err(Error::Busy)
    ));
    release_reads(active);
    tokio::time::timeout(Duration::from_secs(5), done)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let held = client.snapshot().await.unwrap();
    assert_eq!(held.status, Status::Held(turn));
    assert_eq!(evidence(&client).len(), 1);
    assert_eq!(held.recent.last().unwrap().change, Change::Stopped);
    let expected = (costs.0 + 1, costs.1 + file_bytes);
    assert_eq!(client.view.borrow().turn.ledger.costs(), expected);
    let verified = Session::verify(root.join("direct"), id).await.unwrap();
    assert_eq!(
        (verified.revision, verified.cursor),
        (held.revision, held.cursor.clone())
    );

    let reopened = open(root, false, None).await;
    assert_eq!(reopened.id(), id);
    assert_eq!(reopened.client.snapshot().await.unwrap(), held);
    assert_eq!(reopened.client.view.borrow().turn.ledger.costs(), expected);
    assert!(reads.try_recv().is_err());
    let client = &reopened.client;
    let resume = Command::Resume {
        turn,
        expected: held.revision,
    };
    let receipt = client.submit(CommandId(2), resume.clone()).await.unwrap();
    let retry = paused_reads(&mut reads, &["tests/cli.rs"]).await;
    assert_eq!(client.submit(CommandId(2), resume).await.unwrap(), receipt);
    release_reads(retry);
    assert!(matches!(terminal(client).await, Change::Answer { cites, .. } if cites.len() == 1));
    let final_ledger = client.view.borrow().turn.ledger.clone();
    assert_eq!(final_ledger.costs().0, expected.0 + 1);
    assert!(final_ledger.costs().1 >= expected.1 + file_bytes);
    assert_eq!(evidence(client).len(), 2);
    assert!(reads.try_recv().is_err());
    reopened.shutdown().await.unwrap();
    let reopened = open(root, false, None).await;
    assert_eq!(reopened.client.view.borrow().turn.ledger, final_ledger);
    assert_eq!(
        reopened.client.snapshot().await.unwrap().status,
        Status::Finished(turn)
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn owner_stop_retries_only_interrupted_reads_on_explicit_resume() {
    let Ok(stage) = env::var("KAJI_ACTIVE_PAIR") else {
        let test =
            "driver::guest_tests::owner_stop_retries_only_interrupted_reads_on_explicit_resume";
        for point in ["entered", "loaded"] {
            let status = std::process::Command::new(env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture"])
                .env("KAJI_ACTIVE_PAIR", point)
                .status()
                .unwrap();
            assert!(status.success(), "{point}");
        }
        return;
    };
    let (sender, mut reads) = tokio::sync::mpsc::unbounded_channel();
    ACTIVE_READS.set(sender).unwrap();
    let paths = ["src/main.rs", "tests/cli.rs"];
    let remaining = |ledger: &Ledger| {
        serde_json::to_value(ledger).unwrap()["remaining"]
            .as_u64()
            .unwrap()
    };
    for (first, shutdown, shutdown_again) in [None, Some(0), Some(1)]
        .into_iter()
        .flat_map(|first| [(first, false, false), (first, true, false)])
        .chain([(Some(0), true, true), (Some(1), true, true)])
    {
        let dir = fixture();
        let root = dir.path();
        let session = open(root, true, Some(MIXED)).await;
        let observer = session.client.clone();
        let client = &observer;
        let turn = client
            .submit(CommandId(1), ask(true))
            .await
            .unwrap()
            .turn
            .unwrap();
        let mut active = paused_reads(&mut reads, &paths).await;
        let mut pending = paths.to_vec();
        let mut receipts = vec![0, 1];
        if let Some(index) = first {
            pending.remove(index);
            receipts.push(2 + index as u32);
            let (sender, exited) = tokio::sync::oneshot::channel();
            active.remove(index).release.send(Some(sender)).unwrap();
            tokio::time::timeout(Duration::from_secs(10), exited)
                .await
                .unwrap()
                .unwrap_err();
        }
        let held = if shutdown {
            let done = tokio::spawn(session.shutdown());
            tokio::time::timeout(Duration::from_secs(5), client.commands.closed())
                .await
                .unwrap();
            release_reads(active);
            tokio::time::timeout(Duration::from_secs(5), done)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            client.snapshot().await.unwrap()
        } else {
            let held = stop_paused_worker(client, turn, 2, || release_reads(active)).await;
            session.shutdown().await.unwrap();
            held
        };
        assert_eq!(held.status, Status::Held(turn));
        assert_eq!(history(&held), (vec![1, 2, 4], receipts));
        assert_eq!(operations(client), 4);
        assert_eq!(client.view.borrow().turn.attempts, 1);
        let saved = client.view.borrow().turn.ledger.clone();
        assert!(saved.has_reservation());
        let bytes = paths.map(|path| fs::metadata(root.join("repo").join(path)).unwrap().len());
        let tree = bytes[0] + bytes[1];
        let completed = first.map_or(0, |index| bytes[index]);
        // Two searches and four revalidation scans precede the pair.
        let charged = if stage == "loaded" { tree } else { completed };
        assert_eq!(
            remaining(&Ledger::default()) - remaining(&saved),
            6 * tree + charged
        );

        let session = open(root, true, Some(MIXED)).await;
        let id = session.id();
        let observer = session.client.clone();
        let client = &observer;
        assert_eq!(client.snapshot().await.unwrap(), held);
        assert_eq!(client.view.borrow().turn.ledger, saved);
        let resume = |expected| Command::Resume { turn, expected };
        assert!(reads.try_recv().is_err());
        client
            .submit(CommandId(4), resume(held.revision))
            .await
            .unwrap();
        let active = paused_reads(&mut reads, &pending).await;
        let (session, stopped) = if shutdown_again {
            let done = tokio::spawn(session.shutdown());
            tokio::time::timeout(Duration::from_secs(5), client.commands.closed())
                .await
                .unwrap();
            release_reads(active);
            tokio::time::timeout(Duration::from_secs(5), done)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let stopped = client.snapshot().await.unwrap();
            let state = root.join("guest");
            let (_, rows) = crate::journal::sqlite::Store::view(&state, None, Some(id)).unwrap();
            let last: serde_json::Value = serde_json::from_slice(rows.last().unwrap()).unwrap();
            let (calls, bytes) = client.view.borrow().turn.ledger.costs();
            assert_eq!(calls, saved.costs().0);
            assert!(bytes > saved.costs().1);
            assert_eq!(
                last["mutation"],
                json!({"HoldGuest":{"calls":calls,"bytes":bytes}})
            );
            let verified = Session::verify(state, id).await.unwrap();
            assert_eq!(verified.revision, stopped.revision);
            assert_eq!(verified.cursor, stopped.cursor);
            assert_eq!(verified.commands, 2);
            let reopened = open(root, true, Some(MIXED)).await;
            assert_eq!(reopened.id(), id);
            assert_eq!(reopened.client.snapshot().await.unwrap(), stopped);
            (reopened, stopped)
        } else {
            let stopped = stop_paused_worker(client, turn, 5, || release_reads(active)).await;
            (session, stopped)
        };
        let client = &session.client;
        assert_eq!(history(&stopped), history(&held));
        assert_eq!(operations(client), 4);
        let again = client.view.borrow().turn.ledger.clone();
        assert!(again.has_reservation());
        assert_eq!(remaining(&saved) - remaining(&again), tree + charged);

        client
            .submit(CommandId(7), resume(stopped.revision))
            .await
            .unwrap();
        release_reads(paused_reads(&mut reads, &pending).await);
        let answer = terminal(client).await;
        assert!(matches!(answer, Change::Answer { .. }), "{answer:?}");
        let done = client.snapshot().await.unwrap();
        let (calls, mut settled) = history(&done);
        settled.sort_unstable();
        assert_eq!((calls, settled), (vec![1, 2, 4], vec![0, 1, 2, 3]));
        assert_eq!(operations(client), 4);
        let state = client.view.borrow().turn.clone();
        assert_eq!(state.attempts, 2);
        assert!(!state.ledger.has_reservation());
        // Revalidate, finish only pending reads, then check all evidence twice.
        assert_eq!(remaining(&again) - remaining(&state.ledger), 6 * tree);
        let pages: Vec<_> = state.pages().collect();
        assert_eq!(pages.len(), 4);
        let exchanges = state.exchanges().unwrap();
        let result: serde_json::Value = serde_json::from_str(&exchanges[0].results[0].1).unwrap();
        for lane in 0..2 {
            assert_eq!(pages[2 + lane].items[0].path, paths[lane]);
            assert_eq!(
                result["Ok"][lane]["text"],
                pages[2 + lane].text.as_deref().unwrap()
            );
        }
        session.shutdown().await.unwrap();
        assert!(reads.try_recv().is_err());
    }
}

#[tokio::test]
async fn stop_after_one_join_receipt_preserves_it_and_only_repeats_the_missing_read() {
    if env::var_os("KAJI_PARTIAL_ROOT").is_none() {
        for first in [0, 1] {
            let dir = fixture();
            let status = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "driver::guest_tests::stop_after_one_join_receipt_preserves_it_and_only_repeats_the_missing_read",
                    "--nocapture",
                ])
                .env("KAJI_PARTIAL_ROOT", dir.path())
                .env("KAJI_READ_TRACE", dir.path().join("reads"))
                .env("KAJI_GUEST_FIRST", first.to_string())
                .status()
                .unwrap();
            assert!(status.success(), "first={first}");
        }
        return;
    }
    let root = std::path::PathBuf::from(env::var_os("KAJI_PARTIAL_ROOT").unwrap());
    let first: usize = env::var("KAJI_GUEST_FIRST").unwrap().parse().unwrap();
    let paths = ["src/main.rs", "tests/cli.rs"];
    let trace_path = root.join("reads");
    let status = child(&root, true, first as u32)
        .env("KAJI_TEST_CUT", "after-9")
        .env("KAJI_READ_TRACE", &trace_path)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(71));
    let trace = || fs::read_to_string(&trace_path).unwrap();
    let initial_trace = trace();
    let mut initial_reads: Vec<_> = initial_trace.lines().collect();
    initial_reads.sort_unstable();
    assert_eq!(initial_reads, paths);

    let (release, receiver) = std::sync::mpsc::channel();
    let gate = PARTIAL_JOIN.get_or_init(|| PartialJoinGate {
        ready: tokio::sync::Notify::new(),
        release: std::sync::Mutex::new(receiver),
    });
    let session = open(&root, true, Some(MIXED)).await;
    let client = &session.client;
    let checkpoint = client.snapshot().await.unwrap();
    let Status::Held(turn) = checkpoint.status else {
        panic!("expected one committed join receipt")
    };
    assert_eq!(
        history(&checkpoint),
        (vec![1, 2, 4], vec![0, 1, 2 + first as u32])
    );
    assert_eq!(operations(client), 4);
    let ledger = || serde_json::to_value(&client.view.borrow().turn.ledger).unwrap();
    let before = ledger();
    let file_bytes = paths.map(|path| fs::metadata(root.join("repo").join(path)).unwrap().len());
    let allowance = serde_json::to_value(Ledger::default()).unwrap()["remaining"]
        .as_u64()
        .unwrap();
    assert_eq!(
        allowance - before["remaining"].as_u64().unwrap(),
        7 * (file_bytes[0] + file_bytes[1])
    );
    assert_eq!(before["pages"].as_array().unwrap().len(), 3);
    assert!(client.view.borrow().turn.ledger.has_reservation());

    client
        .submit(
            CommandId(2),
            Command::Resume {
                turn,
                expected: checkpoint.revision,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), gate.ready.notified())
        .await
        .unwrap();
    let stopped = stop_paused_worker(client, turn, 3, || release.send(()).unwrap()).await;
    assert_eq!(history(&stopped), history(&checkpoint));
    let stopped_ledger = ledger();
    for key in ["calls", "pages", "refs", "reserved_lane"] {
        assert_eq!(stopped_ledger[key], before[key]);
    }
    assert_eq!(
        before["remaining"].as_u64().unwrap() - stopped_ledger["remaining"].as_u64().unwrap(),
        file_bytes[0] + file_bytes[1] + file_bytes[first]
    );
    assert_eq!(operations(client), 4);
    assert!(client.view.borrow().turn.ledger.has_reservation());
    assert_eq!(trace(), initial_trace);
    session.shutdown().await.unwrap();

    let session = open(&root, true, Some(MIXED)).await;
    let client = &session.client;
    assert_eq!(client.snapshot().await.unwrap(), stopped);
    client
        .submit(
            CommandId(5),
            Command::Resume {
                turn,
                expected: stopped.revision,
            },
        )
        .await
        .unwrap();
    let answer = terminal(client).await;
    assert!(matches!(answer, Change::Answer { .. }), "{answer:?}");
    assert_eq!(operations(client), 4);
    assert!(!client.view.borrow().turn.ledger.has_reservation());
    let reads = trace();
    let reads: Vec<_> = reads.lines().collect();
    assert_eq!(reads.len(), 3);
    assert_eq!(reads[2], paths[1 - first]);
    let done = client.snapshot().await.unwrap();
    assert_eq!(
        history(&done),
        (
            vec![1, 2, 4],
            vec![0, 1, 2 + first as u32, 3 - first as u32]
        )
    );
    let turn = client.view.borrow().turn.clone();
    let pages: Vec<_> = turn.pages().collect();
    assert_eq!(pages.len(), 4);
    let settled_page = pages[2 + first];
    assert_eq!(settled_page.items[0].path, paths[first]);
    let digest = blake3::hash(&serde_json::to_vec(settled_page).unwrap());
    assert_eq!(before["pages"][2], json!(digest.as_bytes()));
    let completed = serde_json::to_value(&turn.ledger).unwrap();
    assert_eq!(completed["pages"][2], before["pages"][2]);
    assert_eq!(completed["pages"].as_array().unwrap().len(), 4);
    assert_eq!(
        stopped_ledger["remaining"].as_u64().unwrap() - completed["remaining"].as_u64().unwrap(),
        6 * (file_bytes[0] + file_bytes[1])
    );
    let exchanges = turn.exchanges().unwrap();
    let result: serde_json::Value = serde_json::from_str(&exchanges[0].results[0].1).unwrap();
    for lane in 0..2 {
        assert_eq!(pages[2 + lane].items[0].path, paths[lane]);
        assert_eq!(
            result["Ok"][lane]["text"],
            pages[2 + lane].text.as_deref().unwrap()
        );
    }
    session.shutdown().await.unwrap();
}
