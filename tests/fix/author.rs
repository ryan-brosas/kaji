use super::*;

pub(super) fn draft(f: &Fixture) -> Value {
    f.ok(
        "draft",
        &[
            "answer",
            "--profile",
            "recorded",
            "Correct the answer",
            "--",
            "/usr/bin/python3",
            "-B",
            "test.py",
        ],
    )
}

#[test]
fn a_cancelled_draft_cannot_send_or_materialize_a_late_reply() {
    let f = Fixture::new();
    let plan = draft(&f);
    let digest = plan["digest"].as_str().unwrap();
    assert!(!f.call("draft-cancel", &["stale"]).status.success());
    let cancelled = f.ok("draft-cancel", &[digest]);
    assert_eq!(cancelled["outcome"]["status"], "cancelled");
    assert_eq!(cancelled, f.ok("draft-cancel", &[digest]));
    fs::write(&f.patch, r#"{"before":"wrong","after":"right"}"#).unwrap();
    let late = f.call("generate", &[digest, "--reply", &f.patch]);
    assert!(!late.status.success());
    assert!(String::from_utf8_lossy(&late.stderr).contains("cancelled"));
    assert_eq!(cancelled, f.ok("draft-show", &[]));
    assert!(!PathBuf::from(&f.state).join("fix").exists());
    f.original();
}

#[test]
fn only_the_approved_file_is_disclosed_and_the_model_cannot_approve_or_execute() {
    let f = Fixture::new();
    let plan = draft(&f);
    let digest = plan["digest"].as_str().unwrap();
    assert_eq!(plan, f.ok("draft-show", &[]));
    let body = plan["plan"]["request"]["body"].as_str().unwrap();
    assert!(body.contains("wrong") && body.contains("Correct the answer"));
    for hidden in ["other", "excluded", "test.py", "/usr/bin", "unstaged"] {
        assert!(!body.contains(hidden), "{body}");
    }
    assert_eq!(plan["plan"]["request"]["max_charge_microusd"], 0);
    fs::write(&f.patch, r#"{"before":"wrong","after":"right"}"#).unwrap();
    assert!(
        !f.call("generate", &["wrong", "--reply", &f.patch])
            .status
            .success()
    );
    fs::write(f.root.join("answer"), "changed").unwrap();
    assert!(
        !f.call("generate", &[digest, "--reply", &f.patch])
            .status
            .success()
    );
    fs::write(f.root.join("answer"), "wrong\n").unwrap();
    assert_eq!(plan, f.ok("draft-show", &[]));
    let proposal = f.ok("generate", &[digest, "--reply", &f.patch]);
    assert_eq!(proposal["steps"][0]["proposal"]["draft"], digest);
    assert_eq!(proposal["steps"][1]["step"], "proposed");
    fs::write(&f.patch, r#"{"before":"wrong","after":"changed"}"#).unwrap();
    assert_eq!(f.ok("generate", &[digest, "--reply", &f.patch]), proposal);
    assert!(!f.call("draft-cancel", &[digest]).status.success());
    assert_eq!(f.ok("draft-show", &[])["outcome"]["status"], "received");
    let mut f = f;
    f.state.push_str("/fix");
    assert!(!f.call("patch", &[]).status.success());
    assert!(!f.call("verify", &[digest]).status.success());
    let tested = f.ok("verify", &[proposal["digest"].as_str().unwrap()]);
    assert!(!f.call("patch", &[]).status.success());
    f.ok("accept", &[tested["digest"].as_str().unwrap()]);
    let result = f.call("patch", &[]);
    assert!(result.status.success());
    assert!(
        String::from_utf8(result.stdout)
            .unwrap()
            .ends_with("-wrong\n+right\n")
    );
    f.original();
}

#[test]
fn rejected_or_ambiguous_edits_cannot_change_scope_or_be_resubmitted() {
    for reply in [
        r#"{"before":"wrong","after":"right","argv":["bad"]}"#,
        r#"{"before":"wrong","after":"right","file":"private"}"#,
        r#"{"before":"missing","after":"right"}"#,
        r#"{"before":"wrong","before":"wrong","after":"x"}"#,
    ] {
        let f = Fixture::new();
        let draft = draft(&f);
        let digest = draft["digest"].as_str().unwrap();
        fs::write(&f.patch, reply).unwrap();
        assert!(
            !f.call("generate", &[digest, "--reply", &f.patch])
                .status
                .success()
        );
        let shown = f.ok("draft-show", &[]);
        fs::write(&f.patch, r#"{"before":"wrong","after":"right"}"#).unwrap();
        assert!(
            !f.call("generate", &[digest, "--reply", &f.patch])
                .status
                .success()
        );
        assert_eq!(shown, f.ok("draft-show", &[]));
        assert!(!std::path::Path::new(&f.state).join("fix").exists());
        f.original();
    }
}

const ZRO_DRAFT: &[&str] = &[
    "answer",
    "--profile",
    "zro",
    "Fix answer",
    "--",
    "/usr/bin/true",
];

fn zro(f: &Fixture, account: &str, op: &str, args: &[&str]) -> Command {
    let profile = serde_json::json!({"revision":"deepseek-v4.1-flash-1214","account":account,
        "guest":false,"approved_non_thinking_tools":true,"max_cost_microusd":20,"request_bound_microusd":10});
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
    cmd.current_dir(&f.root)
        .env_clear()
        .env("KAJI_ZRO_PROFILE", profile.to_string())
        .args(["fix", op, &f.state])
        .args(args);
    cmd
}

#[test]
fn live_request_needs_the_original_host_profile_and_never_falls_back() {
    let f = Fixture::new();
    let preview = zro(&f, "owner", "draft", ZRO_DRAFT).output().unwrap();
    assert!(preview.status.success(), "{preview:?}");
    let draft: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let digest = draft["digest"].as_str().unwrap();
    assert_eq!(draft["plan"]["request"]["max_charge_microusd"], 10);
    let generate = |account| {
        zro(&f, account, "generate", &[digest, "--profile", "zro"])
            .output()
            .unwrap()
    };
    assert!(!generate("different").status.success());
    assert!(
        !f.call("generate", &[digest, "--reply", &f.patch])
            .status
            .success()
    );
    assert_eq!(f.ok("draft-show", &[]), draft);
    assert!(!generate("owner").status.success());
    let failure = f.ok("draft-show", &[]);
    assert_eq!(failure["outcome"]["status"], "rejected");
    assert_eq!(failure["outcome"]["code"], "missing_credential");
    assert!(!generate("owner").status.success());
    assert_eq!(failure, f.ok("draft-show", &[]));
    f.original();
}

#[test]
fn a_dropped_edit_connection_needs_reconciliation_and_cannot_be_resent() {
    let f = Fixture::new();
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let call = |op: &str, args: &[&str]| {
        zro(&f, "owner", op, args)
            .env("KAJI_ZRO_HTTPS_PROXY", &address)
            .env("KAJI_ZRO_API_KEY", "synthetic")
            .output()
            .unwrap()
    };
    let plan = call("draft", ZRO_DRAFT);
    assert!(plan.status.success(), "{plan:?}");
    let draft: Value = serde_json::from_slice(&plan.stdout).unwrap();
    let args = [draft["digest"].as_str().unwrap(), "--profile", "zro"];
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(proxy.accept().unwrap());
        tx.send(proxy).unwrap();
    });
    assert!(!call("generate", &args).status.success());
    let proxy = rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    let shown = f.ok("draft-show", &[]);
    assert_eq!(shown["outcome"]["status"], "unconfirmed");
    assert!(!f.call("draft-cancel", &[args[0]]).status.success());
    assert!(!call("generate", &args).status.success());
    proxy.set_nonblocking(true).unwrap();
    assert_eq!(
        proxy.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(f.ok("draft-show", &[]), shown);
    assert!(!PathBuf::from(&f.state).join("fix").exists());
    f.original();
}
