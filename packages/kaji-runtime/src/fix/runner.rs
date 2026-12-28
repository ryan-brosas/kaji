//! The test command only sees a verified copy, the system tools and a fresh tmpfs.
use super::git;
use rustix::process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open, pidfd_send_signal};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Permissions},
    io::{Error, ErrorKind, Read, Result},
    os::unix::{
        fs::{FileExt, PermissionsExt},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const MAX_OUTPUT: usize = 64 * 1024; // per stream, including lossy UTF-8 conversion
const MAX_WALL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub success: bool,
    pub timed_out: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
}

fn unsupported() -> Error {
    Error::new(ErrorKind::Unsupported, "isolated test runner unavailable")
}

pub(super) fn run(
    root: &Path,
    argv: &[String],
    timeout: Duration,
    verify: impl FnOnce(&Path) -> Result<()>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<Report>> {
    if !argv
        .first()
        .is_some_and(|program| Path::new(program).is_absolute())
        || timeout.is_zero()
        || timeout > MAX_WALL
    {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "invalid command or deadline",
        ));
    }

    let staged = staging(root.parent().ok_or_else(unsupported)?)?;
    git::copy_inputs(root, staged.path())?;
    verify(staged.path())?;
    let result = launch(staged.path(), argv, timeout, None, cancel);
    if matches!(&result, Err(e) if e.kind() == ErrorKind::Other) {
        // Keep the exact inputs if supervision could not verify shutdown.
        let _ = staged.keep();
    } else {
        staged.close()?;
    }
    result
}

// Keep any copy left by a killed supervisor in the private session.
pub(super) fn staging(dir: &Path) -> Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix("test-copy-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(dir)
}

pub(super) fn run_adapter(work: &Path, tools: &Path, argv: &[String]) -> Result<Report> {
    launch(work, argv, MAX_WALL, Some(tools), &|| false)?.ok_or_else(unsupported)
}

