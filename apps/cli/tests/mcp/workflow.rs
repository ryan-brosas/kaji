use super::*;
use kaji_runtime::review::{self, Action, Outcome};
use std::{
    io::{ErrorKind, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    time::{Duration, Instant},
};

fn fill_socket(writer: &mut UnixStream) -> usize {
    writer.set_nonblocking(true).unwrap();
    let mut bytes = 0;
    loop {
        match writer.write(&[0; 8192]) {
            Ok(n) if n > 0 => bytes += n,
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            other => panic!("unexpected write {other:?}"),
        }
    }
    writer.set_nonblocking(false).unwrap();
    bytes
}

// Fill the child's stdout socket after negotiation. Observe the commit
// independently, kill the blocked adapter, and verify no reply escaped.
pub(super) fn kill_before_reply(
    mut cmd: Command,
    name: &str,
    arguments: Value,
    state: &Path,
    committed: impl Fn() -> bool,
) {
    // A journal reader takes a shared directory lease. Poll the checkpoint
    // without that lease so the test cannot deny the adapter's writer lock.
    let db = state.join("state.sqlite3");
    let before = fs::read(&db).unwrap();
    let (mut writer, reader) = UnixStream::pair().unwrap();
    let out = OwnedFd::from(writer.try_clone().unwrap());
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::from(out))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(cmd);
    let mut reader = BufReader::new(reader);
    let input = child.stdin.as_mut().unwrap();
    let hello = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","clientInfo":{"name":"test","version":"1"},"capabilities":{}}});
    writeln!(input, "{hello}").unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(serde_json::from_str::<Value>(&line).unwrap()["result"].is_object());
    let bytes = fill_socket(&mut writer);
    drop(writer);
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    writeln!(input,"{}",json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":arguments}})).unwrap();
    kill_blocked(child, reader, bytes, || {
        fs::read(&db).unwrap() != before && committed()
    });
}

fn kill_blocked(
    mut child: Child,
    mut reader: impl Read,
    bytes: usize,
    committed: impl Fn() -> bool,
) {
    let until = Instant::now() + Duration::from_secs(5);
    let observed = loop {
        if committed() {
            break true;
        }
        if Instant::now() >= until {
            break false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(observed, "no commit before the reply deadline");
    let mut pending = Vec::new();
    reader.read_to_end(&mut pending).unwrap();
    assert_eq!(pending.len(), bytes);
    assert!(pending.iter().all(|b| *b == 0));
}

struct Fixture {
    home: TempDir,
    dir: PathBuf,
    digest: String,
}

impl Fixture {
    fn new() -> Self {
        let home = fixture();
        let dir = home.path().join("state");
        let repo = home.path().join("repo");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("one"), "target UNGRANTED").unwrap();
        fs::write(repo.join("two"), "second").unwrap();
        let ready = review::start(
            &dir,
            &repo,
            home.path(),
            "review",
            vec!["one".into(), "two".into()],
        )
        .unwrap();
        Self {
            home,
            dir,
            digest: ready.digest,
        }
    }
    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kaji"));
        c.env_clear()
            .args(["mcp", "review"])
            .arg(&self.dir)
            .arg(&self.digest)
            .args(["--until", &deadline().to_string()]);
        c
    }
    fn queue_client(&self) -> Client {
        let mut c = Client::start(self.command().arg("--queue"));
        c.ready();
        c
    }
    fn client(&self) -> Client {
        let mut c = Client::start(&mut self.command());
        c.ready();
        c
    }
}

#[test]
fn workflow_recovers_one_private_report_after_kill_before_reply() {
    let f = Fixture::new();
    let mut c = f.client();
    let list = c.request("tools/list", json!({}));
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["workflow_start", "workflow_get", "receipt_get"]);
    assert_eq!(call(&mut c, "workflow_get", json!({}))["state"], "ready");
    assert_eq!(call(&mut c, "receipt_get", json!({}))["state"], "absent");
    for (name, args) in [
        ("workflow_start", json!({"template":"other"})),
        ("workflow_get", json!({"id":"guess"})),
        ("receipt_get", json!({"request_key":f.digest})),
        ("workflow_cancel", json!({})),
    ] {
        let reply = c.request("tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(reply["error"]["code"], -32602);
    }
    kill_before_reply(f.command(), "workflow_start", json!({}), &f.dir, || {
        review::show(&f.dir).is_ok_and(|r| matches!(r.view.outcome, Outcome::Reported { .. }))
    });
    fs::remove_file(f.home.path().join("review.kaji")).unwrap();
    let mut resumed = f.client();
    let receipt = call(&mut resumed, "receipt_get", json!({}));
    let report = review::show(&f.dir).unwrap();
    assert_eq!(
        receipt,
        json!({"id":report.view.session,"state":"committed","revision":2})
    );
    assert_eq!(call(&mut resumed, "workflow_start", json!({})), receipt);
    assert_eq!(call(&mut c, "workflow_start", json!({})), receipt);
    let status = call(&mut resumed, "workflow_get", json!({}));
    assert_eq!(status["state"], "reported");
    assert_eq!(status["ok"], true);
    assert!(status.get("result").is_none());
    assert!(
        serde_json::to_string(&report)
            .unwrap()
            .contains("UNGRANTED")
    );
    assert_eq!(review::history(&f.dir).unwrap().len(), 2);
    resumed.close();
    c.close();
}

#[test]
fn workflow_recovers_a_queued_request_and_its_operator_report() {
    let f = Fixture::new();
    let mut command = f.command();
    command.arg("--queue");
    kill_before_reply(command, "workflow_start", json!({}), &f.dir, || {
        review::show(&f.dir).is_ok_and(
            |r| matches!(&r.view.outcome, Outcome::Queued { request } if request == &f.digest),
        )
    });
    let queued = review::show(&f.dir).unwrap();
    let pending = json!({"id":queued.view.session,"revision":2,"state":"queued"});
    assert_eq!(queued.view.revision, 2);
    assert!(matches!(&queued.view.outcome, Outcome::Queued { request } if request == &f.digest));
    assert_ne!(queued.digest, f.digest);

    let mut resumed = f.queue_client();
    for tool in ["workflow_start", "workflow_get", "receipt_get"] {
        assert_eq!(call(&mut resumed, tool, json!({})), pending);
    }
    let wire = resumed.request("tools/call", json!({"name":"receipt_get","arguments":{}}));
    for digest in [&f.digest, &queued.digest] {
        assert!(!wire.to_string().contains(digest));
    }
    assert_eq!(review::history(&f.dir).unwrap().len(), 2);
    resumed.close();

    let report = review::decide(&f.dir, &queued.digest, Action::Run).unwrap();
    assert_eq!(report.view.session, queued.view.session);
    assert_eq!(report.view.revision, 3);
    assert!(matches!(
        &report.view.outcome,
        Outcome::Reported {
            result: Ok(_),
            calls: 2,
            ..
        }
    ));
    fs::remove_file(f.home.path().join("review.kaji")).unwrap();
    fs::remove_file(f.home.path().join("repo/one")).unwrap();
    let mut recovered = f.queue_client();
    let committed = json!({"id":queued.view.session,"revision":3,"state":"committed"});
    for tool in ["workflow_start", "receipt_get"] {
        assert_eq!(call(&mut recovered, tool, json!({})), committed);
    }
    let wire = recovered.request("tools/call", json!({"name":"workflow_get","arguments":{}}));
    for digest in [&f.digest, &queued.digest] {
        assert!(!wire.to_string().contains(digest));
    }
    let status = &wire["result"]["structuredContent"];
    assert_eq!(status["id"], queued.view.session);
    assert_eq!(status["revision"], 3);
    assert_eq!(status["state"], "reported");
    assert_eq!(status["ok"], true);
    assert_eq!(status["calls"], 2);
    assert!(status.get("result").is_none());
    assert_eq!(review::history(&f.dir).unwrap().len(), 3);
    recovered.close();
}

#[test]
fn checked_queue_recovers_its_checkpoint_and_private_report() {
    const CHECK: &str = r#"{ let hits = kaji.grep_all("target").await?; Ok(0 < hits.len()) }"#;
    const INPUT: &str = "target UNGRANTED";
    let home = fixture();
    let dir = home.path().join("state");
    let repo = home.path().join("repo");
    let catalog = home.path().join("catalog");
    let away = home.path().join("away");
    fs::create_dir(&catalog).unwrap();
    fs::write(catalog.join("review.kaji"), SOURCE).unwrap();
    fs::create_dir(&repo).unwrap();
    fs::write(repo.join("one"), INPUT).unwrap();
    fs::write(catalog.join("check.kaji"), CHECK).unwrap();
    let ready = review::start_checked(&dir, &repo, &catalog, "check", "review", vec!["one".into()])
        .unwrap();
    let f = Fixture {
        home,
        dir,
        digest: ready.digest,
    };
    let denied = f.command().output().unwrap();
    assert!(!denied.status.success() && denied.stdout.is_empty());

    let mut command = f.command();
    command.arg("--queue");
    kill_before_reply(command, "workflow_start", json!({}), &f.dir, || {
        review::show(&f.dir).is_ok_and(
            |r| matches!(&r.view.outcome, Outcome::Queued { request } if request == &f.digest),
        )
    });
    let queued = review::show(&f.dir).unwrap();
    assert_eq!(queued.view.revision, 2);
    let checkpoint = review::decide(&f.dir, &queued.digest, Action::Check).unwrap();
    assert_eq!(checkpoint.view.revision, 3);
    assert!(
        matches!(&checkpoint.view.outcome, Outcome::Queued { request } if request == &f.digest)
    );
    // Temporarily hide the catalog without modifying either program.
    fs::rename(&catalog, &away).unwrap();
    let retry = review::decide(&f.dir, &queued.digest, Action::Check).unwrap();
    assert_eq!(
        serde_json::to_value(&retry).unwrap(),
        serde_json::to_value(&checkpoint).unwrap()
    );
    fs::rename(&away, &catalog).unwrap();

    let mut resumed = f.queue_client();
    let pending = json!({"id":queued.view.session,"revision":3,"state":"queued"});
    let public = |client: &mut Client, tool: &str| {
        let wire = client.request("tools/call", json!({"name":tool,"arguments":{}}));
        for private in [
            f.digest.as_str(),
            queued.digest.as_str(),
            checkpoint.digest.as_str(),
            "UNGRANTED",
        ] {
            assert!(!wire.to_string().contains(private));
        }
        wire["result"]["structuredContent"].clone()
    };
    for tool in ["workflow_start", "workflow_get", "receipt_get"] {
        assert_eq!(public(&mut resumed, tool), pending);
    }
    assert_eq!(review::history(&f.dir).unwrap().len(), 3);
    resumed.close();

    let report = review::watch(&f.dir, &f.digest, deadline()).unwrap();
    assert_eq!(report.view.revision, 4);
    let check = checkpoint.view.passed.as_ref().unwrap();
    assert_eq!(check.calls, 1);
    let review_bytes = kaji_runtime::program::run(&repo, vec!["one".into()], SOURCE)
        .unwrap()
        .bytes_read;
    let total = check.bytes_read + review_bytes;
    assert!(total > review_bytes);
    assert!(matches!(&report.view.outcome, Outcome::Reported {
        request, queued_by: Some(by), result: Ok(_), calls: 3, bytes_read, ..
    } if request == &checkpoint.digest && by == &f.digest && *bytes_read == total));
    let report = serde_json::to_value(report).unwrap();
    assert!(report.to_string().contains("UNGRANTED"));
    fs::remove_file(catalog.join("review.kaji")).unwrap();
    fs::remove_file(repo.join("one")).unwrap();
    assert_eq!(
        serde_json::to_value(review::watch(&f.dir, &f.digest, deadline()).unwrap()).unwrap(),
        report
    );

    let mut recovered = f.queue_client();
    let committed = json!({"id":queued.view.session,"revision":4,"state":"committed"});
    for tool in ["workflow_start", "receipt_get"] {
        assert_eq!(public(&mut recovered, tool), committed);
    }
    assert_eq!(
        public(&mut recovered, "workflow_get"),
        json!({"id":queued.view.session,"revision":4,"state":"reported","ok":true,
            "calls":3,"bytes_read":total})
    );
    assert_eq!(review::history(&f.dir).unwrap().len(), 4);
    recovered.close();
}

#[test]
fn operator_watch_recovers_a_queued_report_after_kill_before_reply() {
    let f = Fixture::new();
    let mut client = f.queue_client();
    let pending = call(&mut client, "workflow_start", json!({}));
    client.close();
    let queued = review::show(&f.dir).unwrap();
    assert_eq!(
        pending,
        json!({"id":queued.view.session,"revision":2,"state":"queued"})
    );
    assert!(matches!(&queued.view.outcome, Outcome::Queued { request } if request == &f.digest));

    let until = deadline().to_string();
    let operator = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
        command
            .env_clear()
            .args(["review", "watch"])
            .arg(&f.dir)
            .arg(&f.digest)
            .args(["--until", &until]);
        command
    };
    let (mut writer, reader) = UnixStream::pair().unwrap();
    let bytes = fill_socket(&mut writer);
    let db = f.dir.join("state.sqlite3");
    let before = fs::read(&db).unwrap();
    let watcher = operator()
        .stdout(Stdio::from(OwnedFd::from(writer)))
        .spawn()
        .unwrap();
    kill_blocked(watcher, reader, bytes, || {
        fs::read(&db).unwrap() != before
            && review::show(&f.dir)
                .is_ok_and(|r| matches!(r.view.outcome, Outcome::Reported { .. }))
    });
    let report = review::show(&f.dir).unwrap();
    assert_eq!(report.view.session, queued.view.session);
    assert_eq!(report.view.revision, 3);
    assert!(matches!(&report.view.outcome, Outcome::Reported {
        request, queued_by: Some(by), result: Ok(_), calls: 2, ..
    } if request == &queued.digest && by == &f.digest));
    let report = serde_json::to_value(report).unwrap();
    assert!(report.to_string().contains("UNGRANTED"));
    fs::remove_file(f.home.path().join("repo/one")).unwrap();

    let retry = operator().output().unwrap();
    assert!(retry.status.success(), "{retry:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&retry.stdout).unwrap(),
        report
    );
    let mut client = f.queue_client();
    let wire = client.request("tools/call", json!({"name":"receipt_get","arguments":{}}));
    let resumed = call(&mut client, "workflow_start", json!({}));
    client.close();
    let receipt = json!({"id":queued.view.session,"revision":3,"state":"committed"});
    assert_eq!(wire["result"]["structuredContent"], receipt);
    assert_eq!(resumed, receipt);
    for private in [f.digest.as_str(), queued.digest.as_str(), "UNGRANTED"] {
        assert!(!wire.to_string().contains(private));
    }
    assert_eq!(review::history(&f.dir).unwrap().len(), 3);
}

