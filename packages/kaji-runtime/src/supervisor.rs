use rustix::process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open, pidfd_send_signal};
use std::{
    fs::{self, File},
    io::{Error, Result},
    os::unix::fs::FileExt,
    process::Child,
    thread,
    time::{Duration, Instant},
};

pub(crate) fn status_number(file: &File, field: &str) -> Option<i32> {
    let mut buf = [0; 4096];
    let n = file.read_at(&mut buf, 0).ok()?;
    buf[..n].split(|&b| b == b'\n').find_map(|line| {
        let doc: serde_json::Value = serde_json::from_slice(line).ok()?;
        i32::try_from(doc.get(field)?.as_i64()?).ok()
    })
}

// Signal the pinned namespace init first so the launcher can reap it. Check
// parentage after opening the pidfd to exclude a recycled PID.
pub(crate) fn stop(child: &mut Child, status: &File) -> Result<()> {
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
