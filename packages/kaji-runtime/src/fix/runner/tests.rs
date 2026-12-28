use super::*;
use rustix::fs::{FlockOperation, flock};
use std::{
    os::unix::{fs::symlink, net::UnixListener},
    sync::LazyLock,
};
use tempfile::tempdir;

fn run(
    root: &Path,
    argv: &[String],
    timeout: Duration,
    verify: impl FnOnce(&Path) -> Result<()>,
) -> Result<Report> {
    super::run(root, argv, timeout, verify, &|| false)?.ok_or_else(unsupported)
}

const WAIT: Duration = Duration::from_secs(5);

// Probe namespace support independently so a launch regression cannot silently
// disable the positive checks. CI without Bubblewrap still exercises denial.
static AVAILABLE: LazyLock<bool> = LazyLock::new(|| {
    Command::new("/usr/bin/bwrap")
        .env_clear()
        .args(["--unshare-all", "--unshare-user", "--disable-userns"])
        .args(["--die-with-parent", "--new-session", "--as-pid-1"])
        .args(["--ro-bind", "/usr", "/usr"])
        .args(["--ro-bind", "/lib", "/lib"])
        .args(["--ro-bind-try", "/lib64", "/lib64"])
        .args(["--", "/usr/bin/true"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
});

fn python(script: &str) -> Vec<String> {
    ["/usr/bin/python3", "-B", "-c", script]
        .map(String::from)
        .into()
}

#[test]
fn test_launch_requires_the_isolation_backend() {
    let root = tempdir().unwrap();
    let result = run(root.path(), &["/usr/bin/true".into()], WAIT, |_| Ok(()));
    if *AVAILABLE {
        let report = result.unwrap();
        assert!(report.success, "{report:?}");
    } else {
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Unsupported);
    }
}

#[test]
fn missing_program_is_a_launch_error_not_a_failing_test() {
    let root = tempdir().unwrap();
    let error = run(root.path(), &["/work/missing".into()], WAIT, |_| Ok(())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
}

#[test]
fn denied_inputs_never_reach_the_verifier_or_command() {
    let root = tempdir().unwrap();
    let invalid = |argv: &[String]| {
        assert!(run(root.path(), argv, WAIT, |_| panic!("unexpected copy")).is_err());
    };
    invalid(&[]);
    invalid(&["relative".to_owned()]);
    let argv = ["/usr/bin/true".into()];
    let link = root.path().join("link");
    symlink("/tmp", &link).unwrap();
    invalid(&argv);
    fs::remove_file(&link).unwrap();
    let _socket = UnixListener::bind(&link).unwrap();
    invalid(&argv);
}

#[test]
fn verifier_sees_only_the_finished_copy_and_can_stop_execution() {
    let root = tempdir().unwrap();
    fs::write(root.path().join(".git"), "gitdir: private").unwrap();
    fs::write(root.path().join("input"), "ready").unwrap();
    let error = run(root.path(), &["/usr/bin/true".into()], WAIT, |copy| {
        assert!(!copy.join(".git").exists());
        assert_eq!(fs::read_to_string(copy.join("input"))?, "ready");
        Err(ErrorKind::PermissionDenied.into())
    })
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
}

#[test]
fn python_sees_only_approved_input_system_tools_and_fresh_scratch() {
    if !*AVAILABLE {
        return;
    }
    let root = tempdir().unwrap();
    let private = tempdir().unwrap();
    let sentinel = private.path().join("sentinel");
    fs::write(&sentinel, "private marker").unwrap();
    fs::create_dir(root.path().join(".git")).unwrap();
    fs::write(root.path().join(".git/config"), "private marker").unwrap();
    fs::write(
        root.path().join("test.py"),
        r#"
import os, resource, socket, sys
from pathlib import Path
assert Path('input').read_text() == 'approved'
assert sys.argv[2] == '$(echo interpreted) ; *'
assert not any(Path(p).exists() for p in ['.git', '/etc', '/proc', '/home', '/run', sys.argv[1]])
assert set(os.environ) <= {'PATH', 'HOME', 'PWD', 'LC_ALL', 'TMPDIR'}
assert os.environ['HOME'] == '/tmp' and not list(Path('/tmp').iterdir())
assert [name for _, name in socket.if_nameindex()] == ['lo']
assert os.statvfs('/work').f_flag & os.ST_RDONLY
assert os.statvfs('/').f_flag & os.ST_RDONLY
tmp = os.statvfs('/tmp')
assert tmp.f_blocks * tmp.f_frsize <= 16 * 1024**2
assert resource.getrlimit(resource.RLIMIT_AS)[1] == 256 * 1024**2
assert resource.getrlimit(resource.RLIMIT_NPROC)[1] == 32
assert resource.getrlimit(resource.RLIMIT_CPU)[1] == 15
assert resource.getrlimit(resource.RLIMIT_FSIZE)[1] == 8 * 1024**2
try:
    Path('input').write_text('changed')
except OSError:
    pass
else:
    raise AssertionError('writable project')
Path('/tmp/result').write_text('scratch')
print('ok')
"#,
    )
    .unwrap();
    fs::write(root.path().join("input"), "approved").unwrap();
    let argv = [
        "/usr/bin/python3",
        "-B",
        "test.py",
        sentinel.to_str().unwrap(),
        "$(echo interpreted) ; *",
    ]
    .map(String::from);
    for _ in 0..2 {
        let result = run(root.path(), &argv, WAIT, |_| Ok(())).unwrap();
        assert!(result.success, "{result:?}");
        assert_eq!(result.stdout, "ok\n");
        assert!(!result.truncated);
    }
    assert_eq!(
        fs::read_to_string(root.path().join("input")).unwrap(),
        "approved"
    );
}

#[test]
fn regular_failure_keeps_the_exit_status_and_both_streams() {
    if !*AVAILABLE {
        return;
    }
    let root = tempdir().unwrap();
    let argv = python("import sys;print('out');print('err',file=sys.stderr);sys.exit(1)");
    let report = run(root.path(), &argv, WAIT, |_| Ok(())).unwrap();
    assert!(!report.success && !report.timed_out && !report.truncated);
    assert_eq!(report.code, Some(1));
    assert_eq!(report.stdout, "out\n");
    assert_eq!(report.stderr, "err\n");
}

#[test]
fn lossy_utf8_cannot_exceed_the_evidence_budget_or_confirm_a_failure() {
    if !*AVAILABLE {
        return;
    }
    let root = tempdir().unwrap();
    let argv = python("import os;os.write(1,bytes([255])*30000);os._exit(1)");
    let report = run(root.path(), &argv, WAIT, |_| Ok(())).unwrap();
    assert!(report.truncated && !report.success && report.stdout.len() <= MAX_OUTPUT);
    assert_eq!(report.code, None);
}

#[test]
fn launcher_exit_alone_cannot_confirm_sandbox_shutdown() {
    let mut child = Command::new("/usr/bin/sleep")
        .arg("10")
        .process_group(0)
        .spawn()
        .unwrap();
    let status = tempfile::tempfile().unwrap();
    let error = stop(&mut child, &status).unwrap_err();
    assert_eq!(error.to_string(), "sandbox shutdown unconfirmed");
    assert!(child.try_wait().unwrap().is_some());
}

#[test]
fn detached_descendants_are_collected_on_exit_timeout_and_output_overflow() {
    if !*AVAILABLE {
        return;
    }
    let root = tempdir().unwrap();
    fs::write(root.path().join("lock"), "").unwrap();
    for (action, timeout, overflow) in [
        ("pass", false, false),
        ("time.sleep(30)", true, false),
        ("os.write(2,b'x'*200000);time.sleep(30)", false, true),
    ] {
        let argv = python(&format!(
            r#"
import os, fcntl, time
r,w = os.pipe()
if os.fork() == 0:
    os.setsid()
    lock = open('lock')
    fcntl.flock(lock, fcntl.LOCK_EX)
    os.write(w,b'x')
    time.sleep(30)
else:
    os.close(w)
    assert os.read(r,1) == b'x'
    print('locked',flush=True)
    {action}
"#
        ));
        let mut lock = None;
        let report = run(root.path(), &argv, Duration::from_secs(1), |copy| {
            lock = Some(File::open(copy.join("lock"))?);
            Ok(())
        })
        .unwrap();
        assert_eq!(report.stdout, "locked\n", "{report:?}");
        assert_eq!(report.timed_out, timeout);
        assert_eq!(report.truncated, overflow);
        assert_eq!(report.success, !timeout && !overflow);
        if overflow {
            assert_eq!(report.stderr.len(), MAX_OUTPUT);
        }
        // The detached process would still own this lock if only its parent died.
        flock(lock.unwrap(), FlockOperation::NonBlockingLockExclusive).unwrap();
    }
}
