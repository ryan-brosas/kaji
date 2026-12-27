//! No test executes SSH or needs an identity. Intercept the constructed
//! command before spawn and exercise pipe handling with local fixtures.
use super::ssh::exchange;
use super::*;
use std::{fs, os::unix::fs::PermissionsExt, process::Command, time::Duration};

fn client(
    path: &Path,
    action: &str,
    send: impl FnOnce(Command, &[u8]) -> Option<Vec<u8>>,
) -> Option<Value> {
    super::client(path, action, |endpoint, helper, req| {
        endpoint.send_with(helper, req, send)
    })
}

fn profile() -> (tempfile::TempDir, Value) {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["identity", "known_hosts"] {
        let path = dir.path().join(name);
        fs::write(&path, b"fixture only").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let profile = json!({
        "host":"review.example.invalid", "account":"reader", "arch":"x86_64",
        "reviewer":"coverage", "digest":"a".repeat(64)
    });
    let path = dir.path().join("profile.json");
    fs::write(&path, profile.to_string()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    (dir, profile)
}

#[test]
fn one_pinned_endpoint_one_fixed_command_and_no_remote_paths() {
    let (dir, _) = profile();
    let path = dir.path().join("profile.json");
    let actual = client(&path, "review", |cmd, bytes| {
        assert_eq!(cmd.get_program(), "/usr/bin/ssh");
        assert_eq!(cmd.get_current_dir(), Some(Path::new("/")));
        let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
        assert!(args.starts_with(&["-F", "/dev/null", "-T", "-a", "-x"]));
        assert!(args.ends_with(&[
            "-l",
            "reader",
            "--",
            "review.example.invalid",
            "/usr/local/bin/kaji remote helper"
        ]));
        for flag in [
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oIdentityAgent=none",
            "-oClearAllForwardings=yes",
            "-oConnectionAttempts=1",
        ] {
            assert!(args.contains(&flag));
        }
        let dir = dir.path().display();
        assert!(args.contains(&format!("-oUserKnownHostsFile={dir}/known_hosts").as_str()));
        assert!(args.contains(&format!("-oIdentityFile={dir}/identity").as_str()));
        let req: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(
            req,
            request("review", "coverage", &"a".repeat(64), "x86_64")
        );
        let reported = json!({
            "request": req, "session": "91", "receipt": "b".repeat(64),
            "outcome": {
                "status": "reported", "request": "a".repeat(64),
                "result": {"Ok": true}, "calls": 1, "bytes_read": 42
            }
        });
        serde_json::to_vec(&reported).ok()
    })
    .unwrap();
    assert_eq!(actual["host"], "review.example.invalid");
    assert_eq!(actual["outcome"]["result"]["Ok"], true);
}

#[test]
fn invalid_profiles_never_reach_the_transport() {
    let (dir, original) = profile();
    let path = dir.path().join("profile.json");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(client(&path, "review", |_, _| panic!("public profile")).is_none());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o620)).unwrap();
    assert!(client(&path, "review", |_, _| panic!("shared profile")).is_none());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    for (key, value) in [
        ("host", "-oProxyCommand=x"),
        ("host", "user@host"),
        ("host", "host ; text"),
        ("account", "reader\narg"),
        ("reviewer", "../outside"),
        ("digest", "not-pinned"),
        ("command", "unexpected"),
        ("identity", "/tmp/x"),
        ("root", "/"),
        ("ssh", "/tmp/ssh"),
    ] {
        let mut profile = original.clone();
        profile[key] = json!(value);
        fs::write(&path, profile.to_string()).unwrap();
        assert!(client(&path, "review", |_, _| panic!("launched {key}")).is_none());
    }
}

#[test]
fn dropped_malformed_and_wrong_identity_replies_never_retry_or_run_locally() {
    let (dir, _) = profile();
    let path = dir.path().join("profile.json");
    let req = request("review", "coverage", &"a".repeat(64), "x86_64");
    let reply = json!({
        "request": req, "receipt": "b".repeat(64), "session": "91",
        "outcome": {
            "status": "reported", "request": "a".repeat(64),
            "result": {"Ok": true}, "calls": 1, "bytes_read": 42
        }
    });
    let mut wrong = reply.clone();
    wrong["request"]["reviewer"] = json!("other");
    let mut stale = reply.clone();
    stale["outcome"]["request"] = json!("c".repeat(64));
    let mut extra = reply.to_string().into_bytes();
    extra.extend(b"{}");
    for fake in [
        None,
        Some(b"{".to_vec()),
        Some(extra),
        Some(wrong.to_string().into_bytes()),
        Some(stale.to_string().into_bytes()),
        Some(vec![0; Helper::Review.response_limit() + 1]),
    ] {
        let mut count = 0;
        assert!(
            client(&path, "review", |_, _| {
                count += 1;
                fake
            })
            .is_none()
        );
        assert_eq!(count, 1);
    }
}

