#![cfg(all(feature = "fix", target_os = "linux"))]

use kaji_runtime::fix::{self, Decision, Review};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

// This stand-in runtime lets CI exercise isolation and both command contracts
// without downloading Node or either external adapter.
const RUNTIME: &str = r#"#!/usr/bin/python3 -B
import sys
assert sys.argv[1:4] == ['--jitless','--max-old-space-size=96','--v8-pool-size=1']
sys.argv = sys.argv[4:]
exec(open(sys.argv[0]).read())
"#;

struct Case {
    home: TempDir,
    source: PathBuf,
    dir: PathBuf,
    node: PathBuf,
    script: PathBuf,
    preview: String,
    verified: Review,
}

fn write_tool(path: &Path, contents: &str, mode: u32) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn output(result: Output) -> String {
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty());
    String::from_utf8(result.stdout).unwrap()
}

#[track_caller]
fn denied(result: Output) {
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&result.stderr).contains("sentinel"));
}

impl Case {
    fn verified() -> Option<Self> {
        let home = tempfile::tempdir().unwrap();
        let source = home.path().join("repo");
        let dir = home.path().join("session");
        let node = home.path().join("node");
        let script = home.path().join("bundle.mjs");
        write_tool(&node, RUNTIME, 0o700);
        fs::create_dir(&source).unwrap();
        fs::write(source.join("answer"), "wrong\n").unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .env_clear()
                .current_dir(&source)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        git(&["init", "-q", "--template="]);
        git(&["add", "answer"]);
        git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "sentinel",
        ]);
        fs::write(source.join("private"), "sentinel").unwrap();
        let proposal = fix::propose(&source, &dir,
            "diff --git a/answer b/answer\n--- a/answer\n+++ b/answer\n@@ -1 +1 @@\n-wrong\n+right\n".into(),
            ["/usr/bin/grep","-qx","right","answer"].map(String::from).into()).unwrap();
        let verified = fix::decide(&dir, &proposal.digest, Decision::Verify);
        if verified.is_err() && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none() {
            let review = Review::show(&dir).unwrap();
            assert!(
                matches!(review.steps().last(),Some(fix::Step::Failed {reason}) if reason=="sandbox unavailable")
            );
            return None;
        }
        Some(Self {
            home,
            source,
            dir,
            node,
            script,
            preview: proposal.digest,
            verified: verified.unwrap(),
        })
    }

    fn pin(&self, program: &str) -> String {
        write_tool(&self.script, program, 0o600);
        let result = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .args(["fix", "adapter-pin"])
            .arg(&self.node)
            .arg(&self.script)
            .output()
            .unwrap();
        let pin = output(result);
        assert_eq!(pin.trim().len(), 64);
        pin.trim().to_owned()
    }

    fn call(&self, name: &str, digest: &str, pin: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
        cmd.env_clear()
            .env("KAJI_TEST_PRIVATE", "sentinel")
            .current_dir(&self.source)
            .args(["fix", "adapter"])
            .arg(&self.dir)
            .args([digest, name])
            .arg(&self.node)
            .arg(&self.script)
            .arg(pin);
        cmd
    }

    fn inspect(&self, name: &str, pin: &str) -> Output {
        self.call(name, &self.verified.digest, pin)
            .output()
            .unwrap()
    }

    fn report(&self, name: &str, script: &str) -> Value {
        let pin = self.pin(script);
        let result: Value = serde_json::from_str(&output(self.inspect(name, &pin))).unwrap();
        assert_eq!(result["adapter"], name);
        assert_eq!(result["pin"], pin);
        assert_eq!(result["session"], self.verified.session);
        assert_eq!(result["digest"], self.verified.digest);
        assert_eq!(result["base"], self.verified.proposal().base.head);
        let fix::Step::Proposed { tree, .. } = &self.verified.steps()[1] else {
            panic!()
        };
        assert_eq!(&result["tree"], tree);
        assert!(
            !result
                .to_string()
                .contains(self.home.path().to_str().unwrap())
        );
        assert_eq!(
            Review::show(&self.dir).unwrap().digest,
            self.verified.digest
        );
        assert_eq!(fs::read(self.source.join("answer")).unwrap(), b"wrong\n");
        assert!(!fs::read_dir(&self.dir).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"test-copy-")
        }));
        result["output"].clone()
    }
}

