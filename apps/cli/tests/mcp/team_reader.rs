use super::*;
use kaji_runtime::fix::team;
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

struct Board {
    home: TempDir,
    dir: PathBuf,
}

impl Board {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("board");
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let graph = json!({"id":"init","lead":"lee","peers":["ada","bob"],"attempts":4,
            "tasks":[{"id":"UNGRANTED","requires":[]},{"id":"patch","requires":["UNGRANTED"]}]});
        let id = team::create(&dir, serde_json::from_value(graph).unwrap())
            .unwrap()
            .board;
        for member in ["ada", "bob"] {
            let root = home.path().join(member);
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            let path = home.path().join(format!("{member}.json"));
            fs::write(
                &path,
                json!({"dir":dir,"board":id,"member":member,"fix_root":root}).to_string(),
            )
            .unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        Self { home, dir }
    }
    fn send(&self, action: Value) {
        self.send_as("lee", action);
    }
    fn send_as(&self, actor: &str, action: Value) {
        let b = team::show(&self.dir).unwrap();
        let req = json!({"id":format!("op-{}",b.revision),"actor":actor,"board":b.board,
            "expected":b.revision,"action":action});
        team::send(&self.dir, serde_json::from_value(req).unwrap()).unwrap();
    }
    fn client(&self, member: &str) -> Client {
        self.reader(member, &[])
    }
    fn reader(&self, member: &str, flags: &[&str]) -> Client {
        let mut c = Client::start(
            Command::new(env!("CARGO_BIN_EXE_kaji"))
                .env_clear()
                .args(["mcp", "team"])
                .arg(self.home.path().join(format!("{member}.json")))
                .args(flags),
        );
        c.ready();
        c
    }
}

#[test]
fn trace_only_reader_pins_the_member_and_rechecks_access_on_historical_reads() {
    let b = Board::new();
    let mut ordinary = b.client("ada");
    let denied = ordinary.request("tools/call", json!({"name":"trace_read","arguments":{}}));
    assert_eq!(denied["error"]["code"], -32602);
    let inbox = call(&mut ordinary, "inbox_read", json!({}));
    ordinary.close();
    b.send(json!({"type":"message","to":"ada","text":"UNGRANTED"}));
    b.send_as("ada", json!({"type":"processed","message":2}));
    b.send_as(
        "ada",
        json!({"type":"reply","message":2,"text":"UNGRANTED"}),
    );
    let open = |member| b.reader(member, &["--trace-only"]);
    let mut c = open("ada");
    let list = c.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "trace_read");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    for (name, arguments) in [
        ("inbox_read", json!({})),
        ("assignment_get", json!({})),
        ("context_read", json!({})),
        ("trace_read", json!({"member":"bob"})),
        ("trace_read", json!({"through":inbox["cursor"]})),
        ("trace_read", json!({"through":1})),
    ] {
        let reply = c.request("tools/call", json!({"name":name,"arguments":arguments}));
        assert_eq!(reply["error"]["code"], -32602);
    }
    let page = call(&mut c, "trace_read", json!({}));
    assert!(!page.to_string().contains("UNGRANTED"));
    assert_eq!(
        page["events"],
        json!([
            {"kind":"processed","seq":1},
            {"kind":"reply","seq":2,"link":1}
        ])
    );
    let pinned = json!({"through":page["through"]});
    c.close();
    let mut other = open("bob");
    let denied = other.request(
        "tools/call",
        json!({"name":"trace_read","arguments":pinned}),
    );
    assert_eq!(denied["error"]["code"], -32602);
    other.close();
    let mut c = open("ada");
    assert_eq!(call(&mut c, "trace_read", pinned.clone()), page);
    b.send(json!({"type":"revoke","peer":"ada"}));
    assert_eq!(call(&mut c, "trace_read", pinned)["error"], "scope_revoked");
    assert_eq!(
        c.request("tools/list", json!({}))["result"]["tools"],
        json!([])
    );
    c.close();
}

