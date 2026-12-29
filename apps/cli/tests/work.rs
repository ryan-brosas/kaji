#![cfg(all(feature = "inspect", feature = "author", target_os = "linux"))]
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

const RULE: &str = "def qualifies(points):\n    return points > 50\n";
const FILE: &str = "loyalty/rules.py";
const CREATE_FILE: &str = "loyalty/new_rule.py";
const CREATE_CONTENT: &str = "def qualifies(points):\n    return points >= 50\n";
const CREATE_CHECK: &str = "from loyalty.new_rule import qualifies\nassert [qualifies(x) for x in (49,50,51)] == [False,True,True]\n";

struct Repo {
    home: tempfile::TempDir,
    root: PathBuf,
}

fn replies(file: &str, answer: Value) -> Value {
    let code =
        format!(r#"{{ let f = kaji.file("{file}").await?; Ok(kaji.read_at(f, 1, 6).await?) }}"#);
    json!([
        {"text":"","calls":[["probe","fabric_exec",json!({"source":code}).to_string()]],"usage":[80,20],"interrupted":false},
        {"text":answer.to_string(),"calls":[],"usage":[130,40],"interrupted":false}
    ])
}

fn task(approved: bool) -> Value {
    json!({
        "goal":"Reward members with 50 or more points, including the threshold.",
        "files":["README.md", FILE, "check.py"], "editable":[FILE],
        "argv":["/usr/bin/python3","-B","check.py"],
        "models":{
            "route":"recorded",
            "lead":replies(FILE,json!({"file":FILE,"change":"Include equality in the comparison.","review":"Check both sides of the threshold."})),
            "edit":json!({"before":"points > 50","after":"points >= 50"}).to_string(),
            "reviewer":replies(FILE,json!({"approved":approved,"reason":"Reviewed the boundary at 50."}))
        }
    })
}

fn create_task() -> Value {
    let mut task = task(true);
    task["goal"] = json!("Create the missing qualification rule.");
    task["editable"] = json!([CREATE_FILE]);
    task["models"]["lead"] = replies(
        "check.py",
        json!({"file":CREATE_FILE,"change":"Implement the threshold rule.","review":"Check the boundary."}),
    );
    task["models"]["edit"] = json!({"content":CREATE_CONTENT}).to_string().into();
    task["models"]["reviewer"] = replies(
        CREATE_FILE,
        json!({"approved":true,"reason":"The new rule includes the threshold."}),
    );
    task
}

impl Repo {
    fn new() -> Self {
        Self::with_check(
            "from loyalty.rules import qualifies\nassert [qualifies(x) for x in (49,50,51)] == [False,True,True]\n",
            None,
        )
    }

    fn new_create() -> Self {
        Self::with_check(CREATE_CHECK, Some(CREATE_FILE))
    }

    fn with_check(check: &str, ignored: Option<&str>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("project");
        fs::create_dir_all(root.join("loyalty")).unwrap();
        fs::write(
            root.join("README.md"),
            "The previous qualifies(points) rule used points > 50.\n",
        )
        .unwrap();
        fs::write(root.join(FILE), RULE).unwrap();
        fs::write(root.join("check.py"), check).unwrap();
        if let Some(path) = ignored {
            fs::write(root.join(".gitignore"), format!("/{path}\n")).unwrap();
        }
        for args in [
            vec!["init", "-q"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-qm",
                "base",
            ],
        ] {
            assert!(
                Command::new("git")
                    .env_clear()
                    .current_dir(&root)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        Self { home, root }
    }

    fn git(&self, args: &[&str]) -> Vec<u8> {
        let out = Command::new("git")
            .env_clear()
            .current_dir(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    }

    fn call(&self, op: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .current_dir(&self.root)
            .args(["work", op])
            .arg(self.home.path().join("state"))
            .args(args)
            .output()
            .unwrap()
    }
    fn ok(&self, op: &str, args: &[&str]) -> Value {
        let result = self.call(op, args);
        assert!(
            result.status.success(),
            "{op} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }
    fn plan(&self, task: Value) -> String {
        self.plan_as("plan", task)
    }
    fn plan_as(&self, operation: &str, task: Value) -> String {
        let path = self.home.path().join("task.json");
        fs::write(&path, task.to_string()).unwrap();
        let plan = self.ok(operation, &[path.to_str().unwrap()]);
        if operation == "plan-files" {
            assert_eq!(plan["plan"]["edit_mode"], "files");
        } else if operation == "plan-batch" {
            assert_eq!(plan["plan"]["edit_mode"], "batch");
        } else if operation == "plan-create" {
            assert_eq!(plan["plan"]["edit_mode"], "create");
        } else {
            assert!(plan["plan"].get("edit_mode").is_none());
        }
        assert_eq!(plan, self.ok("show", &[]));
        assert_eq!(plan["events"], json!([]));
        assert!(!self.home.path().join("state/lead").exists());
        plan["authorization"].as_str().unwrap().to_owned()
    }
}

fn batch_task() -> Value {
    let mut plan = task(true);
    plan["models"]["edit"] = json!({"edits":[
        {"before":"points > 50","after":"points >= 50"},
        {"before":"qualifies(points)","after":"qualifies(points: int)"}
    ]})
    .to_string()
    .into();
    plan
}

#[test]
fn work_create_reviews_and_exports_the_new_file_without_changing_checkout() {
    let repo = Repo::new_create();
    let before = repo.git(&["status", "--porcelain=v2", "-z"]);
    assert!(before.is_empty());
    let auth = repo.plan_as("plan-create", create_task());
    let plan = repo.ok("show", &[]);
    assert_eq!(
        plan["plan"]["task"]["files"],
        json!(["README.md", FILE, "check.py"])
    );
    assert_eq!(plan["plan"]["task"]["editable"], json!([CREATE_FILE]));
    assert!(!repo.root.join(CREATE_FILE).exists());

    let reviewed = repo.ok("run", &[&auth]);
    let events = reviewed["events"].as_array().unwrap();
    assert_eq!(events[1]["lead"]["paths"], json!(["check.py"]));
    assert_eq!(events[1]["assignment"]["file"], CREATE_FILE);
    assert_eq!(events[3]["lines"], json!([1, 2]));
    assert_ne!(events[0]["session"], events[5]["session"]);
    assert_eq!(events[6]["reviewer"]["paths"], json!([CREATE_FILE]));
    assert_eq!(events[6]["verdict"]["approved"], true);
    let steps = reviewed["fix"]["steps"].as_array().unwrap();
    assert_eq!(steps[3]["step"], "baseline");
    assert_eq!(steps[3]["report"]["code"], 1);
    assert_eq!(steps[3]["report"]["success"], false);
    assert_eq!(steps[6]["step"], "candidate");
    assert_eq!(steps[6]["report"]["code"], 0);
    assert_eq!(steps[6]["report"]["success"], true);
    assert_eq!(
        steps[0]["proposal"]["required_absent"],
        json!([CREATE_FILE])
    );
    assert_eq!(reviewed, repo.ok("run", &[&auth]));
    assert!(!repo.call("patch", &[]).status.success());

    let patch = concat!(
        "diff --git a/loyalty/new_rule.py b/loyalty/new_rule.py\n",
        "new file mode 100644\n--- /dev/null\n+++ b/loyalty/new_rule.py\n",
        "@@ -0,0 +1,2 @@\n+def qualifies(points):\n+    return points >= 50\n",
    );
    assert_eq!(steps[0]["proposal"]["patch"], patch);
    let accepted = repo.ok("accept", &[reviewed["digest"].as_str().unwrap()]);
    assert_eq!(accepted, repo.ok("run", &[&auth]));
    let exported = repo.call("patch", &[]);
    assert!(exported.status.success() && exported.stderr.is_empty());
    assert_eq!(exported.stdout, patch.as_bytes());
    assert!(!repo.root.join(CREATE_FILE).exists());
    assert_eq!(fs::read_to_string(repo.root.join(FILE)).unwrap(), RULE);
    assert_eq!(
        fs::read_to_string(repo.root.join("check.py")).unwrap(),
        CREATE_CHECK
    );
    assert_eq!(repo.git(&["status", "--porcelain=v2", "-z"]), before);

    let repo = Repo::new_create();
    let mut incomplete = create_task();
    let raw = &mut incomplete["models"]["reviewer"][0]["calls"][0][2];
    *raw = Value::String(raw.as_str().unwrap().replace("1, 6", "1, 1"));
    let auth = repo.plan_as("plan-create", incomplete);
    let out = repo.call("run", &[&auth]);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("reviewer did not return the changed lines"),
        "{out:?}"
    );
    let stopped = repo.ok("show", &[]);
    assert_eq!(stopped["events"][3]["lines"], json!([1, 2]));
    assert!(
        stopped["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["stage"] != "reviewed")
    );
    assert!(!repo.call("patch", &[]).status.success());
    assert!(!repo.root.join(CREATE_FILE).exists());
}

#[test]
fn work_create_rejects_ignored_collisions_and_other_lead_targets() {
    let repo = Repo::new_create();
    let before = repo.git(&["status", "--porcelain=v2", "-z"]);
    let auth = repo.plan_as("plan-create", create_task());
    fs::write(repo.root.join(CREATE_FILE), "ignored local file\n").unwrap();
    assert_eq!(repo.git(&["status", "--porcelain=v2", "-z"]), before);
    let out = repo.call("run", &[&auth]);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(!repo.call("patch", &[]).status.success());
    assert_eq!(
        fs::read_to_string(repo.root.join(CREATE_FILE)).unwrap(),
        "ignored local file\n"
    );
    assert!(!repo.home.path().join("state/draft/fix").exists());

    let repo = Repo::new_create();
    let mut task = create_task();
    task["models"]["lead"] = replies(
        "check.py",
        json!({"file":"loyalty/other.py","change":"Implement the rule.","review":"Check it."}),
    );
    let auth = repo.plan_as("plan-create", task);
    for _ in 0..2 {
        let out = repo.call("run", &[&auth]);
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(!repo.home.path().join("state/draft").exists());
    }
    assert!(!repo.root.join(CREATE_FILE).exists());
    assert!(!repo.root.join("loyalty/other.py").exists());
    assert!(!repo.call("patch", &[]).status.success());
}

#[test]
fn work_batch_requires_review_of_both_edits_before_export() {
    let repo = Repo::new();
    let auth = repo.plan_as("plan-batch", batch_task());
    let reviewed = repo.ok("run", &[&auth]);
    assert_eq!(reviewed["events"][3]["lines"], json!([1, 2]));
    assert_eq!(reviewed, repo.ok("run", &[&auth]));
    assert!(!repo.call("patch", &[]).status.success());
    repo.ok("accept", &[reviewed["digest"].as_str().unwrap()]);
    let patch = repo.call("patch", &[]);
    assert!(patch.status.success());
    assert!(
        String::from_utf8(patch.stdout)
            .unwrap()
            .contains("+def qualifies(points: int):\n+    return points >= 50")
    );
    assert_eq!(fs::read_to_string(repo.root.join(FILE)).unwrap(), RULE);

    let repo = Repo::new();
    let mut incomplete = batch_task();
    let raw = &mut incomplete["models"]["reviewer"][0]["calls"][0][2];
    *raw = Value::String(raw.as_str().unwrap().replace("1, 6", "2, 1"));
    let auth = repo.plan_as("plan-batch", incomplete);
    let out = repo.call("run", &[&auth]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("changed lines"),
        "{out:?}"
    );
    assert!(!repo.call("patch", &[]).status.success());
}

#[test]
fn work_batch_cannot_be_selected_or_downgraded_by_the_model() {
    for (mode, reply) in [("plan", batch_task()), ("plan-batch", task(true))] {
        let repo = Repo::new();
        let auth = repo.plan_as(mode, reply);
        for _ in 0..2 {
            let out = repo.call("run", &[&auth]);
            assert!(!out.status.success());
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("no usable reply"),
                "{out:?}"
            );
            assert!(!repo.home.path().join("state/draft/fix").exists());
        }
    }
}

#[test]
fn withdrawing_a_plan_prevents_late_authorization_after_restart() {
    let repo = Repo::new();
    let auth = repo.plan(task(true));
    assert!(!repo.call("cancel", &["wrong"]).status.success());
    let cancelled = repo.ok("cancel", &[&auth]);
    assert_eq!(cancelled["events"], json!([{"stage":"cancelled"}]));
    assert_eq!(repo.ok("cancel", &[&auth]), cancelled);
    assert!(!repo.call("run", &[&auth]).status.success());
    assert_eq!(repo.ok("show", &[]), cancelled);
    for child in ["lead", "draft", "reviewer"] {
        assert!(!repo.home.path().join("state").join(child).exists());
    }
    assert_eq!(fs::read_to_string(repo.root.join(FILE)).unwrap(), RULE);
}

#[test]
fn one_task_investigates_edits_tests_and_delegates_before_acceptance() {
    let repo = Repo::new();
    // Replay the shape of a live investigation on a different package.
    // The model reads two files in parallel and a third in the same program.
    let source = r#"let a = kaji.file("README.md").await?;
let b = kaji.file("check.py").await?;
let c = kaji.file("loyalty/rules.py").await?;
let mut out = kaji.collector(3)?;
for lane in kaji.join2(kaji.read_at(a, 1, 64), kaji.read_at(b, 1, 64)).await? {
    match lane { Ok(p) => out.push(p)?, Err(e) => return Err(e) }
}
out.push(kaji.read_at(c, 1, 64).await?)?;
Ok(out)"#;
    let mut plan = task(true);
    plan["editable"] = json!(["README.md", FILE]);
    plan["models"]["lead"][0]["calls"][0][2] = Value::String(json!({"source":source}).to_string());
    let auth = repo.plan(plan);
    assert!(!repo.call("run", &["stale"]).status.success());
    let report = repo.ok("run", &[&auth]);
    let events = report["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| e["stage"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "investigating",
            "assigned",
            "drafted",
            "proposed",
            "verified",
            "reviewing",
            "reviewed"
        ]
    );
    assert_ne!(events[0]["session"], events[5]["session"]);
    assert_eq!(events[1]["assignment"]["file"], FILE);
    assert_eq!(
        events[1]["lead"]["paths"],
        json!(["README.md", "check.py", FILE])
    );
    assert_eq!(events[6]["reviewer"]["paths"], json!([FILE]));
    for (i, role) in [(1, "lead"), (6, "reviewer")] {
        let child = &events[i][role];
        assert_eq!(child["session"], events[i - 1]["session"]);
        assert_eq!(child["attempts"], 2);
        assert_eq!(child["input_tokens"], 210);
    }
    assert_eq!(report["fix"]["digest"], events[4]["digest"]);
    assert_eq!(events[6]["verdict"]["approved"], true);
    assert!(!repo.call("cancel", &[&auth]).status.success());
    assert_eq!(repo.ok("run", &[&auth]), report);
    assert!(!repo.call("patch", &[]).status.success());
    assert!(!repo.call("accept", &[&auth]).status.success());
    let digest = report["digest"].as_str().unwrap();
    let accepted = repo.ok("accept", &[digest]);
    assert_eq!(accepted, repo.ok("accept", &[digest]));
    assert!(!repo.call("discard", &[digest]).status.success());
    assert_eq!(accepted, repo.ok("run", &[&auth]));
    let patch = repo.call("patch", &[]);
    assert!(patch.status.success());
    assert!(
        String::from_utf8(patch.stdout)
            .unwrap()
            .contains("+    return points >= 50")
    );
    assert_eq!(fs::read_to_string(repo.root.join(FILE)).unwrap(), RULE);
}

#[test]
fn independent_review_can_withhold_a_tested_patch() {
    let repo = Repo::new();
    let auth = repo.plan(task(false));
    let report = repo.ok("run", &[&auth]);
    assert_eq!(report["events"][6]["verdict"]["approved"], false);
    assert!(
        !repo
            .call("accept", &[report["digest"].as_str().unwrap()])
            .status
            .success()
    );
    assert!(!repo.call("patch", &[]).status.success());
}

#[test]
fn discard_after_either_verdict_is_final_and_preserves_the_checkout() {
    for approved in [true, false] {
        let repo = Repo::new();
        let auth = repo.plan(task(approved));
        let report = repo.ok("run", &[&auth]);
        let digest = report["digest"].as_str().unwrap();
        let tree = repo.home.path().join("state/draft/fix/tree");
        assert!(!repo.call("discard", &[&auth]).status.success());
        assert_eq!(report, repo.ok("show", &[]));
        assert!(tree.is_dir());

        fs::write(repo.root.join(FILE), "my new work").unwrap();
        let done = repo.ok("discard", &[digest]);
        assert_eq!(done["events"][7]["stage"], "discarding");
        assert_eq!(done["events"][8]["stage"], "discarded");
        assert_eq!(done["events"][8]["digest"], done["fix"]["digest"]);
        assert_eq!(done["fix"]["steps"][8]["step"], "cleaned");
        assert!(!tree.exists());
        assert!(!repo.call("accept", &[digest]).status.success());
        assert!(!repo.call("patch", &[]).status.success());
        assert_eq!(done, repo.ok("discard", &[digest]));
        assert_eq!(done, repo.ok("run", &[&auth]));
        assert_eq!(fs::read(repo.root.join(FILE)).unwrap(), b"my new work");
    }
}

#[test]
fn discard_preserves_unexpected_files_and_retries_cleanup_once() {
    let repo = Repo::new();
    let auth = repo.plan(task(true));
    let report = repo.ok("run", &[&auth]);
    let digest = report["digest"].as_str().unwrap();
    let tree = repo.home.path().join("state/draft/fix/tree");
    let extra = tree.join("extra");
    fs::write(&extra, "keep me").unwrap();
    assert!(!repo.call("discard", &[digest]).status.success());
    assert_eq!(fs::read_to_string(&extra).unwrap(), "keep me");
    let pending = repo.ok("show", &[]);
    assert_eq!(pending["events"][7]["stage"], "discarding");
    assert_eq!(pending["fix"]["steps"][7]["step"], "discarded");
    assert!(!repo.call("accept", &[digest]).status.success());
    assert!(!repo.call("discard", &["stale"]).status.success());
    assert_eq!(pending, repo.ok("run", &[&auth]));
    fs::remove_file(extra).unwrap();
    let done = repo.ok("discard", &[digest]);
    assert!(!tree.exists());
    assert_eq!(done["fix"]["revision"], 9);
    assert_eq!(done, repo.ok("discard", &[digest]));
}

#[test]
fn changing_source_or_naming_an_unread_target_cannot_create_a_draft() {
    let repo = Repo::new();
    let auth = repo.plan(task(true));
    fs::write(repo.root.join(FILE), "drift").unwrap();
    assert!(!repo.call("run", &[&auth]).status.success());
    assert!(!repo.home.path().join("state/lead").exists());
    fs::write(repo.root.join(FILE), RULE).unwrap();
    assert!(!repo.call("run", &[&auth]).status.success());
    let repo = Repo::new();
    let mut plan = task(true);
    plan["models"]["lead"] = replies(
        "README.md",
        json!({"file":FILE,"change":"include 50","review":"check"}),
    );
    let auth = repo.plan(plan);
    for _ in 0..2 {
        let out = repo.call("run", &[&auth]);
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("uninspected"),
            "{out:?}"
        );
        assert!(!repo.home.path().join("state/draft").exists());
    }
}

#[test]
fn folded_guest_reads_cannot_authorize_an_assignment_or_review() {
    for (role, reason) in [("lead", "uninspected"), ("reviewer", "changed lines")] {
        let repo = Repo::new();
        let mut task = task(true);
        let steps = task["models"][role].as_array_mut().unwrap();
        let mut next = replies("README.md", Value::Null)[0].take();
        next["calls"][0][0] = "check".into();
        steps.insert(1, next);
        // Both reads succeed. Only the second exchange fits beside the task.
        for step in &mut steps[..2] {
            let raw = &mut step["calls"][0][2];
            let mut call: Value = serde_json::from_str(raw.as_str().unwrap()).unwrap();
            call["source"] = format!(
                "{} //{}",
                call["source"].as_str().unwrap(),
                "x".repeat(1850)
            )
            .into();
            *raw = call.to_string().into();
        }
        let auth = repo.plan(task);
        for _ in 0..2 {
            let output = repo.call("run", &[&auth]);
            assert!(!output.status.success());
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(reason),
                "{output:?}"
            );
            assert_eq!(repo.ok("usage", &[])[role]["reservations"], 3);
            assert!(!repo.call("patch", &[]).status.success());
        }
    }
}

#[test]
fn returning_only_the_unchanged_header_cannot_approve_the_edit() {
    let repo = Repo::new();
    let mut plan = task(true);
    let raw = &mut plan["models"]["reviewer"][0]["calls"][0][2];
    *raw = Value::String(raw.as_str().unwrap().replace("1, 6", "1, 1"));
    let auth = repo.plan(plan);
    let out = repo.call("run", &[&auth]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("changed lines"),
        "{out:?}"
    );
    assert!(!repo.call("patch", &[]).status.success());
}

#[test]
fn a_discarded_candidate_cannot_record_an_acceptance_intent() {
    let repo = Repo::new();
    let auth = repo.plan(task(true));
    let reviewed = repo.ok("run", &[&auth]);
    let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .current_dir(&repo.root)
        .args(["fix", "discard"])
        .arg(repo.home.path().join("state/draft/fix"))
        .arg(reviewed["fix"]["digest"].as_str().unwrap())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        !repo
            .call("accept", &[reviewed["digest"].as_str().unwrap()])
            .status
            .success()
    );
    let digest = reviewed["digest"].as_str().unwrap();
    assert!(!repo.call("discard", &[digest]).status.success());
    assert_eq!(repo.ok("show", &[])["events"], reviewed["events"]);
}

fn multi_task(guest: bool) -> Value {
    let mut t = task(true);
    t["editable"] = json!([FILE, "README.md"]);
    t["argv"] = json!([
        "/usr/bin/python3",
        "-B",
        "-c",
        "import check; from pathlib import Path; assert 'points >= 50' in Path('README.md').read_text()"
    ]);
    let both = |answer: Value| {
        if guest {
            let code = format!(
                r#"{{
              let a = kaji.file("{FILE}").await?;
              let b = kaji.file("README.md").await?;
              Ok([kaji.read_at(a,1,3).await?,kaji.read_at(b,1,1).await?])
            }}"#
            );
            return json!([
                {"text":"","calls":[["probe","fabric_exec",json!({"source":code}).to_string()]],"usage":[80,20],"interrupted":false},
                {"text":answer.to_string(),"calls":[],"usage":[130,40],"interrupted":false}
            ]);
        }
        json!([
            {"text":"","calls":[["a","grep",r#"{"query":"def qualifies"}"#],["b","grep",r#"{"query":"The previous"}"#]],"usage":[80,20],"interrupted":false},
            {"text":"","calls":[["c","read",r#"{"handle":"$hit:0","count":3}"#],["d","read",r#"{"handle":"$hit:1","count":1}"#]],"usage":[70,30],"interrupted":false},
            {"text":answer.to_string(),"calls":[],"usage":[130,40],"interrupted":false}
        ])
    };
    t["models"]["lead"] = both(
        json!({"files":[FILE,"README.md"],"change":"Include the threshold in code and documentation.","review":"Check equality in both files."}),
    );
    t["models"]["reviewer"] = both(json!({"approved":true,"reason":"Both include equality."}));
    let edit = json!({"before":"points > 50","after":"points >= 50"});
    t["models"]["edit"] = json!({"files":[[edit],[edit]]}).to_string().into();
    t
}

#[test]
fn delegated_multi_file_review_requires_fresh_evidence_for_every_file_in_both_modes() {
    for guest in [false, true] {
        let repo = Repo::new();
        let auth = repo.plan_as("plan-files", multi_task(guest));
        let empty = repo.ok("usage", &[]);
        assert_eq!(empty["total"]["reservations"], 0);
        assert!(
            empty["lead"].is_null() && empty["editor"].is_null() && empty["reviewer"].is_null()
        );
        let result = repo.ok("run", &[&auth]);
        assert_eq!(result, repo.ok("run", &[&auth]));
        let events = &result["events"];
        assert_eq!(events[1]["assignment"]["files"], json!([FILE, "README.md"]));
        assert_eq!(events[3]["lines"], json!([2, 2]));
        assert_eq!(events[3]["additional_lines"], json!([[1, 1]]));
        assert_eq!(events[6]["reviewer"]["paths"], json!(["README.md", FILE]));
        let usage = repo.ok("usage", &[]);
        let (slots, input, output) = if guest {
            (2, "420", "120")
        } else {
            (3, "560", "180")
        };
        for role in ["lead", "reviewer"] {
            assert_eq!(usage[role]["reservations"], slots);
            assert_eq!(usage[role]["missing_reports"], 0);
        }
        assert_eq!(usage["editor"]["missing_reports"], 1);
        assert_eq!(
            usage["total"],
            json!({
                "cache":{"classified_reports":0,"disputed_reports":0,"cached_tokens":"0","uncached_tokens":"0","unclassified_tokens":input},
                "reservations":slots*2+1,"missing_reports":1,"input_tokens":input,"output_tokens":output,
                "outstanding":0,"reconciliation_required":0
            })
        );
        assert_eq!(usage["recorded"], true);
        assert_eq!(usage["reserved_microusd"], "0");
        for private in [
            "equality",
            "README",
            "points",
            "authorization",
            "session",
            "digest",
            FILE,
        ] {
            assert!(!usage.to_string().contains(private), "{usage}");
        }
        assert!(!repo.call("patch", &[]).status.success());
        repo.ok("accept", &[result["digest"].as_str().unwrap()]);
        assert_eq!(repo.ok("usage", &[]), usage);
        let patch = repo.call("patch", &[]);
        assert!(patch.status.success());
        assert_eq!(
            String::from_utf8(patch.stdout)
                .unwrap()
                .matches("points >= 50")
                .count(),
            2
        );
        assert_eq!(fs::read_to_string(repo.root.join(FILE)).unwrap(), RULE);
        assert!(
            !fs::read_to_string(repo.root.join("README.md"))
                .unwrap()
                .contains("points >=")
        );
    }
}

#[test]
fn delegated_edits_cannot_omit_or_reorder_disclosures_or_bypass_review() {
    for scenario in ["narrow", "reordered", "lead", "reviewer"] {
        let repo = Repo::new();
        let mut t = multi_task(true);
        match scenario {
            "narrow" => t["models"]["lead"] = task(true)["models"]["lead"].clone(),
            "reordered" => t["editable"] = json!(["README.md", FILE]),
            "lead" => t["models"]["lead"][0] = task(true)["models"]["lead"][0].clone(),
            "reviewer" => t["models"]["reviewer"] = task(true)["models"]["reviewer"].clone(),
            _ => unreachable!(),
        }
        let auth = repo.plan_as("plan-files", t);
        let result = repo.call("run", &[&auth]);
        assert!(!result.status.success(), "{scenario}");
        if scenario == "reviewer" {
            assert!(String::from_utf8_lossy(&result.stderr).contains("changed lines"));
        } else {
            assert!(!repo.home.path().join("state/draft").exists());
        }
        assert!(!repo.call("patch", &[]).status.success());
    }
    let repo = Repo::new();
    let auth = repo.plan_as("plan-batch", multi_task(true));
    assert!(!repo.call("run", &[&auth]).status.success());
    assert!(!repo.home.path().join("state/draft").exists());
}

#[test]
fn file_count_is_checked_before_authorizing_multi_file_work() {
    let repo = Repo::new();
    let path = repo.home.path().join("task.json");
    for files in [
        json!([FILE]),
        json!([FILE, FILE]),
        json!([FILE, "README.md", "a", "b", "c"]),
    ] {
        let mut input = multi_task(false);
        input["editable"] = files;
        fs::write(&path, input.to_string()).unwrap();
        let out = repo.call("plan-files", &[path.to_str().unwrap()]);
        assert!(!out.status.success());
        if input["editable"].as_array().unwrap().len() != 2 {
            assert!(String::from_utf8_lossy(&out.stderr).contains("two to four"));
        }
        assert!(!repo.home.path().join("state").exists());
    }
}

mod team_budget {
    use super::*;
    use kaji_runtime::fix::team;
    use std::{
        os::unix::fs::PermissionsExt,
        path::Path,
        process::{Child, Stdio},
        thread,
        time::{Duration, Instant},
    };

    struct Supervisor {
        child: Child,
        stdout: tempfile::NamedTempFile,
        stderr: tempfile::NamedTempFile,
    }

    impl Supervisor {
        fn start(repo: &Repo, auth: &str) -> Self {
            let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
            command
                .env_clear()
                .current_dir(&repo.root)
                .args(["work", "supervise"])
                .arg(repo.home.path().join("state"))
                .arg(auth);
            Self::spawn(command)
        }

        fn start_board(board: &Path, members: [(&Repo, &str); 2]) -> Self {
            let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
            command
                .env_clear()
                .current_dir(&members[0].0.root)
                .args(["work", "supervise-board"])
                .arg(board);
            for (repo, auth) in members {
                command.arg(repo.home.path().join("state")).arg(auth);
            }
            Self::spawn(command)
        }

        fn spawn(mut command: Command) -> Self {
            let stdout = tempfile::NamedTempFile::new().unwrap();
            let stderr = tempfile::NamedTempFile::new().unwrap();
            let child = command
                .stdout(Stdio::from(stdout.reopen().unwrap()))
                .stderr(Stdio::from(stderr.reopen().unwrap()))
                .spawn()
                .unwrap();
            Self {
                child,
                stdout,
                stderr,
            }
        }

        fn waiting(&mut self, expected: &str) {
            self.announced(expected);
            assert!(fs::read(self.stdout.path()).unwrap().is_empty());
        }

        fn announced(&mut self, expected: &str) {
            assert_eq!(
                self.line(self.stderr.path().to_owned()),
                expected.as_bytes()
            );
        }

        fn first_line(&mut self) -> Vec<u8> {
            self.line(self.stdout.path().to_owned())
        }

        fn line(&mut self, path: PathBuf) -> Vec<u8> {
            let deadline = Instant::now() + Duration::from_secs(45);
            loop {
                let data = fs::read(&path).unwrap();
                assert!(
                    self.child.try_wait().unwrap().is_none(),
                    "early exit, stderr {:?}",
                    fs::read_to_string(self.stderr.path())
                );
                if data.ends_with(b"\n") {
                    assert_eq!(data.iter().filter(|&&b| b == b'\n').count(), 1);
                    return data;
                }
                assert!(Instant::now() < deadline, "supervisor did not emit a line");
                thread::sleep(Duration::from_millis(10));
            }
        }

        fn signal(&mut self, signal: &str) {
            // This unreaped child retains its PID even if it exits before kill.
            assert!(self.child.try_wait().unwrap().is_none());
            assert!(
                Command::new("kill")
                    .args([signal, &self.child.id().to_string()])
                    .status()
                    .unwrap()
                    .success()
            );
        }

        fn finish(&mut self, timeout: Duration) -> Output {
            let deadline = Instant::now() + timeout;
            let status = loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    break status;
                }
                assert!(Instant::now() < deadline, "supervisor did not exit");
                thread::sleep(Duration::from_millis(10));
            };
            Output {
                status,
                stdout: fs::read(self.stdout.path()).unwrap(),
                stderr: fs::read(self.stderr.path()).unwrap(),
            }
        }
    }

    impl Drop for Supervisor {
        fn drop(&mut self) {
            if self.child.try_wait().ok().flatten().is_none() {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }

    fn send(dir: &Path, actor: &str, action: Value) {
        let current = team::show(dir).unwrap();
        let req = json!({"id":format!("step-{}",current.revision),"actor":actor,
            "board":current.board,"expected":current.revision,"action":action});
        team::send(dir, serde_json::from_value(req).unwrap()).unwrap();
    }

    fn assert_result(line: &[u8], index: usize, digest: &str) {
        assert!(line.ends_with(b"\n"));
        assert!(!line[..line.len() - 1].iter().any(u8::is_ascii_whitespace));
        assert_eq!(
            serde_json::from_slice::<Value>(line).unwrap(),
            json!({"index":index,"status":"reviewed","digest":digest})
        );
    }

    fn assert_reviewed(repo: &Repo, pending: &Value, reviewed: &Value, reservations: u64) {
        let events = reviewed["events"].as_array().unwrap();
        let prior = pending["events"].as_array().unwrap();
        assert_eq!(&events[..prior.len()], prior.as_slice());
        let stages: Vec<_> = events[prior.len()..]
            .iter()
            .map(|event| event["stage"].as_str().unwrap())
            .collect();
        assert_eq!(
            stages,
            ["team_approved", "verified", "reviewing", "reviewed"]
        );
        assert_eq!(events.last().unwrap()["verdict"]["approved"], true);
        let steps = reviewed["fix"]["steps"].as_array().unwrap();
        for step in ["testing_base", "baseline", "testing_candidate", "candidate"] {
            assert_eq!(steps.iter().filter(|s| s["step"] == step).count(), 1);
        }
        assert_eq!(repo.ok("usage", &[])["total"]["reservations"], reservations);
        assert!(!repo.call("patch", &[]).status.success());
        assert_eq!(fs::read_to_string(repo.root.join(FILE)).unwrap(), RULE);
    }

    fn board(dir: &Path) {
        board_with_limits(dir, 17, 1);
    }

    fn board_with_limits(dir: &Path, requests: u32, verifications: u32) {
        let graph = json!({"id":"test","lead":"lee","peers":["ada","bob","cy"],"attempts":4,
            "verifications":{"total":verifications,"concurrent":verifications},
            "tasks":[{"id":"left","requires":[],"reviewer":"bob"},{"id":"right","requires":[]},
                     {"id":"followup","requires":["left"]}]});
        team::create(dir, serde_json::from_value(graph).unwrap()).unwrap();
        send(
            dir,
            "lee",
            json!({"type":"limit_models","budget":{"requests":requests,"cost_microusd":0}}),
        );
        send(dir, "ada", json!({"type":"claim","task":"left"}));
        send(dir, "bob", json!({"type":"claim","task":"right"}));
    }

    fn prepare(repo: &Repo, dir: &Path, name: &str, task: Value) -> String {
        prepare_with(repo, dir, name, task, &[])
    }

    fn prepare_with(repo: &Repo, dir: &Path, name: &str, task: Value, flags: &[&str]) -> String {
        prepare_with_mode(repo, dir, name, task, flags, "plan-files")
    }

    fn prepare_with_mode(
        repo: &Repo,
        dir: &Path,
        name: &str,
        task: Value,
        flags: &[&str],
        operation: &str,
    ) -> String {
        let path = repo.home.path().join("task.json");
        fs::write(&path, task.to_string()).unwrap();
        let mut args = vec![
            path.to_str().unwrap(),
            "--team",
            dir.to_str().unwrap(),
            name,
        ];
        args.extend_from_slice(flags);
        let plan = repo.ok(operation, &args);
        assert_eq!(plan["plan"]["team"]["task"], name);
        assert_eq!(plan["plan"]["team"]["epoch"], 1);
        assert_eq!(
            plan["plan"]["edit_mode"],
            if operation == "plan-create" {
                "create"
            } else {
                "files"
            }
        );
        plan["authorization"].as_str().unwrap().to_owned()
    }

    fn propose(
        repo: &Repo,
        dir: &Path,
        name: &str,
        actor: &str,
        guest: bool,
    ) -> (String, Value, u64) {
        let auth = prepare_with(repo, dir, name, multi_task(guest), &["--await-approval"]);
        let pending = repo.ok("run", &[&auth]);
        let proposal = pending["events"].as_array().unwrap().last().unwrap();
        assert_eq!(proposal["stage"], "proposed");
        send(
            dir,
            actor,
            json!({"type":"plan","task":name,"epoch":1,"text":"Verify both changes",
                "fix_dir":repo.home.path().join("state/draft/fix"),"digest":proposal["digest"]}),
        );
        (auth, pending, team::show(dir).unwrap().revision)
    }

    fn refused(repo: &Repo, auth: &str, reason: &str) {
        let result = repo.call("run", &[auth]);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(reason),
            "{result:?}"
        );
        assert!(!repo.home.path().join("state/lead").exists());
        assert_eq!(repo.ok("show", &[])["events"], json!([]));
    }

    #[test]
    fn one_team_budget_covers_both_modes_and_reopens_without_a_second_reservation() {
        let first = Repo::new();
        let second = Repo::new();
        let dir = first.home.path().join("board");
        board(&dir);
        let a = prepare(&first, &dir, "left", multi_task(false));
        let b = prepare(&second, &dir, "right", multi_task(true));
        assert_eq!(team::show(&dir).unwrap().revision, 4);
        let done = first.ok("run", &[&a]);
        assert_eq!(first.ok("run", &[&a]), done);
        refused(&second, &b, "model budget exhausted");
        let view = serde_json::to_value(team::show(&dir).unwrap()).unwrap();
        assert_eq!(view["revision"], 5);
        assert_eq!(
            view["remaining_models"],
            json!({"requests":0,"cost_microusd":0})
        );
        assert_eq!(view["log"][3]["action"]["type"], "reserve_models");
        assert!(!view.to_string().contains("loyalty"));
        assert!(!view.to_string().contains(&a));
        let replacement = Repo::new();
        let other = prepare(&replacement, &dir, "left", multi_task(true));
        refused(&replacement, &other, "claim already funded");
        send(
            &dir,
            "lee",
            json!({"type":"release","task":"left","epoch":1}),
        );
        let digest = done["digest"].as_str().unwrap();
        assert!(!first.call("accept", &[digest]).status.success());
        first.ok("discard", &[digest]);
        assert_eq!(
            team::show(&dir).unwrap().remaining_models.unwrap().requests,
            0
        );
    }

    #[test]
    fn one_funded_proposal_waits_for_approval_and_completes_the_same_team_task() {
        funded_proposal_waits_for_approval(false);
    }

    #[test]
    fn one_funded_create_waits_for_approval_and_completes_the_same_team_task() {
        funded_proposal_waits_for_approval(true);
    }

    fn funded_proposal_waits_for_approval(create: bool) {
        let repo = if create {
            Repo::new_create()
        } else {
            Repo::new()
        };
        let dir = repo.home.path().join("board");
        let fix = repo.home.path().join("state/draft/fix");
        board(&dir);
        let (operation, task) = if create {
            ("plan-create", create_task())
        } else {
            ("plan-files", multi_task(true))
        };
        let auth = prepare_with_mode(&repo, &dir, "left", task, &["--await-approval"], operation);
        let run = || repo.ok("run", &[&auth]);
        let show = || team::show(&dir).unwrap();
        let pending = run();
        assert_eq!(pending["plan"]["team"]["await_approval"], true);
        let proposal = pending["events"].as_array().unwrap().last().unwrap();
        assert_eq!(proposal["stage"], "proposed");
        assert_eq!(pending["fix"]["digest"], proposal["digest"]);
        assert_eq!(
            pending["fix"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|step| step["step"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["preparing", "proposed"]
        );
        assert_eq!(run()["events"], pending["events"]);
        assert_eq!(show().remaining_models.unwrap().requests, 0);

        let text = if create {
            "Verify the new file"
        } else {
            "Verify both threshold changes"
        };
        send(
            &dir,
            "ada",
            json!({"type":"plan","task":"left","epoch":1,
            "text":text,"fix_dir":fix,"digest":proposal["digest"]}),
        );
        let plan = show().revision;
        assert_eq!(run(), pending);
        assert_eq!(show().verifications.unwrap().remaining, 1);
        assert!(!repo.home.path().join("state/reviewer").exists());
        send(
            &dir,
            "lee",
            json!({"type":"approve","task":"left","epoch":1,"plan":plan}),
        );
        assert_eq!(show().verifications.unwrap().active, [plan]);
        let reviewed = run();
        assert_reviewed(&repo, &pending, &reviewed, 5);
        assert_eq!(
            reviewed["events"][pending["events"].as_array().unwrap().len()]["plan"],
            plan
        );
        let review = reviewed["events"].as_array().unwrap().last().unwrap();
        assert_eq!(review["stage"], "reviewed");
        assert_eq!(review["verdict"]["approved"], true);
        if create {
            assert_eq!(review["reviewer"]["paths"], json!([CREATE_FILE]));
            assert!(!repo.root.join(CREATE_FILE).exists());
        }
        assert_eq!(reviewed, run());
        let accepted = repo.ok("accept", &[reviewed["digest"].as_str().unwrap()]);
        let digest = &accepted["fix"]["digest"];
        let decision =
            |kind| json!({"type":kind,"task":"left","epoch":1,"plan":plan,"digest":digest});
        send(&dir, "ada", decision("request_review"));
        let slots = show().verifications.unwrap();
        assert!(slots.active.is_empty());
        assert_eq!(slots.remaining, 0);
        send(&dir, "bob", decision("review"));
        assert_eq!(show().tasks["followup"].status, team::Status::Blocked);
        send(
            &dir,
            "ada",
            json!({"type":"complete","task":"left","epoch":1,"fix_dir":fix,"digest":digest}),
        );
        let done = show();
        let receipt = done.tasks["left"].completion.as_ref().unwrap();
        assert_eq!(receipt.session, proposal["session"]);
        assert_eq!(receipt.digest, *digest);
        assert_eq!(done.tasks["followup"].status, team::Status::Ready);
        assert_eq!(repo.ok("usage", &[])["total"]["reservations"], 5);
    }

    #[test]
    fn supervise_board_advances_a_later_proposal_and_recovers_after_interrupt() {
        let left = Repo::new();
        let right = Repo::new();
        let dir = left.home.path().join("board");
        board_with_limits(&dir, 34, 2);
        let board_view = || serde_json::to_value(team::show(&dir).unwrap()).unwrap();
        let (left_auth, pending_left, left_plan) = propose(&left, &dir, "left", "ada", false);
        let (right_auth, pending_right, right_plan) = propose(&right, &dir, "right", "bob", true);
        let left_usage = left.ok("usage", &[]);
        let start = || {
            Supervisor::start_board(
                &dir,
                [(&left, left_auth.as_str()), (&right, right_auth.as_str())],
            )
        };
        let banner = "watching 2 recorded proposals\n";
        let mut watcher = start();
        watcher.waiting(banner);
        let second = start().finish(Duration::from_secs(10));
        assert!(!second.status.success() && second.stdout.is_empty());
        send(
            &dir,
            "lee",
            json!({"type":"approve","task":"right","epoch":1,"plan":right_plan}),
        );
        let approved_right = board_view();
        let first_line = watcher.first_line();
        let reviewed_right = right.ok("show", &[]);
        assert_result(&first_line, 1, reviewed_right["digest"].as_str().unwrap());
        let right_usage = right.ok("usage", &[]);
        assert_eq!(right_usage["total"]["reservations"], 5);
        assert_eq!(left.ok("show", &[]), pending_left);
        assert_eq!(left.ok("usage", &[]), left_usage);
        assert_eq!(board_view(), approved_right);

        watcher.signal("-TERM");
        let stopped = watcher.finish(Duration::from_secs(10));
        assert_eq!(stopped.status.code(), Some(143), "{stopped:?}");
        assert_eq!(stopped.stderr, banner.as_bytes());
        assert_eq!(stopped.stdout, first_line);
        let mut resumed = start();
        resumed.announced(banner);
        let replayed = resumed.first_line();
        assert_result(&replayed, 1, reviewed_right["digest"].as_str().unwrap());
        assert_eq!(right.ok("show", &[]), reviewed_right);
        assert_eq!(right.ok("usage", &[]), right_usage);
        assert_eq!(left.ok("show", &[]), pending_left);
        assert_eq!(left.ok("usage", &[]), left_usage);
        assert_eq!(board_view(), approved_right);

        send(
            &dir,
            "lee",
            json!({"type":"approve","task":"left","epoch":1,"plan":left_plan}),
        );
        let done = resumed.finish(Duration::from_secs(45));
        assert!(done.status.success(), "{done:?}");
        assert_eq!(done.stderr, banner.as_bytes());
        let reviewed_left = left.ok("show", &[]);
        let lines: Vec<_> = done.stdout.split_inclusive(|&b| b == b'\n').collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], replayed.as_slice());
        assert_result(lines[1], 0, reviewed_left["digest"].as_str().unwrap());
        assert_eq!(right.ok("show", &[]), reviewed_right);
        assert_eq!(right.ok("usage", &[]), right_usage);
        for (repo, pending, reviewed, reservations) in [
            (&left, &pending_left, &reviewed_left, 7),
            (&right, &pending_right, &reviewed_right, 5),
        ] {
            assert_reviewed(repo, pending, reviewed, reservations);
        }
        let board = team::show(&dir).unwrap();
        for name in ["left", "right"] {
            assert_eq!(board.tasks[name].status, team::Status::Approved);
            assert!(board.tasks[name].completion.is_none());
        }
        let budget = board.remaining_models.unwrap();
        assert_eq!((budget.requests, budget.cost_microusd), (0, 0));
        let slots = board.verifications.unwrap();
        assert_eq!(slots.remaining, 0);
        assert_eq!(slots.active, [right_plan, left_plan]);

        // A terminal decision for one task must not swallow a sibling receipt.
        left.ok("discard", &[reviewed_left["digest"].as_str().unwrap()]);
        let partial = start().finish(Duration::from_secs(10));
        assert_eq!(partial.status.code(), Some(1));
        let lines: Vec<_> = partial.stdout.split_inclusive(|&b| b == b'\n').collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            serde_json::from_slice::<Value>(lines[0]).unwrap(),
            json!({"index":0,"status":"blocked"})
        );
        assert_eq!(lines[1], replayed.as_slice());
        assert_eq!(right.ok("usage", &[]), right_usage);
    }

    #[test]
    fn supervise_boards_resumes_each_private_list_after_interruption() {
        let left = Repo::new();
        let right = Repo::new();
        for repo in [&left, &right] {
            fs::set_permissions(repo.home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let left_dir = left.home.path().join("board");
        let right_dir = right.home.path().join("board");
        board(&left_dir);
        board(&right_dir);
        let (left_auth, pending_left, left_plan) = propose(&left, &left_dir, "left", "ada", false);
        let (right_auth, pending_right, right_plan) =
            propose(&right, &right_dir, "right", "bob", true);
        let left_board = team::show(&left_dir).unwrap().board;
        let right_board = team::show(&right_dir).unwrap().board;
        assert_ne!(left_board, right_board);
        let left_view = serde_json::to_value(team::show(&left_dir).unwrap()).unwrap();
        let left_usage = left.ok("usage", &[]);

        let left_list = tempfile::NamedTempFile::new_in(left.home.path()).unwrap();
        let right_list = tempfile::NamedTempFile::new_in(right.home.path()).unwrap();
        for (list, repo, dir, auth) in [
            (&left_list, &left, &left_dir, &left_auth),
            (&right_list, &right, &right_dir, &right_auth),
        ] {
            assert!(list.path().is_absolute());
            fs::write(
                list.path(),
                json!({"board":dir,"proposals":[{
                    "dir":repo.home.path().join("state"),"authorization":auth
                }]})
                .to_string(),
            )
            .unwrap();
            fs::set_permissions(list.path(), fs::Permissions::from_mode(0o600)).unwrap();
        }
        let left_list_before = fs::read(left_list.path()).unwrap();
        let start = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
            command
                .env_clear()
                .current_dir(left.home.path())
                .args(["work", "supervise-boards"])
                .arg(left_list.path())
                .arg(right_list.path());
            Supervisor::spawn(command)
        };
        let assert_board_result = |line: &[u8], board: &str, digest: &str| {
            assert!(line.ends_with(b"\n"));
            assert_eq!(
                serde_json::from_slice::<Value>(line).unwrap(),
                json!({"board":board,"index":0,"status":"reviewed","digest":digest})
            );
        };

        let banner = "watching 2 recorded boards\n";
        let mut watcher = start();
        watcher.waiting(banner);
        assert_eq!(right.ok("show", &[]), pending_right);
        send(
            &right_dir,
            "lee",
            json!({"type":"approve","task":"right","epoch":1,"plan":right_plan}),
        );
        let second_line = watcher.first_line();
        let reviewed_right = right.ok("show", &[]);
        assert_board_result(
            &second_line,
            &right_board,
            reviewed_right["digest"].as_str().unwrap(),
        );
        let right_usage = right.ok("usage", &[]);
        assert_eq!(left.ok("show", &[]), pending_left);
        assert_eq!(left.ok("usage", &[]), left_usage);
        assert_eq!(
            serde_json::to_value(team::show(&left_dir).unwrap()).unwrap(),
            left_view
        );
        assert_eq!(fs::read(left_list.path()).unwrap(), left_list_before);

        watcher.signal("-TERM");
        let stopped = watcher.finish(Duration::from_secs(10));
        assert_eq!(stopped.status.code(), Some(143), "{stopped:?}");
        assert_eq!(stopped.stderr, banner.as_bytes());
        assert_eq!(stopped.stdout, second_line);

        let mut resumed = start();
        resumed.announced(banner);
        let replayed = resumed.first_line();
        assert_eq!(replayed, second_line);
        assert_eq!(right.ok("show", &[]), reviewed_right);
        assert_eq!(right.ok("usage", &[]), right_usage);
        assert_eq!(left.ok("show", &[]), pending_left);
        assert_eq!(left.ok("usage", &[]), left_usage);

        send(
            &left_dir,
            "lee",
            json!({"type":"approve","task":"left","epoch":1,"plan":left_plan}),
        );
        let done = resumed.finish(Duration::from_secs(45));
        assert!(done.status.success(), "{done:?}");
        assert_eq!(done.stderr, banner.as_bytes());
        let reviewed_left = left.ok("show", &[]);
        let lines: Vec<_> = done.stdout.split_inclusive(|&b| b == b'\n').collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], replayed.as_slice());
        assert_board_result(
            lines[1],
            &left_board,
            reviewed_left["digest"].as_str().unwrap(),
        );
        assert_eq!(right.ok("show", &[]), reviewed_right);
        assert_eq!(right.ok("usage", &[]), right_usage);
        assert_reviewed(&left, &pending_left, &reviewed_left, 7);
        assert_reviewed(&right, &pending_right, &reviewed_right, 5);
    }

    #[test]
    fn wake_board_exits_when_waiting_and_resumes_ready_proposals_once() {
        let left = Repo::new();
        let right = Repo::new();
        fs::set_permissions(left.home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let dir = left.home.path().join("board");
        board_with_limits(&dir, 34, 2);
        let (left_auth, pending_left, left_plan) = propose(&left, &dir, "left", "ada", false);
        let (right_auth, pending_right, right_plan) = propose(&right, &dir, "right", "bob", true);
        let board_view = || serde_json::to_value(team::show(&dir).unwrap()).unwrap();
        let list = tempfile::NamedTempFile::new_in(left.home.path()).unwrap();
        let write_list = |members: [(&Repo, &str); 2]| {
            let proposals: Vec<_> = members
                .into_iter()
                .map(|(repo, auth)| json!({"dir":repo.home.path().join("state"),"authorization":auth}))
                .collect();
            fs::write(
                list.path(),
                json!({"board":dir,"proposals":proposals}).to_string(),
            )
            .unwrap();
        };
        let start = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
            command
                .env_clear()
                .current_dir(left.home.path())
                .args(["work", "wake-board"])
                .arg(list.path());
            Supervisor::spawn(command)
        };
        write_list([(&left, &left_auth), (&right, &right_auth)]);
        let initial = board_view();
        let left_usage = left.ok("usage", &[]);
        let right_usage = right.ok("usage", &[]);

        let waiting = start().finish(Duration::from_secs(10));
        assert!(waiting.status.success(), "{waiting:?}");
        assert!(waiting.stdout.is_empty() && waiting.stderr.is_empty());
        assert_eq!(board_view(), initial);
        assert_eq!(left.ok("show", &[]), pending_left);
        assert_eq!(right.ok("show", &[]), pending_right);

        send(
            &dir,
            "lee",
            json!({"type":"approve","task":"right","epoch":1,"plan":right_plan}),
        );
        let approved_right = board_view();
        write_list([(&right, &right_auth), (&left, "invalid-authorization")]);
        let invalid = start().finish(Duration::from_secs(10));
        assert!(
            !invalid.status.success() && invalid.stdout.is_empty(),
            "{invalid:?}"
        );
        assert_eq!(right.ok("show", &[]), pending_right);
        assert_eq!(right.ok("usage", &[]), right_usage);
        assert_eq!(left.ok("show", &[]), pending_left);
        assert_eq!(left.ok("usage", &[]), left_usage);
        assert_eq!(board_view(), approved_right);

        write_list([(&left, &left_auth), (&right, &right_auth)]);
        let first = start().finish(Duration::from_secs(45));
        assert!(first.status.success(), "{first:?}");
        let reviewed_right = right.ok("show", &[]);
        assert_result(&first.stdout, 1, reviewed_right["digest"].as_str().unwrap());
        let right_usage = right.ok("usage", &[]);
        assert_eq!(right_usage["total"]["reservations"], 5);
        assert_eq!(left.ok("show", &[]), pending_left);
        assert_eq!(left.ok("usage", &[]), left_usage);
        assert_eq!(board_view(), approved_right);
        let repeated = start().finish(Duration::from_secs(10));
        assert!(repeated.status.success(), "{repeated:?}");
        assert_eq!(repeated.stdout, first.stdout);
        assert_eq!(right.ok("show", &[]), reviewed_right);
        assert_eq!(right.ok("usage", &[]), right_usage);

        send(
            &dir,
            "lee",
            json!({"type":"approve","task":"left","epoch":1,"plan":left_plan}),
        );
        let approved_both = board_view();
        let done = start().finish(Duration::from_secs(45));
        assert!(done.status.success(), "{done:?}");
        let reviewed_left = left.ok("show", &[]);
        let lines: Vec<_> = done.stdout.split_inclusive(|&b| b == b'\n').collect();
        assert_eq!(lines.len(), 2);
        assert_result(lines[0], 0, reviewed_left["digest"].as_str().unwrap());
        assert_eq!(lines[1], first.stdout);
        let left_usage = left.ok("usage", &[]);
        assert_eq!(left_usage["total"]["reservations"], 7);
        let repeated = start().finish(Duration::from_secs(10));
        assert!(repeated.status.success(), "{repeated:?}");
        assert_eq!(repeated.stdout, done.stdout);
        assert_eq!(left.ok("usage", &[]), left_usage);
        assert_eq!(right.ok("usage", &[]), right_usage);
        assert_eq!(board_view(), approved_both);
        for (repo, pending, reviewed, reservations) in [
            (&left, &pending_left, &reviewed_left, 7),
            (&right, &pending_right, &reviewed_right, 5),
        ] {
            assert_reviewed(repo, pending, reviewed, reservations);
        }
        left.ok("discard", &[reviewed_left["digest"].as_str().unwrap()]);
        let blocked = start().finish(Duration::from_secs(10));
        assert_eq!(blocked.status.code(), Some(1));
        let lines: Vec<_> = blocked.stdout.split_inclusive(|&b| b == b'\n').collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            serde_json::from_slice::<Value>(lines[0]).unwrap(),
            json!({"index":0,"status":"blocked"})
        );
        assert_eq!(lines[1], first.stdout);
        assert_eq!(right.ok("usage", &[]), right_usage);
    }

    #[test]
    fn supervise_survives_interruption_and_resumes_only_after_team_approval() {
        for guest in [false, true] {
            supervise_proposal(guest);
        }
    }

    fn supervise_proposal(guest: bool) {
        let repo = Repo::new();
        let dir = repo.home.path().join("board");
        let fix = repo.home.path().join("state/draft/fix");
        board(&dir);
        let board_view = || serde_json::to_value(team::show(&dir).unwrap()).unwrap();
        let auth = prepare_with(
            &repo,
            &dir,
            "left",
            multi_task(guest),
            &["--await-approval"],
        );
        let start = || Supervisor::start(&repo, &auth);
        let initial = board_view();
        let misuse = start().finish(Duration::from_secs(10));
        assert!(!misuse.status.success() && misuse.stdout.is_empty());
        assert_eq!(board_view(), initial);
        assert!(!repo.home.path().join("state/lead").exists());

        let pending = repo.ok("run", &[&auth]);
        let proposal = pending["events"].as_array().unwrap().last().unwrap();
        assert_eq!(proposal["stage"], "proposed");
        send(
            &dir,
            "ada",
            json!({"type":"plan","task":"left","epoch":1,
                "text":"Verify both threshold changes","fix_dir":fix,"digest":proposal["digest"]}),
        );
        let before = board_view();
        let plan = &before["revision"];
        let usage = repo.ok("usage", &[]);
        let waiting = format!(
            "waiting for team approval until {}\n",
            pending["plan"]["expires"]
        );
        let mut first = start();
        first.waiting(&waiting);
        assert_eq!(repo.ok("show", &[]), pending);
        let (signal, code) = if guest { ("-TERM", 143) } else { ("-INT", 130) };
        first.signal(signal);
        let stopped = first.finish(Duration::from_secs(10));
        assert_eq!(stopped.status.code(), Some(code), "{stopped:?}");
        assert!(stopped.stdout.is_empty());
        assert_eq!(stopped.stderr, waiting.as_bytes());
        assert_eq!(repo.ok("show", &[]), pending);
        assert_eq!(repo.ok("usage", &[]), usage);
        assert_eq!(board_view(), before);
        assert!(!repo.home.path().join("state/reviewer").exists());

        // Exercise approval during a live wait and while the watcher is down.
        let mut resumed = guest.then(start);
        if let Some(watcher) = &mut resumed {
            watcher.waiting(&waiting);
        }
        send(
            &dir,
            "lee",
            json!({"type":"approve","task":"left","epoch":1,"plan":plan}),
        );
        let approved_board = board_view();
        if !guest {
            // Change the checkout without invalidating the individual file
            // revisions, so the original plan can be retried after cleanup.
            let extra = repo.root.join("unreviewed");
            fs::write(&extra, "changed since approval").unwrap();
            let refused = start().finish(Duration::from_secs(10));
            assert!(!refused.status.success() && refused.stdout.is_empty());
            assert!(
                String::from_utf8_lossy(&refused.stderr)
                    .contains("source, grants or provider changed")
            );
            assert_eq!(repo.ok("show", &[]), pending);
            assert_eq!(repo.ok("usage", &[]), usage);
            assert_eq!(board_view(), approved_board);
            fs::remove_file(extra).unwrap();
        }

        let done = resumed
            .unwrap_or_else(start)
            .finish(Duration::from_secs(45));
        assert!(done.status.success(), "{done:?}");
        assert_eq!(done.stderr, if guest { waiting.as_bytes() } else { b"" });
        let reviewed: Value = serde_json::from_slice(&done.stdout).unwrap();
        let events = reviewed["events"].as_array().unwrap();
        let stages: Vec<_> = events
            .iter()
            .skip(pending["events"].as_array().unwrap().len())
            .map(|e| e["stage"].as_str().unwrap())
            .collect();
        assert_eq!(
            stages,
            ["team_approved", "verified", "reviewing", "reviewed"]
        );
        assert_eq!(&events[events.len() - 4]["plan"], plan);
        assert_eq!(events.last().unwrap()["verdict"]["approved"], true);
        let steps = reviewed["fix"]["steps"].as_array().unwrap();
        for step in ["testing_base", "baseline", "testing_candidate", "candidate"] {
            assert_eq!(steps.iter().filter(|s| s["step"] == step).count(), 1);
        }
        let usage = repo.ok("usage", &[]);
        assert_eq!(usage["total"]["reservations"], if guest { 5 } else { 7 });
        let repeated = start().finish(Duration::from_secs(10));
        assert!(
            repeated.status.success() && repeated.stderr.is_empty(),
            "{repeated:?}"
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&repeated.stdout).unwrap(),
            reviewed
        );
        assert_eq!(repo.ok("usage", &[]), usage);
        assert_eq!(board_view(), approved_board);
        assert_eq!(fs::read_to_string(repo.root.join(FILE)).unwrap(), RULE);
    }

    #[test]
    fn a_different_plan_or_epoch_cannot_run_the_paused_verification() {
        use kaji_runtime::fix::{Review, propose};
        let repo = Repo::new();
        let dir = repo.home.path().join("board");
        let fix = repo.home.path().join("state/draft/fix");
        let other = repo.home.path().join("other");
        board(&dir);
        let auth = prepare_with(
            &repo,
            &dir,
            "left",
            multi_task(false),
            &["--await-approval"],
        );
        let pending = repo.ok("run", &[&auth]);
        let review = Review::show(&fix).unwrap();
        let p = review.proposal();
        let foreign = propose(&repo.root, &other, p.patch.clone(), p.argv.clone()).unwrap();
        let submit = |path: &Path, digest: &str| {
            send(
                &dir,
                "ada",
                json!({"type":"plan","task":"left","epoch":1,"text":"Check",
                "fix_dir":path,"digest":digest}),
            );
            team::show(&dir).unwrap().revision
        };
        let plan = submit(&fix, &review.digest);
        send(
            &dir,
            "lee",
            json!({"type":"reject","task":"left","epoch":1,"plan":plan,"reason":"Revise"}),
        );
        assert_eq!(repo.ok("run", &[&auth]), pending);
        let other_plan = submit(&other, &foreign.digest);
        send(
            &dir,
            "lee",
            json!({"type":"approve","task":"left","epoch":1,"plan":other_plan}),
        );
        assert!(!repo.call("run", &[&auth]).status.success());
        send(
            &dir,
            "lee",
            json!({"type":"release","task":"left","epoch":1}),
        );
        send(&dir, "ada", json!({"type":"claim","task":"left"}));
        assert!(!repo.call("run", &[&auth]).status.success());
        assert_eq!(repo.ok("show", &[]), pending);
        assert_eq!(Review::show(&fix).unwrap().steps().len(), 2);
        assert!(!repo.home.path().join("state/reviewer").exists());

        // An obsolete authorization cannot start work, but the operator
        // can still clean up the original untested proposal.
        assert!(!repo.call("discard", &[&auth]).status.success());
        let digest = pending["digest"].as_str().unwrap();
        let discarded = repo.ok("discard", &[digest]);
        assert_eq!(discarded, repo.ok("discard", &[digest]));
        assert!(!fix.join("tree").exists());
        assert!(other.join("tree").is_dir());
        assert!(!repo.call("patch", &[]).status.success());
        assert_eq!(
            team::show(&dir).unwrap().verifications.unwrap().active,
            [other_plan]
        );
    }

    #[test]
    fn a_stale_team_plan_or_unfunded_provider_cannot_start_a_child() {
        let repo = Repo::new();
        let dir = repo.home.path().join("board");
        board(&dir);
        let auth = prepare(&repo, &dir, "left", multi_task(true));
        send(
            &dir,
            "lee",
            json!({"type":"release","task":"left","epoch":1}),
        );
        send(&dir, "cy", json!({"type":"claim","task":"left"}));
        refused(&repo, &auth, "team claim changed");
        let next = Repo::new();
        let mut task = multi_task(false);
        task["models"] = json!({"route":"zro","options":{"revision":"deepseek-v4.1-flash-1214",
            "guest":false,"approved_non_thinking_tools":true,"account":"offline",
            "request_bound_microusd":10,"max_cost_microusd":70}});
        let auth = prepare(&next, &dir, "right", task);
        refused(&next, &auth, "model budget exhausted");
        assert_eq!(team::show(&dir).unwrap().revision, 6);
    }
}