#[test]
fn transport_bounds_exit_status_output_and_wall_time() {
    const DEADLINE: Duration = Duration::from_secs(2);

    assert_eq!(
        exchange(Command::new("/usr/bin/cat"), b"ok", DEADLINE, 1024).unwrap(),
        b"ok"
    );
    assert!(exchange(Command::new("/usr/bin/false"), b"x", DEADLINE, 1024).is_none());
    assert!(exchange(Command::new("/usr/bin/yes"), b"x", DEADLINE, 1024).is_none());
    let mut slow = Command::new("/usr/bin/sleep");
    slow.arg("30");
    let started = std::time::Instant::now();
    assert!(exchange(slow, &[0; 128 * 1024], Duration::from_millis(20), 1024).is_none());
    assert!(started.elapsed() < DEADLINE);
}

#[test]
fn missing_or_indirect_local_profile_files_prevent_contact() {
    let (dir, _) = profile();
    let path = dir.path().join("profile.json");
    let pin = dir.path().join("known_hosts");
    fs::remove_file(&pin).unwrap();
    assert!(client(&path, "show", |_, _| panic!("missing pin")).is_none());
    std::os::unix::fs::symlink(dir.path().join("identity"), &pin).unwrap();
    assert!(client(&path, "review", |_, _| panic!("indirect pin")).is_none());
}

#[test]
fn only_numeric_nonzero_ssh_ports_are_allowed() {
    let (dir, mut config) = profile();
    let path = dir.path().join("profile.json");
    for invalid in [
        json!(0),
        json!(65536),
        json!(-1),
        json!("22 -X"),
        Value::Null,
    ] {
        config["port"] = invalid;
        fs::write(&path, config.to_string()).unwrap();
        assert!(client(&path, "show", |_, _| panic!("invalid port")).is_none());
    }
}

#[cfg(feature = "fix")]
#[test]
fn job_uses_fixed_helper_and_rejects_unconfirmed_or_misattributed_exports() {
    let (dir, mut config) = profile();
    config.as_object_mut().unwrap().remove("reviewer");
    config["id"] = json!("37");
    config["port"] = json!(2222);
    let path = dir.path().join("job.json");
    fs::write(&path, config.to_string()).unwrap();
    let mut attempted = 0;
    let dropped = jobs::client(&path, "start", |endpoint, helper, req| {
        endpoint.send_with(helper, req, |cmd, bytes| {
            attempted += 1;
            let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
            assert!(args.ends_with(&[
                "-p",
                "2222",
                "-l",
                "reader",
                "--",
                "review.example.invalid",
                "/usr/local/bin/kaji remote job-helper"
            ]));
            let wire: Value = serde_json::from_slice(bytes).unwrap();
            assert_eq!(
                wire,
                json!({"protocol":"kaji-ssh-job/1","runtime":kaji_runtime::VERSION,"os":"linux",
                "arch":"x86_64","action":"start","id":"37","digest":"a".repeat(64)})
            );
            None
        })
    });
    assert!(dropped.is_none());
    assert_eq!(attempted, 1);
    for status in ["stopping", "stopped"] {
        let reply = jobs::client(&path, "show", |endpoint, helper, req| {
            endpoint.send_with(helper, req, |_, _| {
                serde_json::to_vec(&json!({"request":req,"id":"37","status":status,
                 "cleanup_pending":false,"digest":"b".repeat(64),"revision":4,
                 "baseline":null,"candidate":null}))
                .ok()
            })
        });
        assert_eq!(reply.unwrap()["status"], status);
    }
    assert!(jobs::client(&path, "stop", |_, _, _| panic!("sent stop")).is_none());
    for (id, status, accepted) in [
        ("38", "accepted", false),
        ("37", "awaiting_acceptance", false),
        ("37", "accepted", true),
    ] {
        let reply = jobs::client(&path, "collect", |endpoint, helper, req| {
            endpoint.send_with(helper, req, |_, _| {
                serde_json::to_vec(&json!({"request":req,"id":id,"status":status,
                 "digest":"b".repeat(64),"patch":"example"}))
                .ok()
            })
        });
        assert_eq!(reply.is_some(), accepted);
    }
}