#[test]
fn operator_watch_all_advances_another_queue_and_recovers_after_interruption() {
    let first = Fixture::new();
    let second = Fixture::new();
    let queue = |fixture: &Fixture| {
        let mut client = fixture.queue_client();
        let pending = call(&mut client, "workflow_start", json!({}));
        client.close();
        let queued = review::show(&fixture.dir).unwrap();
        assert_eq!(
            pending,
            json!({"id":queued.view.session,"revision":2,"state":"queued"})
        );
        assert!(
            matches!(&queued.view.outcome, Outcome::Queued { request } if request == &fixture.digest)
        );
        queued
    };
    let queued_second = queue(&second);

    let operator = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
        command
            .env_clear()
            .args(["review", "watch-all"])
            .arg(&first.dir)
            .arg(&first.digest)
            .arg(&second.dir)
            .arg(&second.digest)
            .args(["--until", &deadline().to_string()]);
        command
    };
    let (mut writer, reader) = UnixStream::pair().unwrap();
    let bytes = fill_socket(&mut writer);
    let db = second.dir.join("state.sqlite3");
    let before = fs::read(&db).unwrap();
    let watcher = operator()
        .stdout(Stdio::from(OwnedFd::from(writer)))
        .spawn()
        .unwrap();
    kill_blocked(watcher, reader, bytes, || {
        fs::read(&db).unwrap() != before
            && review::show(&second.dir)
                .is_ok_and(|r| matches!(r.view.outcome, Outcome::Reported { .. }))
    });

    let idle = review::show(&first.dir).unwrap();
    assert_eq!(idle.digest, first.digest);
    assert_eq!(idle.view.revision, 1);
    assert!(matches!(idle.view.outcome, Outcome::Ready));
    assert_eq!(review::history(&first.dir).unwrap().len(), 1);
    let committed = serde_json::to_value(review::show(&second.dir).unwrap()).unwrap();
    fs::remove_file(second.home.path().join("review.kaji")).unwrap();
    fs::remove_file(second.home.path().join("repo/one")).unwrap();

    let queued_first = queue(&first);
    let mut retry = operator()
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while retry.try_wait().unwrap().is_none() {
        if Instant::now() >= until {
            retry.kill().unwrap();
            panic!("watch-all did not finish: {:?}", retry.wait_with_output());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = retry.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    assert!(stdout.ends_with('\n'));
    let lines: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        serde_json::to_value(review::show(&second.dir).unwrap()).unwrap(),
        committed
    );
    for (fixture, queued) in [(&first, &queued_first), (&second, &queued_second)] {
        let report = review::show(&fixture.dir).unwrap();
        assert_eq!(report.view.revision, 3);
        assert!(matches!(&report.view.outcome, Outcome::Reported {
            request, queued_by: Some(by), result: Ok(_), calls: 2, ..
        } if request == &queued.digest && by == &fixture.digest));
        let report = serde_json::to_value(report).unwrap();
        assert!(report.to_string().contains("UNGRANTED"));
        assert_eq!(lines.iter().filter(|line| *line == &report).count(), 1);
        assert_eq!(review::history(&fixture.dir).unwrap().len(), 3);
    }
}