#[test]
fn map_sees_only_candidate_and_review_sees_exact_staged_delta() {
    let Some(c) = Case::verified() else { return };
    let map = c.report(
        "fovea",
        &format!(
            r#"
from pathlib import Path
import os, socket
assert sys.argv == ['/tool/cli.mjs','sketch','/work','900']
assert os.getcwd() == '/work'
assert Path('answer').read_text() == 'right\n'
assert not any(Path(p).exists() for p in ['.git','private','/proc','/home','/etc','{}'])
assert 'KAJI_TEST_PRIVATE' not in os.environ
assert [name for _, name in socket.if_nameindex()] == ['lo']
for directory in ['/work','/tool']:
    assert os.statvfs(directory).f_flag & os.ST_RDONLY
print('answer')
"#,
            c.home.path().display()
        ),
    );
    assert_eq!(map, "answer\n");
    let evidence = c.report(
        "contour",
        &format!(
            r#"
import json, subprocess
assert sys.argv[1:] == ['review','--root','/work','--json','--max-tokens','1000']
def git(*args):
    return subprocess.check_output(['git',*args],text=True)
assert git('show','HEAD:answer') == 'wrong\n'
assert git('show',':answer') == 'right\n'
assert git('diff') == ''
assert git('diff','--cached','--name-only') == 'answer\n'
assert '+right' in git('diff','--cached')
assert 'sentinel' not in git('log')
assert git('remote') == ''
assert subprocess.call(['git','cat-file','-e','{}']) != 0
print(json.dumps(dict(schemaVersion=1, root='/work', target='staged',
    baseline=git('rev-parse','HEAD').strip(),
    changed=git('diff','--cached','--name-only').splitlines(), review='staged')))
"#,
            c.verified.proposal().base.head
        ),
    );
    let baseline = evidence["baseline"].as_str().unwrap();
    assert_ne!(baseline, c.verified.proposal().base.head.as_str());
    assert_eq!(
        evidence,
        json!({"schemaVersion":1,"root":"/work","target":"staged","baseline":baseline,
            "changed":["answer"],"review":"staged"})
    );
    let accepted = fix::decide(&c.dir, &c.verified.digest, Decision::Accept).unwrap();
    let pin = c.pin("print('unexpected')");
    denied(c.call("fovea", &accepted.digest, &pin).output().unwrap());
}

#[test]
fn contour_withholds_reports_that_misstate_the_staged_scope() {
    let Some(c) = Case::verified() else { return };
    let report = |change: &str| {
        format!(
            r#"
import json, subprocess
def git(*args):
    return subprocess.check_output(['git',*args],text=True)
report = dict(schemaVersion=1, root='/work', target='staged',
    baseline=git('rev-parse','HEAD').strip(),
    changed=git('diff','--cached','--name-only').splitlines())
{change}
print(json.dumps(report))
"#
        )
    };
    let valid = c.report("contour", &report("report['truncated'] = False"));
    assert_eq!(valid["changed"], json!(["answer"]));

    // Contour 0.5.4 can return an empty changed list for a real staged R edit.
    for (case, change) in [
        ("empty changed list", "report['changed'] = []"),
        ("wrong file", "report['changed'] = ['other']"),
        ("duplicate file", "report['changed'] += report['changed']"),
        (
            "wrong baseline",
            "report['baseline'] = '0' * len(report['baseline'])",
        ),
        ("wrong target", "report['target'] = 'working'"),
        ("wrong root", "report['root'] = '/other'"),
        ("wrong schema", "report['schemaVersion'] = 2"),
        ("partial", "report['truncated'] = True"),
        ("bad flag", "report['truncated'] = 0"),
    ] {
        let result = c.inspect("contour", &c.pin(&report(change)));
        assert!(!result.status.success(), "accepted {case}");
        denied(result);
    }
}