#[test]
fn team_observer_exposes_only_current_assignments_and_never_changes_the_board() {
    let b = Board::new();
    b.send(json!({"type":"assign","task":"patch","peer":"ada"}));
    b.send(json!({"type":"message","to":"bob","text":"UNGRANTED"}));
    let mut c = b.client("ada");
    let list = c.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0]["name"], "assignment_get");
    assert_eq!(tools[1]["name"], "inbox_read");
    assert_eq!(tools[2]["name"], "context_read");
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );
    for (name, args) in [
        ("assignment_get", json!({"member":"bob"})),
        ("context_read", json!({"member":"bob"})),
        ("context_read", json!({"search":12})),
        ("context_read", json!({"search":" "})),
        ("context_read", json!({"search":"界".repeat(683)})),
        ("inbox_read", json!({"after":0})),
        ("inbox_read", json!({"cursor":"invented"})),
        ("mesh_send", json!({})),
        ("evidence_read", json!({})),
    ] {
        let reply = c.request("tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
    let work = call(&mut c, "assignment_get", json!({}));
    assert_eq!(work["assignments"]["patch"]["status"], "blocked");
    let first = call(&mut c, "inbox_read", json!({}));
    assert_eq!(first["entries"].as_array().unwrap().len(), 1);
    assert_eq!(first, call(&mut c, "inbox_read", json!({})));
    assert_eq!(team::show(&b.dir).unwrap().revision, 3);
    b.send(json!({"type":"assign","task":"patch","peer":"bob"}));
    assert_eq!(
        call(&mut c, "assignment_get", json!({}))["assignments"],
        json!({})
    );
    assert_eq!(call(&mut c, "inbox_read", json!({}))["entries"], json!([]));
    c.close();
}

#[test]
fn team_inbox_resumes_across_connections_and_binding_replacement_revokes_the_reader() {
    let b = Board::new();
    for i in 0..6 {
        b.send(json!({"type":"message","to":"ada","text":format!("{i}{}","\n".repeat(2047))}));
    }
    let mut c = b.client("ada");
    let first = call(&mut c, "inbox_read", json!({}));
    assert_eq!(first["more"], true);
    let cursor = first["cursor"].as_str().unwrap();
    let mut other = b.client("bob");
    assert_eq!(
        call(&mut other, "inbox_read", json!({}))["entries"],
        json!([])
    );
    let denied = other.request(
        "tools/call",
        json!({"name":"inbox_read","arguments":{"cursor":cursor}}),
    );
    assert_eq!(denied["error"]["code"], -32602);
    other.close();
    assert_eq!(first, call(&mut c, "inbox_read", json!({})));
    c.close();
    let mut c = b.client("ada");
    let second = call(&mut c, "inbox_read", json!({"cursor":cursor}));
    assert_eq!(second["more"], false);
    let ids: Vec<_> = [&first, &second]
        .into_iter()
        .flat_map(|page| page["entries"].as_array().unwrap())
        .map(|e| e["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, vec![2, 3, 4, 5, 6, 7]);
    let path = b.home.path().join("ada.json");
    let old = fs::read(&path).unwrap();
    fs::write(&path, fs::read(b.home.path().join("bob.json")).unwrap()).unwrap();
    assert_eq!(
        call(&mut c, "inbox_read", json!({}))["error"],
        "scope_revoked"
    );
    fs::write(path, old).unwrap();
    assert_eq!(
        c.request("tools/list", json!({}))["result"]["tools"],
        json!([])
    );
    c.close();
}

impl Board {
    fn grant(&self, member: &str, to: &str, at: u64, until: u64) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
        cmd.env_clear()
            .args(["mcp", "message"])
            .arg(self.home.path().join(format!("{member}.json")))
            .args([
                "--to",
                to,
                "--key",
                "update-1",
                "--at",
                &at.to_string(),
                "--until",
                &until.to_string(),
            ]);
        cmd
    }

    fn messenger(&self, member: &str, to: &str, at: u64) -> Client {
        let mut c = Client::start(&mut self.grant(member, to, at, deadline()));
        c.ready();
        c
    }
}

#[test]
fn message_recovers_one_commit_after_kill_before_reply() {
    let b = Board::new();
    let args = json!({"text":"private update"});
    workflow::kill_before_reply(
        b.grant("ada", "lee", 1, deadline()),
        "mesh_send",
        args.clone(),
        &b.dir,
        || team::show(&b.dir).is_ok_and(|board| board.revision == 2),
    );
    let mut c = b.messenger("ada", "lee", 1);
    let receipt = call(&mut c, "receipt_get", json!({}));
    assert_eq!(
        receipt,
        json!({"state":"committed","request_key":"update-1","revision":2})
    );
    assert_eq!(call(&mut c, "mesh_send", args), receipt);
    assert_eq!(team::show(&b.dir).unwrap().revision, 2);
    c.close();
}

#[test]
fn lost_message_reply_recovers_one_receipt_after_board_progress() {
    use std::{
        net::Shutdown,
        os::{fd::OwnedFd, unix::net::UnixStream},
    };

    let b = Board::new();
    let (reader, writer) = UnixStream::pair().unwrap();
    let mut c = Client {
        child: b
            .grant("ada", "lee", 1, deadline())
            .stdin(Stdio::piped())
            .stdout(OwnedFd::from(writer))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
        output: BufReader::new(OwnedFd::from(reader.try_clone().unwrap()).into()),
        id: 0,
    };
    c.ready();
    let list = c.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["name"], "mesh_send");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], false);
    assert_eq!(tools[1]["name"], "receipt_get");
    assert_eq!(call(&mut c, "receipt_get", json!({}))["state"], "absent");
    // A concurrent fork can keep a pipe reader alive until exec. Shutdown
    // affects every copy of this endpoint, including the one in the client.
    reader.shutdown(Shutdown::Read).unwrap();
    let frame = json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"mesh_send","arguments":{"text":"done"}}});
    writeln!(c.child.stdin.take().unwrap(), "{frame}").unwrap();
    let output = c.child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    assert_eq!(team::show(&b.dir).unwrap().revision, 2);
    b.send(json!({"type":"message","to":"bob","text":"UNGRANTED"}));
    let mut c = b.messenger("ada", "lee", 1);
    let receipt = json!({"request_key":"update-1","state":"committed","revision":2});
    assert_eq!(call(&mut c, "receipt_get", json!({})), receipt);
    assert_eq!(call(&mut c, "mesh_send", json!({"text":"done"})), receipt);
    assert_eq!(
        call(&mut c, "mesh_send", json!({"text":"different"}))["error"],
        "request_conflict"
    );
    let mut other = b.messenger("bob", "lee", 1);
    assert_eq!(
        call(&mut other, "receipt_get", json!({}))["state"],
        "absent"
    );
    assert_eq!(
        call(&mut other, "mesh_send", json!({"text":"done"}))["error"],
        "stale_revision"
    );
    other.close();
    let mut changed = b.messenger("ada", "bob", 1);
    assert_eq!(
        call(&mut changed, "receipt_get", json!({}))["error"],
        "request_conflict"
    );
    assert_eq!(
        call(&mut changed, "mesh_send", json!({"text":"done"}))["error"],
        "request_conflict"
    );
    changed.close();
    c.close();
    let board = team::show(&b.dir).unwrap();
    assert_eq!(board.revision, 3);
    assert_eq!(
        board.inbox("lee", &board.board, 0).unwrap().entries.len(),
        1
    );
}