fn launch(
    work: &Path,
    argv: &[String],
    timeout: Duration,
    tools: Option<&Path>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<Report>> {
    // Bubblewrap consumes fd 0 for its own status channel and closes it before
    // exec. Only a completed launch writes an exit record. A setup error must
    // never count as a reproduced test failure.
    let status = tempfile::tempfile_in("/tmp")?;
    let mut command = Command::new("/usr/bin/bwrap");
    command
        .current_dir("/")
        .env_clear()
        .process_group(0)
        .stdin(status.try_clone()?)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(["--json-status-fd", "0"])
        .args(["--unshare-all", "--unshare-user", "--disable-userns"])
        .args(["--new-session", "--die-with-parent", "--as-pid-1"])
        .args(["--hostname", "kaji", "--cap-drop", "ALL", "--clearenv"])
        .args(["--setenv", "PATH", "/usr/bin:/bin"])
        .args(["--setenv", "HOME", "/tmp"])
        .args(["--setenv", "TMPDIR", "/tmp"])
        .args(["--setenv", "LC_ALL", "C.UTF-8"])
        .args(["--ro-bind", "/usr/bin", "/usr/bin"])
        .args(["--ro-bind", "/usr/lib", "/usr/lib"])
        .args(["--ro-bind-try", "/usr/lib64", "/usr/lib64"])
        .args(["--symlink", "usr/bin", "/bin"])
        .args(["--symlink", "usr/lib", "/lib"])
        .args(["--symlink", "usr/lib64", "/lib64"])
        .args(["--dev-bind", "/dev/null", "/dev/null"])
        .args(["--size", "16777216", "--tmpfs", "/tmp"])
        .arg("--ro-bind")
        .arg(work)
        .arg("/work");
    if let Some(tools) = tools {
        command
            .arg("--ro-bind")
            .arg(tools)
            .arg("/tool")
            .args(["--setenv", "GIT_OPTIONAL_LOCKS", "0"])
            .args(["--setenv", "GIT_TERMINAL_PROMPT", "0"])
            .args(["--setenv", "GIT_ALLOW_PROTOCOL", ""]);
    }
    command
        .args(["--remount-ro", "/", "--chdir", "/work"])
        .args(["--", "/usr/bin/prlimit", "--core=0", "--fsize=8388608"]);
    if tools.is_some() {
        // V8 reserves address space at startup, even in jitless mode.
        command.args(["--as=1073741824", "--data=268435456"]);
    } else {
        command.arg("--as=268435456");
    }
    if cancel() {
        return Ok(None);
    }
    let mut child = command
        .args(["--nproc=32", "--nofile=128", "--cpu=15"])
        // Keep a trusted PID 1 with a backstop if the supervisor dies.
        // Its exit forces the kernel to collect even detached descendants.
        .args([
            "--",
            "/usr/bin/timeout",
            "--foreground",
            "--signal=KILL",
            "31s",
        ])
        .args(argv)
        .spawn()
        .map_err(|_| unsupported())?;

    let result = supervise(&mut child, &status, timeout, tools.is_some(), cancel);
    if child.try_wait()?.is_none() {
        stop(&mut child, &status)?;
    } else if matches!(result, Ok(None)) && status_number(&status, "exit-code").is_none() {
        return Err(Error::other("sandbox shutdown unconfirmed"));
    }
    result
}

fn status_number(file: &File, field: &str) -> Option<i32> {
    let mut buf = [0; 4096];
    let n = file.read_at(&mut buf, 0).ok()?;
    buf[..n].split(|&b| b == b'\n').find_map(|line| {
        let doc: serde_json::Value = serde_json::from_slice(line).ok()?;
        i32::try_from(doc.get(field)?.as_i64()?).ok()
    })
}

// Signal the pinned namespace init first so the launcher can reap it. Check
// parentage after opening the pidfd to exclude a recycled PID.
fn stop(child: &mut Child, status: &File) -> Result<()> {
    let init = status_number(status, "child-pid")
        .and_then(Pid::from_raw)
        .and_then(|pid| {
            let fd = pidfd_open(pid, PidfdFlags::empty()).ok()?;
            let info = fs::read_to_string(format!("/proc/{}/status", pid.as_raw_nonzero())).ok()?;
            let parent = format!("PPid:\t{}", child.id());
            info.lines().any(|line| line == parent).then_some(fd)
        });
    if let Some(fd) = init
        && pidfd_send_signal(fd, Signal::KILL).is_ok()
    {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1) {
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
    // Setup may have failed before a namespace existed. The outer process
    // group and --die-with-parent cover both setup and supervisor loss.
    if let Some(group) = Pid::from_raw(child.id() as i32) {
        let _ = kill_process_group(group, Signal::KILL);
    }
    child.kill()?;
    child.wait()?;
    Err(Error::other("sandbox shutdown unconfirmed"))
}

fn drain(pipe: &mut impl Read, bytes: &mut Vec<u8>) -> Result<bool> {
    let available = MAX_OUTPUT + 1 - bytes.len();
    match pipe.take(available as u64).read_to_end(bytes) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(false),
        Err(e) => Err(e),
    }
}

fn supervise(
    child: &mut Child,
    status: &File,
    timeout: Duration,
    strict: bool,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<Report>> {
    let start = Instant::now();
    let mut stdout = child.stdout.take().ok_or_else(unsupported)?;
    let mut stderr = child.stderr.take().ok_or_else(unsupported)?;
    rustix::io::ioctl_fionbio(&stdout, true)?;
    rustix::io::ioctl_fionbio(&stderr, true)?;
    let mut out = Vec::new();
    let mut err = Vec::new();

    let (code, timed_out) = loop {
        if cancel() {
            return Ok(None);
        }
        let out_done = drain(&mut stdout, &mut out)?;
        let err_done = drain(&mut stderr, &mut err)?;
        if out.len() > MAX_OUTPUT || err.len() > MAX_OUTPUT {
            break (None, false);
        }
        if start.elapsed() >= timeout {
            break (None, true);
        }
        if out_done
            && err_done
            && let Some(exit) = child.try_wait()?
        {
            let code = status_number(status, "exit-code").ok_or_else(unsupported)?;
            if exit.code() != Some(code)
                || (code == 1 && err.starts_with(b"prlimit:"))
                || ((125..=127).contains(&code) && err.starts_with(b"timeout:"))
            {
                return Err(unsupported());
            }
            break (Some(code), false);
        }
        thread::sleep(Duration::from_millis(2));
    };

    if strict && str::from_utf8(&out).is_err() {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut truncated = false;
    let mut text = |data: &[u8]| {
        let mut value = String::from_utf8_lossy(data).into_owned();
        if value.len() > MAX_OUTPUT {
            value.truncate(value.floor_char_boundary(MAX_OUTPUT));
            truncated = true;
        }
        value
    };
    let stdout = text(&out);
    let stderr = text(&err);
    Ok(Some(Report {
        success: code == Some(0) && !truncated,
        timed_out,
        code: if truncated { None } else { code },
        stdout,
        stderr,
        truncated,
    }))
}