#[test]
fn pins_are_mandatory_and_stale_inputs_never_release_a_report() {
    let Some(c) = Case::verified() else { return };
    let pin = c.pin("print('sentinel')");
    denied(c.call("fovea", &c.preview, &pin).output().unwrap());
    denied(c.inspect("other", &pin));
    denied(c.inspect("fovea", ""));
    write_tool(&c.node, &format!("{RUNTIME}\n"), 0o700);
    denied(c.inspect("fovea", &pin));
    write_tool(&c.node, RUNTIME, 0o700);
    write_tool(&c.script, "print('changed')", 0o600);
    denied(c.inspect("fovea", &pin));
    let pin = c.pin("print('sentinel')");
    fs::write(c.source.join("answer"), "drift\n").unwrap();
    denied(c.inspect("fovea", &pin));
    fs::write(c.source.join("answer"), "wrong\n").unwrap();
    fs::write(c.dir.join("tree/answer"), "drift\n").unwrap();
    denied(c.inspect("fovea", &pin));
    assert_eq!(Review::show(&c.dir).unwrap().digest, c.verified.digest);
}

#[test]
fn source_drift_after_staging_withholds_an_otherwise_successful_report() {
    use std::{
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };

    let Some(c) = Case::verified() else { return };
    let pin = c.pin("import time\ntime.sleep(1)\nprint('sentinel')");
    let mut child = c
        .call("fovea", &c.verified.digest, &pin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    // The verified copy only exists after the initial source check.
    while !fs::read_dir(&c.dir)
        .unwrap()
        .any(|e| e.unwrap().path().join("work/answer").exists())
    {
        assert!(child.try_wait().unwrap().is_none() && Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    fs::write(c.source.join("answer"), "changed during observation\n").unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&result.stderr).contains("source changed"));
    denied(result);
}

#[test]
fn invalid_partial_and_over_budget_output_is_withheld() {
    let Some(c) = Case::verified() else { return };
    for (name, program) in [
        ("contour", "print('sentinel')"),
        ("contour", "print('{\"truncated\":true}')"),
        ("fovea", "print('sentinel');sys.exit(1)"),
        ("fovea", "print('x'*65537)"),
        ("fovea", "print('sentinel');sys.stderr.write('x'*65537)"),
        ("fovea", "sys.stdout.buffer.write(bytes([255]))"),
    ] {
        denied(c.inspect(name, &c.pin(program)));
    }
}

#[test]
fn pin_rejects_noncanonical_shared_and_writable_tool_files() {
    let home = tempfile::tempdir().unwrap();
    let runtime = home.path().join("node");
    let bundle = home.path().join("cli.js");
    write_tool(&runtime, RUNTIME, 0o700);
    write_tool(&bundle, "trusted", 0o600);
    let pin = || fix::adapter::pin(&runtime, &bundle);
    assert!(pin().is_ok());
    let alias = home.path().join("alias.js");
    symlink(&bundle, &alias).unwrap();
    assert!(fix::adapter::pin(&runtime, &alias).is_err());
    write_tool(&bundle, "trusted", 0o666);
    assert!(pin().is_err());
    write_tool(&bundle, "trusted", 0o600);
    fs::hard_link(&runtime, home.path().join("hard")).unwrap();
    assert!(pin().is_err());
}

#[test]
fn node_executes_local_standalone_fixtures_when_configured() {
    let Some(node) = std::env::var_os("KAJI_TEST_NODE") else {
        return;
    };
    let Some(mut c) = Case::verified() else {
        return;
    };
    c.node = node.into();
    let map = c.report(
        "fovea",
        r#"
import {readFileSync} from "node:fs";
console.log(process.argv.slice(2).join(" "),readFileSync("answer","utf8").trim());
"#,
    );
    assert_eq!(map, "sketch /work 900 right\n");
    let report = c.report(
        "contour",
        r#"
import {execFileSync} from "node:child_process";
const git = (...args) => execFileSync("git", args, {encoding:"utf8"});
const diff = git("diff","--cached","--name-only");
const baseline = git("rev-parse","HEAD").trim();
const changed = diff.split("\n").filter(Boolean);
console.log(JSON.stringify({schemaVersion:1,root:process.cwd(),target:"staged",baseline,
    changed,truncated:false,diff,argv:process.argv.slice(2)}));
"#,
    );
    let baseline = report["baseline"].as_str().unwrap();
    assert_ne!(baseline, c.verified.proposal().base.head.as_str());
    assert_eq!(
        report,
        json!({"schemaVersion":1,"root":"/work","target":"staged","baseline":baseline,
            "changed":["answer"],"truncated":false,"diff":"answer\n",
            "argv":["review","--root","/work","--json","--max-tokens","1000"]})
    );
}
