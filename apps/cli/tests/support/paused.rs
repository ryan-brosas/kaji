// Stop a scripted ask only after its first committed receipt. A second
// process must see the live owner until it has drained the turn.
use serde_json::Value;
use std::{path::Path, process::Command};

pub fn interrupt(root: &Path, question: &str, opts: &[&str]) -> String {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
        sync::mpsc,
        time::Duration,
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .args(["ask", question, "--pause-after-tool"])
        .args(opts)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        let mut id = None;
        for line in BufReader::new(stdout).lines() {
            let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
            match row["kind"].as_str() {
                Some("opened") => id = Some(row["session"].as_str().unwrap().to_owned()),
                Some("guest_settled" | "tool_settled") => tx.send(id.take().unwrap()).unwrap(),
                _ => {}
            }
        }
    });
    let Ok(id) = rx.recv_timeout(Duration::from_secs(15)) else {
        let _ = child.kill();
        let _ = child.wait();
        panic!("no first settlement");
    };
    let competing = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .args(["resume", &id])
        .args(opts)
        .output()
        .unwrap();
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    if !sent.success() {
        let _ = child.kill();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(child.wait().unwrap().code(), Some(130));
    reader.join().unwrap();
    assert!(!competing.status.success());
    assert!(
        String::from_utf8_lossy(&competing.stderr).contains("busy"),
        "{competing:?}"
    );
    id
}
