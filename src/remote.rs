//! One operator-provisioned review per SSH account. No project path, source,
//! grant or command is accepted over the wire.
use kaji_runtime::{
    program,
    review::{self, Action, Outcome},
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, ExitCode, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const HELP: &str = "Usage: kaji remote review /trusted/PROFILE.json
       kaji remote show /trusted/PROFILE.json

Run one named review on an existing SSH host. Show retrieves status only.
Use a private profile directory with known_hosts and identity files.";
const HELPER: &str = "/usr/local/bin/kaji remote helper";
const ASSIGNMENT: &str = ".kaji-remote-review";
const RESPONSE: usize = 512 * 1024;
const REQUEST: usize = 512;
const DEADLINE: Duration = Duration::from_secs(30);

pub fn run(args: &[OsString]) -> ExitCode {
    let result = match args {
        [arg] if arg == "--help" || arg == "-h" => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        [arg] if arg == "helper" => {
            // Bound even a client that never closes the request or stops
            // consuming the response. This one-shot process owns no daemon.
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let _ = tx.send(helper());
            });
            rx.recv_timeout(DEADLINE).ok().flatten()
        }
        [op, path] if op == "review" || op == "show" => {
            let op = if op == "show" { "show" } else { "review" };
            client(Path::new(path), op, |cmd, request| {
                exchange(cmd, request, DEADLINE)
            })
            .and_then(|value| write(&value))
        }
        _ => {
            eprintln!("{HELP}");
            return 2.into();
        }
    };
    if result.is_some() {
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "Remote review unconfirmed. Check the profile and use remote show before any new submission."
        );
        ExitCode::FAILURE
    }
}

fn write(value: &Value) -> Option<()> {
    let mut bytes = serde_json::to_vec(value).ok()?;
    bytes.push(b'\n');
    if bytes.len() > RESPONSE {
        return None;
    }
    let mut out = io::stdout().lock();
    out.write_all(&bytes).ok()?;
    out.flush().ok()
}

fn request(action: &str, reviewer: &str, digest: &str, arch: &str) -> Value {
    json!({
        "protocol":"kaji-ssh-review/1", "runtime":kaji_runtime::VERSION,
        "os":"linux", "arch":arch, "action":action, "reviewer":reviewer, "digest":digest
    })
}

