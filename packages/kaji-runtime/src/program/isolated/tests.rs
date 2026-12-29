use super::{
    Error, Intent, Invocation, Message, PAGES, RESPONSE, Receipt, command, exchange, open_files,
    receive, send, supervise,
};
use std::{
    io::{Read, Write},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const READY: &[u8] = b"noncooperative worker ready";

#[test]
fn deadline_does_not_wait_for_a_blocked_host_read() {
    let (release, block) = std::sync::mpsc::channel();
    let (exited, check) = std::sync::mpsc::channel();
    let result = supervise(
        command().arg("/kaji").arg("--list"),
        Duration::from_millis(500),
        || {},
        move |_, _| {
            let _ = block.recv_timeout(Duration::from_secs(4));
            let _ = exited.send(());
            Ok(())
        },
    );
    if matches!(result, Err(Error::Runtime("guest_sandbox_unavailable")))
        && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none()
    {
        return;
    }
    assert!(
        matches!(result, Err(Error::Runtime("guest_deadline"))),
        "{result:?}"
    );
    release
        .send(())
        .expect("the host read must not delay timeout");
    check.recv_timeout(Duration::from_secs(2)).unwrap();
}

#[test]
fn stale_evidence_during_worker_shutdown_withholds_the_result() {
    for after_eof in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("one");
        std::fs::write(&file, "needle").unwrap();
        let inv = Invocation::bind(
            r#"{let hit=kaji.grep("needle").await?; Ok(true)}"#,
            Default::default(),
        )
        .unwrap();
        let (mut inspector, _) = open_files(root.path(), vec!["one".into()]).unwrap();
        let (mut host, mut worker) = std::os::unix::net::UnixStream::pair().unwrap();
        let worker_path = file.clone();
        let child = thread::spawn(move || {
            let intent = Intent {
                ordinal: 0,
                name: "grep".into(),
                arguments: r#"{"query":"needle"}"#.into(),
            };
            send(&mut worker, &Message::Waiting(vec![intent]), RESPONSE).unwrap();
            let replies: Vec<(u32, Receipt)> = receive(&mut worker, PAGES).unwrap();
            assert!(replies[0].1.is_ok());
            send(&mut worker, &Message::Done(Ok(true.into())), RESPONSE).unwrap();
            // Change the file after the parent accepts Done and before EOF.
            assert_eq!(worker.read(&mut [0]).unwrap(), 0);
            if !after_eof {
                std::fs::write(worker_path, "changed").unwrap();
            }
        });
        let report = exchange(&inv.image, &mut inspector, &mut host, || {
            if after_eof {
                std::fs::write(file, "changed after EOF").unwrap();
            }
            Ok(())
        });
        child.join().unwrap();
        assert!(
            matches!(report, Err(Error::Runtime("guest_evidence_revoked"))),
            "{report:?}"
        );
    }
}

#[test]
fn deadline_cancels_stalled_worker_and_rejects_late_success() {
    if std::process::id() == 1 {
        use rustix::process::{Resource, getrlimit};
        for (resource, limit) in [
            (Resource::As, 256 * 1024 * 1024),
            (Resource::Stack, 8 * 1024 * 1024),
            (Resource::Cpu, 8),
            (Resource::Nproc, 1),
            (Resource::Fsize, 0),
        ] {
            assert_eq!(getrlimit(resource).maximum, Some(limit));
        }
        assert!(std::env::var_os("HOME").is_none());
        assert!(!std::path::Path::new("/proc").exists());
        assert!(!std::path::Path::new("/workspace").exists());
        assert!(std::fs::File::create("/write-test").is_err());
        // Linux exempts real host root from RLIMIT_NPROC.
        if !rustix::process::getuid().is_root() {
            let denied = std::process::Command::new("/prlimit")
                .arg("--version")
                .status()
                .unwrap_err();
            assert_eq!(denied.kind(), std::io::ErrorKind::WouldBlock);
        }
        println!("noncooperative worker ready");
        std::io::stdout().flush().unwrap();
        // The reply stream can end while the worker is still alive.
        let socket =
            std::os::unix::net::UnixStream::from(rustix::io::dup(std::io::stdout()).unwrap());
        socket.shutdown(std::net::Shutdown::Write).unwrap();
        thread::sleep(Duration::from_secs(30));
        return;
    }
    let mut command = command();
    command.args([
        "/kaji",
        "--exact",
        "program::isolated::tests::deadline_cancels_stalled_worker_and_rejects_late_success",
        "--test-threads=1",
        "--nocapture",
    ]);
    let cancelled = AtomicBool::new(false);
    let (finished, exchange_finished) = std::sync::mpsc::channel();
    let start = Instant::now();
    let result = supervise(
        &mut command,
        Duration::from_secs(2),
        || cancelled.store(true, Ordering::SeqCst),
        move |stream, exited| {
            let mut output = Vec::new();
            let _ = stream.read_to_end(&mut output);
            if !output.windows(READY.len()).any(|bytes| bytes == READY) {
                return Err(Error::Runtime("guest_sandbox_unavailable"));
            }
            finished.send(exited.recv().is_ok()).unwrap();
            Ok("late success")
        },
    );
    if matches!(result, Err(Error::Runtime("guest_sandbox_unavailable")))
        && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none()
    {
        return;
    }
    assert!(
        matches!(result, Err(Error::Runtime("guest_deadline"))),
        "{result:?}"
    );
    assert!(cancelled.load(Ordering::SeqCst));
    let acknowledged = exchange_finished
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert!(!acknowledged, "EOF did not prove a successful worker exit");
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn failed_sandbox_setup_never_starts_the_broker() {
    let mut missing = std::process::Command::new("/no-such-directory/kaji-bwrap");
    let result = supervise(
        &mut missing,
        Duration::from_secs(1),
        || {},
        |_, _| -> Result<(), Error> {
            panic!("no file dispatch without the sandbox");
        },
    );
    assert!(matches!(
        result,
        Err(Error::Runtime("guest_sandbox_unavailable"))
    ));
}