#[test]
fn workflow_rechecks_assignment_and_program_before_admission() {
    for change in ["cancel", "steer", "replace", "input"] {
        let f = Fixture::new();
        let clients = [f.client(), f.queue_client()];
        match change {
            "cancel" => {
                review::decide(&f.dir, &f.digest, Action::Cancel).unwrap();
            }
            "steer" => {
                review::decide(&f.dir, &f.digest, Action::Narrow(vec!["two".into()])).unwrap();
            }
            "replace" => fs::write(f.home.path().join("review.kaji"), "{ Ok(1) }").unwrap(),
            _ => fs::write(f.home.path().join("repo/one"), "changed").unwrap(),
        }
        for mut c in clients {
            assert_eq!(
                call(&mut c, "workflow_start", json!({}))["error"],
                "scope_revoked",
                "{change}"
            );
            assert_eq!(
                c.request("tools/list", json!({}))["result"]["tools"],
                json!([])
            );
            c.close();
        }
        assert!(!matches!(
            review::show(&f.dir).unwrap().view.outcome,
            Outcome::Reported { .. } | Outcome::Queued { .. }
        ));
    }
}

#[test]
fn a_second_review_cannot_recover_the_first_receipt() {
    let a = Fixture::new();
    let mut c = a.client();
    assert_eq!(
        call(&mut c, "workflow_start", json!({}))["state"],
        "committed"
    );
    let mut b = Fixture::new();
    b.digest = a.digest;
    let out = b.command().output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    assert_eq!(review::history(&b.dir).unwrap().len(), 1);
    c.close();
}