fn helper() -> Option<()> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((REQUEST + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > REQUEST {
        return None;
    }
    let req: Value = serde_json::from_slice(&bytes).ok()?;
    let action = req["action"].as_str()?;
    if !matches!(action, "review" | "show") {
        return None;
    }

    // The dedicated account starts in its operator-controlled login directory.
    let dir = Path::new(ASSIGNMENT);
    let current = review::show(dir).ok()?;
    let digest = match &current.view.outcome {
        Outcome::Ready => &current.digest,
        Outcome::Reported { request, .. } => request,
        Outcome::Cancelled => return None,
    };
    if req
        != request(
            action,
            &current.view.assignment.reviewer,
            digest,
            std::env::consts::ARCH,
        )
    {
        return None;
    }
    let report = if action == "review" {
        // Rechecks the digest under the writer lease, verifies the root,
        // reviewer and pinned input revisions, or returns a committed receipt.
        review::decide(dir, digest, Action::Run).ok()?
    } else {
        current
    };
    write(&json!({"request":req,"session":report.view.session,
        "receipt":report.digest, "outcome":report.view.outcome}))
}

fn label(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn client(
    path: &Path,
    action: &str,
    send: impl FnOnce(Command, &[u8]) -> Option<Vec<u8>>,
) -> Option<Value> {
    // OpenSSH expands tokens in -o values. Only plain absolute paths to
    // fixed sibling files are permitted, even in an explicit local profile.
    let parent = path.parent()?;
    if !path.is_absolute() || parent.metadata().ok()?.mode() & 0o077 != 0 {
        return None;
    }
    let parent = parent.canonicalize().ok()?;
    let dir = parent.to_str()?;
    if !dir
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
    {
        return None;
    }
    // Dedicated local files must be regular and owned by the profile
    // directory owner. Leave all key handling to the SSH implementation.
    let owner = parent.metadata().ok()?.uid();
    for name in ["known_hosts", "identity"] {
        let meta = parent.join(name).symlink_metadata().ok()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != owner || meta.mode() & 0o077 != 0 {
            return None;
        }
    }
    let profile: Value = serde_json::from_str(&program::source(path).ok()?.0).ok()?;
    let host = profile["host"].as_str()?;
    let account = profile["account"].as_str()?;
    let name = profile["reviewer"].as_str()?;
    let expected = profile["digest"].as_str()?;
    let arch = profile["arch"].as_str()?;
    if profile.as_object()?.len() != 5
        || host.len() > 253
        || !host.split('.').all(|s| {
            label(s)
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && !s.contains('_')
        })
        || !label(account)
        || account.starts_with('-')
        || !label(name)
        || !label(arch)
        || !digest(expected)
    {
        return None;
    }

    let mut cmd = Command::new("/usr/bin/ssh");
    cmd.env_clear()
        .current_dir("/")
        .args(["-F", "/dev/null", "-T", "-a", "-x"])
        .args([
            "-oBatchMode=yes",
            "-oConnectionAttempts=1",
            "-oConnectTimeout=5",
        ])
        .args([
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oVerifyHostKeyDNS=no",
        ])
        .args(["-oGlobalKnownHostsFile=/dev/null", "-oCheckHostIP=no"])
        .arg(format!("-oUserKnownHostsFile={dir}/known_hosts"))
        .args([
            "-oIdentitiesOnly=yes",
            "-oIdentityAgent=none",
            "-oPreferredAuthentications=publickey",
        ])
        .arg(format!("-oIdentityFile={dir}/identity"))
        .args([
            "-oClearAllForwardings=yes",
            "-oControlPath=none",
            "-oPermitLocalCommand=no",
        ])
        .args(["-l", account, "--", host, HELPER]);
    let req = request(action, name, expected, arch);
    let bytes = send(cmd, &serde_json::to_vec(&req).ok()?)?;
    if bytes.len() > RESPONSE {
        return None;
    }
    let mut response: Value = serde_json::from_slice(&bytes).ok()?;
    if response.as_object()?.len() != 4
        || response["request"] != req
        || !digest(response["receipt"].as_str()?)
        || response["session"].as_str()?.parse::<u128>().is_err()
    {
        return None;
    }
    let outcome: Outcome = serde_json::from_value(response["outcome"].take()).ok()?;
    match &outcome {
        Outcome::Ready if action == "show" && response["receipt"] == expected => (),
        Outcome::Reported {
            request,
            calls,
            bytes_read,
            ..
        } if request == expected && *calls <= 32 && *bytes_read <= 16 * 1024 * 1024 => (),
        _ => return None,
    }
    Some(
        json!({"host":host,"account":account,"request":req,"session":response["session"],
        "receipt":response["receipt"],"outcome":outcome}),
    )
}

fn exchange(mut cmd: Command, request: &[u8], timeout: Duration) -> Option<Vec<u8>> {
    if request.len() > REQUEST {
        return None;
    }
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let result = (|| {
        // A single request fits in one PIPE_BUF write on the empty pipe.
        child.stdin.take()?.write_all(request).ok()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if stdout
                .take((RESPONSE + 1) as u64)
                .read_to_end(&mut bytes)
                .is_ok()
                && bytes.len() <= RESPONSE
            {
                let _ = tx.send(bytes);
            }
        });
        let bytes = rx
            .recv_timeout(timeout.checked_sub(start.elapsed())?)
            .ok()?;
        while start.elapsed() < timeout {
            if let Some(status) = child.try_wait().ok()? {
                return status.success().then_some(bytes);
            }
            thread::sleep(Duration::from_millis(5));
        }
        None
    })();
    if result.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
