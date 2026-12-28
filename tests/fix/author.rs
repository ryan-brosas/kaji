use super::*;

pub(super) fn draft(f: &Fixture) -> Value {
    plan_for(f, "draft")
}

fn plan_for(f: &Fixture, operation: &str) -> Value {
    f.ok(
        operation,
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
fn a_batch_replays_one_patch_and_requires_one_fresh_verification() {
    let mut f = Fixture::new();
    let plan = plan_for(&f, "draft-batch");
    let digest = plan["digest"].as_str().unwrap();
    assert_eq!(plan["plan"]["mode"], "batch");
    let body = plan["plan"]["request"]["body"].as_str().unwrap();
    assert!(body.contains("edits") && !body.contains("test.py"));
    let reply = r#"{"edits":[{"before":"rong","after":"ght"},{"before":"w","after":"ri"}]}"#;
    fs::write(&f.patch, reply).unwrap();
    let proposal = f.ok("generate", &[digest, "--reply", &f.patch]);
    fs::write(&f.patch, "invalid").unwrap();
    assert_eq!(proposal, f.ok("generate", &[digest, "--reply", &f.patch]));
    assert_eq!(proposal["steps"][0]["proposal"]["draft"], digest);
    f.state.push_str("/fix");
    assert!(!f.call("accept", &[digest]).status.success());
    let tested = f.ok("verify", &[proposal["digest"].as_str().unwrap()]);
    f.ok("accept", &[tested["digest"].as_str().unwrap()]);
    let patch = f.call("patch", &[]);
    assert!(patch.status.success());
    assert!(patch.stdout.ends_with(b"-wrong\n+right\n"));
    f.original();
}

#[test]
fn batch_scope_and_collisions_fail_without_a_partial_proposal() {
    for (op, reply) in [
        ("draft", CREATE_REPLY),
        ("draft", r#"{"edits":[{"before":"wrong","after":"right"}]}"#),
        ("draft-batch", r#"{"before":"wrong","after":"right"}"#),
        ("draft-batch", r#"{"edits":[]}"#),
        (
            "draft-batch",
            r#"{"edits":[{"before":"wrong","after":"right","file":"other"}]}"#,
        ),
        (
            "draft-batch",
            r#"{"edits":[{"before":"wr","after":"ri"},{"before":"ro","after":"x"}]}"#,
        ),
        (
            "draft-batch",
            r#"{"edits":[{"before":"w","after":"x"},{"before":"x","after":"ri"}]}"#,
        ),
    ] {
        let f = Fixture::new();
        let plan = plan_for(&f, op);
        let digest = plan["digest"].as_str().unwrap();
        fs::write(&f.patch, reply).unwrap();
        assert!(
            !f.call("generate", &[digest, "--reply", &f.patch])
                .status
                .success()
        );
        assert!(!PathBuf::from(&f.state).join("fix").exists());
        f.original();
    }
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

fn with_committed_file(name: &str, contents: &str) -> Fixture {
    let f = Fixture::new();
    fs::write(f.root.join(name), contents).unwrap();
    f.git(&["add", name]);
    f.git(&[
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "add fixture",
        "--",
        name,
    ]);
    f
}

const CREATE: &[&str] = &[
    "note.txt",
    "--profile",
    "recorded",
    "Write the note without a trailing newline",
    "--",
    "/usr/bin/python3",
    "-c",
    r#"from pathlib import Path; assert Path('note.txt').read_bytes() == b'caf\xc3\xa9'"#,
];
const CREATE_REPLY: &str = r#"{"content":"café"}"#;

#[test]
fn draft_create_exports_only_the_verified_bytes_without_resending() {
    let mut f = Fixture::new();
    let draft = f.ok("draft-create", CREATE);
    assert_eq!(draft["plan"]["mode"], "create");
    assert_eq!(draft["plan"]["file"], "note.txt");
    let request: Value =
        serde_json::from_str(draft["plan"]["request"]["body"].as_str().unwrap()).unwrap();
    let disclosure: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        disclosure,
        serde_json::json!({"instruction":draft["plan"]["instruction"],"file":"note.txt"})
    );
    let digest = draft["digest"].as_str().unwrap();
    fs::write(&f.patch, CREATE_REPLY).unwrap();
    let stale = f.call("generate", &["stale", "--reply", &f.patch]);
    assert!(!stale.status.success());
    assert_eq!(f.ok("draft-show", &[]), draft);
    let proposal = f.ok("generate", &[digest, "--reply", &f.patch]);
    fs::write(&f.patch, r#"{"content":"different"}"#).unwrap();
    assert_eq!(f.ok("generate", &[digest, "--reply", &f.patch]), proposal);
    let change = &proposal["steps"][0]["proposal"];
    assert_eq!(change["draft"], digest);
    assert_eq!(change["required_absent"], serde_json::json!(["note.txt"]));
    let patch = change["patch"].as_str().unwrap();
    assert!(patch.contains("new file mode 100644\n--- /dev/null\n+++ b/note.txt\n"));
    assert!(patch.ends_with("+café\n\\ No newline at end of file\n"));
    f.state.push_str("/fix");
    let token = proposal["digest"].as_str().unwrap();
    assert!(!f.call("verify", &[digest]).status.success());
    let tested = f.ok("verify", &[token]);
    assert_eq!(tested["steps"][3]["report"]["code"], 1);
    assert_eq!(tested["steps"][6]["report"]["code"], 0);
    let candidate = PathBuf::from(&f.state).join("tree/note.txt");
    assert_eq!(fs::read(candidate).unwrap(), "café".as_bytes());
    assert!(!f.call("accept", &[token]).status.success());
    assert!(!f.call("patch", &[]).status.success());
    f.ok("accept", &[tested["digest"].as_str().unwrap()]);
    let exported = f.call("patch", &[]);
    assert!(exported.status.success());
    assert_eq!(exported.stdout, patch.as_bytes());
    assert!(!f.root.join("note.txt").exists());
    f.original();
}

#[test]
fn draft_create_requires_an_absent_operator_target_and_content_only_reply() {
    let f = Fixture::new();
    for invalid in ["answer", "private", "../note.txt"] {
        let mut args = CREATE.to_vec();
        args[0] = invalid;
        assert!(!f.call("draft-create", &args).status.success());
        assert!(!PathBuf::from(&f.state).exists());
    }
    for reply in [
        r#"{"before":"wrong","after":"right"}"#,
        r#"{"content":"new","path":"other"}"#,
        r#"{"content":"new","file":"other"}"#,
        r#"{"content":""}"#,
        r#"{"content":"a\u0000b"}"#,
        r#"{"content":"a","content":"b"}"#,
        r#"["new"]"#,
    ] {
        let f = Fixture::new();
        let draft = f.ok("draft-create", CREATE);
        let digest = draft["digest"].as_str().unwrap();
        for body in [reply, CREATE_REPLY] {
            fs::write(&f.patch, body).unwrap();
            let result = f.call("generate", &[digest, "--reply", &f.patch]);
            assert!(!result.status.success(), "{reply}");
            assert!(!PathBuf::from(&f.state).join("fix").exists());
        }
        assert!(!f.root.join("note.txt").exists());
        f.original();
    }
}

#[test]
fn draft_create_rechecks_ignored_collisions_before_generation_and_acceptance() {
    let mut f = with_committed_file(".gitignore", "/note.txt\n");
    let target = f.root.join("note.txt");
    let status = f.git(&["status", "--porcelain=v2", "-z"]);
    let draft = f.ok("draft-create", CREATE);
    let digest = draft["digest"].as_str().unwrap();
    fs::write(&f.patch, CREATE_REPLY).unwrap();
    fs::write(&target, "local").unwrap();
    assert_eq!(f.git(&["status", "--porcelain=v2", "-z"]), status);
    let result = f.call("generate", &[digest, "--reply", &f.patch]);
    assert!(!result.status.success());
    assert_eq!(f.ok("draft-show", &[]), draft);
    assert!(!PathBuf::from(&f.state).join("fix").exists());
    assert_eq!(fs::read(&target).unwrap(), b"local");
    fs::remove_file(&target).unwrap();
    let proposal = f.ok("generate", &[digest, "--reply", &f.patch]);
    f.state.push_str("/fix");
    let tested = f.ok("verify", &[proposal["digest"].as_str().unwrap()]);
    fs::write(&target, "later").unwrap();
    assert_eq!(f.git(&["status", "--porcelain=v2", "-z"]), status);
    let token = tested["digest"].as_str().unwrap();
    assert!(!f.call("accept", &[token]).status.success());
    assert_eq!(f.ok("show", &[]), tested);
    assert!(!f.call("patch", &[]).status.success());
    assert_eq!(fs::read(target).unwrap(), b"later");
    f.original();
}

#[test]
fn a_regression_pair_rechecks_the_new_test_path_before_acceptance() {
    use kaji_runtime::fix::{self, Decision, Review};

    let f = with_committed_file(".gitignore", "/regression.py\n");
    let args = ["/usr/bin/python3", "-B", "regression.py"];
    let left = f.root.with_file_name("solution");
    let a = fix::propose(
        &f.root,
        &left,
        PATCH.into(),
        args.map(String::from).to_vec(),
    )
    .unwrap();
    let draft = f.ok(
        "draft-create",
        &[
            &[
                "regression.py",
                "--profile",
                "recorded",
                "Check the answer",
                "--",
            ][..],
            &args,
        ]
        .concat(),
    );
    let test = "assert open('answer').read().strip() == 'right', 'expected right'\n";
    fs::write(&f.patch, serde_json::json!({"content":test}).to_string()).unwrap();
    let b = f.ok(
        "generate",
        &[draft["digest"].as_str().unwrap(), "--reply", &f.patch],
    );
    let right = PathBuf::from(&f.state).join("fix");
    let pair = f.root.with_file_name("pair");
    let plan = fix::regression(
        (&left, &a.digest),
        (&right, b["digest"].as_str().unwrap()),
        &pair,
        "AssertionError: expected right",
    )
    .unwrap();
    let verified = fix::decide(&pair, &plan.digest, Decision::Verify).unwrap();
    let path = f.root.join("regression.py");
    fs::write(&path, "local").unwrap();
    assert!(fix::decide(&pair, &verified.digest, Decision::Accept).is_err());
    assert_eq!(Review::show(&pair).unwrap().digest, verified.digest);
    fs::remove_file(&path).unwrap();
    let accepted = fix::decide(&pair, &verified.digest, Decision::Accept).unwrap();
    assert!(accepted.accepted_patch().unwrap().contains(test));
    assert!(!path.exists());
    f.original();
}

fn multi_fixture() -> Fixture {
    with_committed_file("second", "old\n")
}

const MULTI: &[&str] = &[
    "answer",
    "second",
    "--profile",
    "recorded",
    "Correct both",
    "--",
    "/usr/bin/python3",
    "-c",
    "from pathlib import Path; assert Path('answer').read_text() == 'right\\n' and Path('second').read_text() == 'new\\n'",
];
const PAIR: &str =
    r#"{"files":[[{"before":"wrong","after":"right"}],[{"before":"old","after":"new"}]]}"#;

#[test]
fn one_multi_file_disclosure_requires_one_combined_verification() {
    let mut f = multi_fixture();
    let plan = f.ok("draft-files", MULTI);
    let digest = plan["digest"].as_str().unwrap();
    assert_eq!(
        plan["plan"]["additional_files"],
        serde_json::json!(["second"])
    );
    let body = plan["plan"]["request"]["body"].as_str().unwrap();
    assert!(body.contains("wrong") && body.contains("old"));
    for secret in ["test.py", "excluded", "unstaged", "/usr/bin"] {
        assert!(!body.contains(secret));
    }
    fs::write(&f.patch, PAIR).unwrap();
    let proposal = f.ok("generate", &[digest, "--reply", &f.patch]);
    fs::write(&f.patch, "invalid").unwrap();
    assert_eq!(proposal, f.ok("generate", &[digest, "--reply", &f.patch]));
    f.state.push_str("/fix");
    let patch = proposal["steps"][0]["proposal"]["patch"].as_str().unwrap();
    assert_eq!(patch.matches("diff --git").count(), 2);
    assert!(patch.contains("-wrong\n+right\n") && patch.contains("-old\n+new\n"));
    assert!(!f.call("accept", &[digest]).status.success());
    let tested = f.ok("verify", &[proposal["digest"].as_str().unwrap()]);
    f.ok("accept", &[tested["digest"].as_str().unwrap()]);
    let exported = f.call("patch", &[]);
    assert!(exported.status.success());
    assert_eq!(exported.stdout, patch.as_bytes());
    f.original();
    assert_eq!(fs::read(f.root.join("second")).unwrap(), b"old\n");
}

#[test]
fn a_bad_second_edit_never_publishes_the_first_file() {
    for reply in [
        PAIR.replace("old", "missing"),
        PAIR.replace("\"old\"", "\"old\",\"file\":\"other\""),
        PAIR.replace("\"old\"", "\"old\",\"before\":\"old\""),
        PAIR.replace(r#"[{"before":"old","after":"new"}]"#, "[]"),
        r#"{"files":[[{"before":"wrong","after":"right"}]]}"#.into(),
        r#"{"edits":[{"before":"wrong","after":"right"}]}"#.into(),
        r#"{"files":[[{"before":"wrong","after":"right"}],[["old","new"]]]}"#.into(),
    ] {
        let f = multi_fixture();
        let plan = f.ok("draft-files", MULTI);
        let digest = plan["digest"].as_str().unwrap();
        fs::write(&f.patch, reply).unwrap();
        for _ in 0..2 {
            assert!(
                !f.call("generate", &[digest, "--reply", &f.patch])
                    .status
                    .success()
            );
            assert!(!PathBuf::from(&f.state).join("fix").exists());
            fs::write(&f.patch, PAIR).unwrap();
        }
        f.original();
    }
}

#[test]
fn a_multi_file_draft_binds_every_disclosed_target_before_submission() {
    let f = multi_fixture();
    for bad in ["answer", "other", "private", "../second"] {
        let mut args = MULTI.to_vec();
        args[1] = bad;
        assert!(!f.call("draft-files", &args).status.success());
        assert!(!PathBuf::from(&f.state).exists());
    }
    let plan = f.ok("draft-files", MULTI);
    fs::write(f.root.join("second"), "drift\n").unwrap();
    fs::write(&f.patch, PAIR).unwrap();
    assert!(
        !f.call(
            "generate",
            &[plan["digest"].as_str().unwrap(), "--reply", &f.patch]
        )
        .status
        .success()
    );
    assert_eq!(plan, f.ok("draft-show", &[]));
    assert!(!PathBuf::from(&f.state).join("fix").exists());
    f.original();
}
