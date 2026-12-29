use serde_json::Value;
use std::{
    io::Write,
    process::{Command, Stdio},
};

// A dedicated Linux subreaper adopts only these clients' detached workers,
// including a duplicate that exits before writing the journal.
const OBSERVER: &str = r#"
import ctypes, json, os, signal, subprocess, sys

def timeout(*_):
    raise TimeoutError("start or detached worker stalled")

def cleanup():
    # A worker can have its own process group. Reap each generation as
    # the subreaper adopts it. Only signal our own unreaped children.
    while True:
        try:
            os.waitid(os.P_ALL, 0, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        except ChildProcessError:
            return
        children = subprocess.check_output(["/usr/bin/ps", "--ppid", str(os.getpid()), "-o", "pid="])
        for pid in map(int, children.split()):
            try:
                if not os.waitpid(pid, os.WNOHANG)[0]:
                    os.kill(pid, signal.SIGKILL)
                    os.waitpid(pid, 0)
            except ChildProcessError:
                pass  # ps itself was already reaped

PR_SET_CHILD_SUBREAPER = 36
assert ctypes.CDLL(None).prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0
start = sys.argv[1:]
request = sys.stdin.buffer.read()
signal.signal(signal.SIGALRM, timeout)
signal.alarm(15)
try:
    with open("/dev/full", "wb") as full:
        lost = subprocess.run(start, input=request, stdout=full)
    assert lost.returncode == 1, lost
    # Count any launch before retrying, without waiting for it to finish.
    try:
        os.waitid(os.P_ALL, 0, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        launched = True
    except ChildProcessError:
        launched = False
    retry = subprocess.run(start, input=request, stdout=subprocess.PIPE, check=True)
    workers = []
    while True:
        try:
            pid, status = os.waitpid(-1, 0)
        except ChildProcessError:
            break
        workers.append((pid, os.waitstatus_to_exitcode(status)))
    assert bool(workers) == launched, "retry launched the first worker"
except BaseException:
    signal.alarm(0)
    cleanup()
    raise
print(json.dumps([json.loads(retry.stdout), workers]))
"#;

pub fn retry(start: Command, request: &[u8]) -> (Value, Option<i32>) {
    let mut observer = Command::new("/usr/bin/python3");
    observer
        .env_clear()
        .envs(
            start
                .get_envs()
                .filter_map(|(key, value)| value.map(|v| (key, v))),
        )
        .args(["-I", "-c", OBSERVER])
        .arg(start.get_program())
        .args(start.get_args())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = start.get_current_dir() {
        observer.current_dir(dir);
    }
    let mut child = observer.spawn().unwrap();
    child.stdin.take().unwrap().write_all(request).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let (receipt, workers): (Value, Vec<(u32, i32)>) =
        serde_json::from_slice(&output.stdout).unwrap();
    match workers.as_slice() {
        [] => (receipt, None),
        [(_, exit)] => (receipt, Some(*exit)),
        _ => panic!("multiple detached workers: {workers:?}"),
    }
}