#[test]
fn work_usage_retains_an_interrupted_child_and_refuses_a_different_journal() {
    let mut t = task(true);
    t["models"]["lead"][0]["interrupted"] = true.into();
    let a = Repo::new();
    let b = Repo::new();
    for repo in [&a, &b] {
        let auth = repo.plan(t.clone());
        assert!(!repo.call("run", &[&auth]).status.success());
        let usage = repo.ok("usage", &[]);
        assert_eq!(usage["total"], usage["lead"]);
        assert_eq!(usage["total"]["reservations"], 1);
        assert_eq!(usage["total"]["input_tokens"], "80");
        assert_eq!(usage["total"]["outstanding"], 1);
        assert_eq!(usage["total"]["reconciliation_required"], 1);
        assert!(usage["editor"].is_null() && usage["reviewer"].is_null());
        assert_eq!(usage, repo.ok("usage", &[]));
    }
    let src = a.home.path().join("state/lead");
    fs::rename(&src, a.home.path().join("original")).unwrap();
    for replace in [false, true] {
        if replace {
            fs::rename(b.home.path().join("state/lead"), &src).unwrap();
        }
        let output = a.call("usage", &[]);
        assert!(!output.status.success() && output.stdout.is_empty());
    }
}

#[test]
fn work_usage_includes_an_editor_rejection_before_proposal() {
    let repo = Repo::new();
    let mut t = task(true);
    t["models"]["edit"] = "invalid synthetic edit".into();
    let auth = repo.plan(t);
    assert!(!repo.call("run", &[&auth]).status.success());
    let usage = repo.ok("usage", &[]);
    assert_eq!(usage["lead"]["reservations"], 2);
    assert_eq!(usage["editor"]["reservations"], 1);
    assert_eq!(usage["editor"]["missing_reports"], 1);
    assert_eq!(usage["editor"]["outstanding"], 0);
    assert_eq!(usage["total"]["reservations"], 3);
    assert!(usage["reviewer"].is_null());

    let other = Repo::new();
    let auth = other.plan(task(true));
    other.ok("run", &[&auth]);
    let draft = repo.home.path().join("state/draft");
    fs::rename(&draft, repo.home.path().join("original")).unwrap();
    fs::rename(other.home.path().join("state/draft"), &draft).unwrap();
    let output = repo.call("usage", &[]);
    assert!(!output.status.success() && output.stdout.is_empty());
}