#[cfg(feature = "fix")]
#[test]
fn team_uses_the_fixed_helper_and_requires_matching_member_and_receipt() {
    let (dir, _) = profile();
    let path = dir.path().join("profile.json");
    let request = dir.path().join("take.json");
    let body = json!({"id":"take","expected":1,"action":{"type":"claim","task":"parser"}});
    fs::write(&request, body.to_string()).unwrap();
    fs::write(&path,json!({"host":"team.example.invalid","account":"team","member":"ada","board":"39","arch":"x86_64","port":6022}).to_string()).unwrap();
    let args = [
        "send".into(),
        path.into_os_string(),
        request.clone().into_os_string(),
    ];
    let send = |member: &str, id: &str, rev: u64| {
        team::dispatch(&args, |endpoint, helper, req| {
            endpoint.send_with(helper,req,|cmd,bytes|{
            let wire:Value=serde_json::from_slice(bytes).unwrap();
            assert_eq!(wire["body"]["action"],body["action"]);
            assert_eq!(wire["board"],"39");
            assert_eq!(wire["member"],"ada");
            assert_eq!(cmd.get_args().last().unwrap(),"/usr/local/bin/kaji team peer-helper");
            assert!(!String::from_utf8_lossy(bytes).contains("/tmp/"));
            serde_json::to_vec(&json!({"request":wire,"result":{"member":member,"board":"39","id":id,"revision":rev}})).ok()
        })
        })
    };
    assert_eq!(send("ada", "take", 2).unwrap()["revision"], 2);
    assert!(send("bob", "take", 2).is_none());
    assert!(send("ada", "different", 2).is_none());
    assert!(send("ada", "take", 3).is_none());
    fs::write(&request, r#"{"id":"take","expected":1,"action":{"type":"claim","task":"other"},"action":{"type":"claim","task":"parser"}}"#).unwrap();
    assert!(team::dispatch(&args, |_, _, _| panic!("transmitted an ambiguous claim")).is_none());
    let mut forged = body;
    forged["actor"] = json!("lee");
    fs::write(request, forged.to_string()).unwrap();
    assert!(team::dispatch(&args, |_, _, _| panic!("transmitted a forged actor")).is_none());
}

#[test]
fn ambiguous_profile_fields_prevent_contact() {
    let (dir, original) = profile();
    let path = dir.path().join("profile.json");
    let ambiguous = original
        .to_string()
        .replacen('{', r#"{"host":"other.example.invalid","#, 1);
    fs::write(&path, ambiguous).unwrap();
    assert!(client(&path, "show", |_, _| panic!("contacted an ambiguous host")).is_none());
}

#[test]
fn project_profiles_cannot_select_a_destination_before_transport() {
    // Use a child to set the working directory without affecting other tests.
    if let Some(profile) = std::env::var_os("KAJI_TEST_PROJECT_PROFILE") {
        assert!(
            client(Path::new(&profile), "review", |_, _| {
                panic!("project profile reached transport")
            })
            .is_none()
        );
        return;
    }
    let (dir, _) = profile();
    let checkout = tempfile::tempdir().unwrap();
    let nested = checkout.path().join("src");
    fs::create_dir(&nested).unwrap();
    let path = checkout.path().join("operator");
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    for file in ["known_hosts", "identity", "profile.json"] {
        fs::copy(dir.path().join(file), path.join(file)).unwrap();
    }
    let alias = dir.path().join("via-link");
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    let marker = checkout.path().join(".git");
    fs::create_dir(&marker).unwrap();
    for candidate in [&path, &alias] {
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "remote::tests::project_profiles_cannot_select_a_destination_before_transport",
            ])
            .current_dir(&nested)
            .env("KAJI_TEST_PROJECT_PROFILE", candidate.join("profile.json"))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        if candidate == &path {
            fs::remove_dir(&marker).unwrap();
            fs::write(&marker, "gitdir: ../linked").unwrap();
        }
    }
}
