//! Exercise the team and the actual proposed patch across process boundaries.
use super::Fixture;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

fn cli(board: &Path, verb: &str, request: Option<&Value>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
    command
        .env_clear()
        .args(["team", verb])
        .arg(board)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(req) = request {
        let file = board.with_extension(format!("{}.json", req["id"].as_str().unwrap()));
        fs::write(&file, serde_json::to_vec(req).unwrap()).unwrap();
        command.arg(file);
    }
    command
}

fn ok(board: &Path, verb: &str, request: Option<&Value>) -> Value {
    let out = cli(board, verb, request).output().unwrap();
    assert!(out.status.success(), "{request:?} {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn peers_race_then_one_verified_completion_unlocks_the_dependent_task() {
    let f = Fixture::new();
    let dir = f.root.with_file_name("team");
    let init = ok(
        &dir,
        "create",
        Some(&json!({
            "id":"start","lead":"lead","peers":["ada","bob"],"attempts":4,
            "tasks":[{"id":"patch","requires":[]},{"id":"followup","requires":["patch"]}]
        })),
    );
    let request = |id: &str, actor: &str, expected: u64, action: Value| {
        json!({
            "id":id,"board":init["board"],"actor":actor,"expected":expected,"action":action
        })
    };
    let send = |r: &Value| ok(&dir, "send", Some(r));
    let show = || ok(&dir, "show", None);
    let claims = ["ada", "bob"].map(|who| {
        cli(
            &dir,
            "send",
            Some(&request(
                who,
                who,
                1,
                json!({"type":"claim","task":"patch"}),
            )),
        )
        .spawn()
        .unwrap()
    });
    let results = claims.map(|c| c.wait_with_output().unwrap());
    assert_eq!(
        results.iter().filter(|o| o.status.success()).count(),
        1,
        "{results:?}"
    );
    let board = show();
    assert_eq!(board["remaining"], 3);
    let owner = board["tasks"]["patch"]["owner"].as_str().unwrap();
    let peer = if owner == "ada" { "bob" } else { "ada" };
    let proposal = f.propose();
    let plan = |text: &str| {
        json!({"type":"plan","task":"patch","epoch":1,"text":text,
        "fix_dir":f.state,"digest":proposal["digest"]})
    };
    send(&request("first", owner, 2, plan("Change answer")));
    send(&request(
        "reject",
        "lead",
        3,
        json!({"type":"reject","task":"patch","epoch":1,"plan":3,"reason":"Explain the test"}),
    ));
    send(&request(
        "second",
        owner,
        4,
        plan("Change answer and verify test.py before and after"),
    ));
    send(&request(
        "approve",
        "lead",
        5,
        json!({"type":"approve","task":"patch","epoch":1,"plan":5}),
    ));
    let blocked = request(
        "blocked",
        peer,
        6,
        json!({"type":"claim","task":"followup"}),
    );
    assert!(
        !cli(&dir, "send", Some(&blocked))
            .output()
            .unwrap()
            .status
            .success()
    );
    let out = f.call("verify", &[proposal["digest"].as_str().unwrap()]);
    let tested = f.ok("show", &[]);
    if !out.status.success() && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none() {
        assert_eq!(
            tested["steps"].as_array().unwrap().last().unwrap()["reason"],
            "sandbox unavailable"
        );
        assert_eq!(show()["tasks"]["followup"]["status"], "blocked");
        return;
    }
    assert!(out.status.success(), "{tested:?}");
    let accepted = f.ok("accept", &[tested["digest"].as_str().unwrap()]);
    let completion = request(
        "done",
        owner,
        6,
        json!({"type":"complete","task":"patch","epoch":1,
        "fix_dir":f.state,"digest":accepted["digest"]}),
    );
    let receipt = send(&completion);
    assert_eq!(receipt["completion"]["session"], accepted["session"]);
    // A lost reply and a restarted lead cannot deliver a second completion.
    assert_eq!(receipt, send(&completion));
    let after = show();
    assert_eq!(after["revision"], 7);
    assert_eq!(after["tasks"]["followup"]["status"], "ready");
    assert_eq!(
        after["log"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r.get("completion").is_some())
            .count(),
        1
    );
    send(&request(
        "next",
        peer,
        7,
        json!({"type":"claim","task":"followup"}),
    ));
    assert_eq!(show()["tasks"]["followup"]["owner"], peer);
    f.original();
}