#[test]
fn message_grant_rejects_forged_fields_expiry_and_replacement() {
    let b = Board::new();
    for mut cmd in [
        b.grant("ada", "lee", 1, 1),
        b.grant("ada", "lee", 1, deadline() + 3600),
        b.grant("ada", "lee", 2, deadline()),
        b.grant("ada", "ada", 1, deadline()),
        b.grant("ada", "missing", 1, deadline()),
    ] {
        let out = cmd.output().unwrap();
        assert!(
            !out.status.success()
                && out.stdout.is_empty()
                && !String::from_utf8_lossy(&out.stderr).contains("ada")
        );
    }
    let mut c = b.messenger("ada", "lee", 1);
    for args in [
        json!({"text":"ok","to":"bob"}),
        json!({"text":"ok","request_key":"other"}),
        json!({"text":"x".repeat(2049)}),
        json!({"text":"   "}),
        json!({}),
    ] {
        let reply = c.request("tools/call", json!({"name":"mesh_send","arguments":args}));
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
    let path = b.home.path().join("ada.json");
    let new = b.home.path().join("new");
    fs::copy(&path, &new).unwrap();
    fs::rename(new, path).unwrap();
    assert_eq!(
        call(&mut c, "mesh_send", json!({"text":"done"}))["error"],
        "scope_revoked"
    );
    assert_eq!(
        c.request("tools/list", json!({}))["result"]["tools"],
        json!([])
    );
    c.close();
    assert_eq!(team::show(&b.dir).unwrap().revision, 1);
}

#[test]
fn concurrent_messengers_commit_once_and_recover_the_same_revision() {
    let b = Board::new();
    let mut left = b.messenger("ada", "lee", 1);
    let mut right = b.messenger("ada", "lee", 1);
    let args = json!({"text":"one message"});
    let frame = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"mesh_send","arguments":args}});
    left.send(&format!("{frame}\n"));
    right.send(&format!("{frame}\n"));
    let replies = [left.read(), right.read()];
    assert!(
        replies
            .iter()
            .any(|v| v["result"]["structuredContent"]["revision"] == 2)
    );
    for reply in replies {
        let body = &reply["result"]["structuredContent"];
        assert!(
            body["revision"] == 2 || body["error"] == "outcome_unknown",
            "{reply}"
        );
    }
    for mut c in [left, right] {
        assert_eq!(call(&mut c, "mesh_send", args.clone())["revision"], 2);
        c.close();
    }
    assert_eq!(team::show(&b.dir).unwrap().revision, 2);
}

#[test]
fn an_open_observer_rechecks_withdrawal_and_membership_on_every_read() {
    let b = Board::new();
    let mut c = b.client("ada");
    let cursor = call(&mut c, "inbox_read", json!({}))["cursor"].clone();
    b.send(json!({"type":"message","to":"ada","text":"private"}));
    let read = json!({"cursor":cursor});
    let search = json!({"search":"priv"});
    let view = call(&mut c, "context_read", search.clone());
    assert_eq!(view["messages"][0]["text"], "private");
    b.send(json!({"type":"message","to":"bob","text":"private elsewhere"}));
    assert_eq!(view, call(&mut c, "context_read", search.clone()));
    let before = call(&mut c, "inbox_read", read.clone());
    assert_eq!(before["entries"][0]["action"]["text"], "private");
    b.send(json!({"type":"withdraw_message","message":2}));
    assert_eq!(call(&mut c, "context_read", search)["messages"], json!([]));
    assert_eq!(
        call(&mut c, "inbox_read", read.clone())["entries"],
        json!([])
    );
    b.send(json!({"type":"revoke","peer":"ada"}));
    assert_eq!(call(&mut c, "inbox_read", read)["error"], "scope_revoked");
    c.close();
}