#[test]
fn concurrent_review_starts_share_one_report_and_reject_expired_grants() {
    let f = Fixture::new();
    for until in [0, deadline() + 3600] {
        assert!(review::RunGrant::open(&f.dir, &f.digest, until).is_err());
    }
    let mut a = f.client();
    let mut b = f.client();
    let start =
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"workflow_start"}});
    a.send(&format!("{start}\n"));
    b.send(&format!("{start}\n"));
    let replies = [a.read(), b.read()];
    let committed = |v: &Value| v["result"]["structuredContent"]["state"] == "committed";
    assert!(replies.iter().any(committed), "{replies:?}");
    for reply in replies {
        assert!(
            committed(&reply) || reply["result"]["structuredContent"]["error"] == "outcome_unknown",
            "{reply}"
        );
    }
    for mut c in [a, b] {
        assert_eq!(call(&mut c, "workflow_start", json!({}))["revision"], 2);
        c.close();
    }
    let history = review::history(&f.dir).unwrap();
    assert_eq!(history.len(), 2);
    assert!(review::RunGrant::open(&f.dir, &history[1].digest, deadline()).is_err());
}

#[test]
fn concurrent_queue_requests_admit_one_review_without_running_it() {
    let f = Fixture::new();
    let mut a = f.queue_client();
    let mut b = f.queue_client();
    let start =
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"workflow_start"}});
    a.send(&format!("{start}\n"));
    b.send(&format!("{start}\n"));
    let replies = [a.read(), b.read()];
    let queued = |v: &Value| v["result"]["structuredContent"]["state"] == "queued";
    assert!(replies.iter().any(queued), "{replies:?}");
    for reply in replies {
        assert!(
            queued(&reply) || reply["result"]["structuredContent"]["error"] == "outcome_unknown",
            "{reply}"
        );
    }
    for mut c in [a, b] {
        let retry = call(&mut c, "workflow_start", json!({}));
        assert_eq!(retry["state"], "queued");
        assert_eq!(retry["revision"], 2);
        c.close();
    }
    let history = review::history(&f.dir).unwrap();
    assert_eq!(history.len(), 2);
    assert!(matches!(history[1].view.outcome, Outcome::Queued { .. }));
}
