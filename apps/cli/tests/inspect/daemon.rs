use super::{QUESTION, checkout, rows, unchanged};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(10);

fn wait_for<T>(description: &str, mut observe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(result) = observe() {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
        thread::sleep(POLL);
    }
}

struct Capture {
    child: Child,
    stdout: File,
    stderr: File,
}

impl Capture {
    fn spawn(command: &mut Command) -> Self {
        let stdout = tempfile::tempfile().unwrap();
        let stderr = tempfile::tempfile().unwrap();
        let child = command
            .stdout(Stdio::from(stdout.try_clone().unwrap()))
            .stderr(Stdio::from(stderr.try_clone().unwrap()))
            .spawn()
            .unwrap();
        Self {
            child,
            stdout,
            stderr,
        }
    }

    fn wait(&mut self) -> (ExitStatus, String, String) {
        let status = wait_for("CLI process exit", || self.child.try_wait().unwrap());
        let read = |file: &mut File| {
            file.seek(SeekFrom::Start(0)).unwrap();
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            text
        };
        (status, read(&mut self.stdout), read(&mut self.stderr))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

// Match the private checkout and socket directory before signaling a PID, even
// during unwinding when a launcher may have failed before reporting its owner.
struct Daemons {
    root: PathBuf,
    socket_dir: PathBuf,
    executable: PathBuf,
    launchers: Vec<Capture>,
}

impl Daemons {
    fn new(root: &Path, socket_dir: &Path) -> Self {
        Self {
            root: fs::canonicalize(root).unwrap(),
            socket_dir: socket_dir.to_owned(),
            executable: fs::canonicalize(env!("CARGO_BIN_EXE_kaji")).unwrap(),
            launchers: Vec::new(),
        }
    }

    fn command(&self, state: &Path, mode: &str, session: Option<&str>) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
        command
            .current_dir(&self.root)
            .env_clear()
            .args(["daemon", "start"]);
        if let Some(session) = session {
            command.args(["--session", session]);
        } else {
            command.arg("--new");
        }
        command
            .args(["--profile", "scripted", "--mode", mode, "--state-dir"])
            .arg(state)
            .arg("--socket-dir")
            .arg(&self.socket_dir);
        if session.is_none() {
            command.arg("--pause-after-tool");
        }
        command
    }

    fn launch(&mut self, state: &Path, mode: &str, session: Option<&str>) -> usize {
        let mut command = self.command(state, mode, session);
        self.launchers.push(Capture::spawn(&mut command));
        self.launchers.len() - 1
    }

    fn reject(&self, state: &Path, mode: &str, session: Option<&str>) {
        let mut command = self.command(state, mode, session);
        let (status, stdout, _) = Capture::spawn(&mut command).wait();
        assert!(!status.success() && stdout.is_empty(), "{status} {stdout}");
    }

    fn result(&mut self, index: usize) -> Value {
        let (status, stdout, stderr) = self.launchers[index].wait();
        assert!(status.success(), "launcher failed: {status}, {stderr}");
        assert!(
            stdout.ends_with('\n'),
            "incomplete launcher output: {stdout:?}"
        );
        let lines: Vec<_> = stdout.lines().collect();
        assert_eq!(lines.len(), 1, "launcher output: {stdout:?}");
        let result: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(result.as_object().unwrap().len(), 3, "{result}");
        assert!(!result["session"].as_str().unwrap().is_empty());
        let instance = result["instance"].as_str().unwrap();
        assert_eq!(instance.len(), 16);
        assert!(instance.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let pid = u32::try_from(result["pid"].as_u64().unwrap()).unwrap();
        assert_ne!(pid, 0);
        assert!(self.owns(pid), "launcher reported a foreign PID {pid}");
        result
    }

    fn owns(&self, pid: u32) -> bool {
        let proc = PathBuf::from(format!("/proc/{pid}"));
        if fs::read_link(proc.join("exe")).ok().as_ref() != Some(&self.executable)
            || fs::read_link(proc.join("cwd")).ok().as_ref() != Some(&self.root)
        {
            return false;
        }
        let Ok(args) = fs::read(proc.join("cmdline")) else {
            return false;
        };
        let args: Vec<_> = args.split(|byte| *byte == 0).collect();
        args.contains(&b"--owner".as_slice())
            && args.windows(2).any(|pair| {
                pair[0] == b"--socket-dir"
                    && pair[1] == self.socket_dir.to_str().unwrap().as_bytes()
            })
    }

    fn owners(&self) -> Vec<u32> {
        fs::read_dir("/proc")
            .unwrap()
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .filter(|pid| self.owns(*pid))
            .collect()
    }

    fn signal(&self, pid: u32, signal: &str) {
        assert!(self.owns(pid), "refusing to signal foreign PID {pid}");
        let result = Command::new("kill")
            .args([signal, &pid.to_string()])
            .status()
            .unwrap();
        assert!(result.success(), "could not signal owner {pid}");
    }
}

impl Drop for Daemons {
    fn drop(&mut self) {
        // Reap any competing launcher before finding its resident child.
        for launcher in &mut self.launchers {
            let deadline = Instant::now() + WAIT;
            while matches!(launcher.child.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(POLL);
            }
            if matches!(launcher.child.try_wait(), Ok(None)) {
                let _ = launcher.child.kill();
                let _ = launcher.child.wait();
            }
        }
        let owners = self.owners();
        for pid in &owners {
            if self.owns(*pid) {
                let _ = Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .status();
            }
        }
        let deadline = Instant::now() + WAIT;
        while owners.iter().any(|pid| self.owns(*pid)) && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        for pid in &owners {
            if self.owns(*pid) {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
            }
        }
        let deadline = Instant::now() + WAIT;
        while owners.iter().any(|pid| self.owns(*pid)) && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        if owners.iter().any(|pid| self.owns(*pid)) {
            eprintln!(
                "could not stop a test daemon in {}",
                self.socket_dir.display()
            );
        }
    }
}

struct Client(BufReader<UnixStream>);

impl Client {
    fn open(socket: &Path) -> Self {
        let stream = UnixStream::connect(socket).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.set_write_timeout(Some(WAIT)).unwrap();
        Self(BufReader::new(stream))
    }

    fn connect(socket: &Path, session: &str, instance: &str) -> Self {
        let mut client = Self::open(socket);
        let hello = client.request(json!({"id":"hello","body":{
            "op":"hello","major":1,"minor":0,"required":["control","receipt","verify"]
        }}));
        assert_eq!(hello["id"], "hello");
        assert_eq!(hello["ok"]["session"], session);
        assert_eq!(hello["ok"]["instance"], instance);
        client
    }

    fn send(&mut self, request: Value) {
        writeln!(self.0.get_mut(), "{request}").unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        assert_ne!(self.0.read_line(&mut line).unwrap(), 0, "socket closed");
        assert!(line.ends_with('\n'));
        serde_json::from_str(&line).unwrap()
    }

    fn request(&mut self, request: Value) -> Value {
        self.send(request);
        self.receive()
    }

    fn closed(&mut self) {
        let mut byte = [0];
        assert_eq!(
            self.0.read(&mut byte).unwrap(),
            0,
            "owner socket remained open"
        );
    }
}

fn cli(root: &Path, args: &[&str]) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
    command.current_dir(root).env_clear().args(args);
    let (status, stdout, stderr) = Capture::spawn(&mut command).wait();
    assert!(status.success(), "{args:?}: {status}, {stderr}");
    rows(&stdout)
}

fn history(root: &Path, state: &str, session: &str) -> Vec<Value> {
    let mut events = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..10 {
        let mut args = vec![
            "session",
            "history",
            session,
            "--state-dir",
            state,
            "--json",
        ];
        if let Some(cursor) = &after {
            args.extend(["--after", cursor.as_str()]);
        }
        let mut page = cli(root, &args);
        let end = page.pop().unwrap();
        assert_eq!(end["kind"], "page");
        events.extend(page);
        if end["payload"]["more"] == false {
            return events;
        }
        after = Some(end["payload"]["next"].as_str().unwrap().to_owned());
    }
    panic!("history exceeded ten pages");
}

#[test]
fn competing_daemon_launches_recover_the_committed_queue_in_both_modes() {
    for mode in ["direct", "guest"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        checkout(&root);
        let state = temp.path().join("state");
        let state_arg = state.to_str().unwrap();
        let socket_dir = temp.path().join("socket");
        let socket = socket_dir.join("owner.sock");
        let mut daemons = Daemons::new(&root, &socket_dir);

        let first = daemons.launch(&state, mode, None);
        let second = daemons.launch(&state, mode, None);
        let first = daemons.result(first);
        let second = daemons.result(second);
        assert_eq!(
            first, second,
            "competing launchers started different owners"
        );
        assert_eq!(daemons.owners().len(), 1);
        let session = first["session"].as_str().unwrap();
        daemons.reject(
            &state,
            if mode == "guest" { "direct" } else { "guest" },
            Some(session),
        );
        daemons.reject(&temp.path().join("other"), mode, Some(session));
        let other = Daemons::new(&root, &temp.path().join("other-socket"));
        other.reject(&state, mode, Some(session));
        assert_eq!(daemons.owners().len(), 1);
        let instance = first["instance"].as_str().unwrap();
        let pid = first["pid"].as_u64().unwrap() as u32;
        let connect_changes = |instance: &str| {
            let mut reader = Client::open(&socket);
            let hello = reader.request(json!({"id":"hello","body":{
                "op":"hello","major":1,"minor":0,"required":["changes"]
            }}));
            assert_eq!(hello["ok"]["features"], json!(["changes"]));
            assert_eq!(hello["ok"]["instance"], instance);
            assert!(hello["ok"].get("session").is_none());
            reader
        };
        let changes = |reader: &mut Client, after: &str| {
            let reply = reader.request(json!({"id":"changes","body":{
                "op":"changes","after":after
            }}));
            assert_eq!(reply["id"], "changes");
            let page = reply["ok"].clone();
            assert_eq!(page.as_object().unwrap().len(), 2);
            let next = page["next"].as_str().unwrap();
            assert!(
                next.len() == 64 && next.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            );
            page
        };
        let mut reader = connect_changes(instance);
        let empty = changes(&mut reader, "start");
        assert!(empty["trace"].is_null());
        let origin = empty["next"].as_str().unwrap().to_owned();
        let show = [
            "session",
            "show",
            session,
            "--state-dir",
            state_arg,
            "--json",
        ];
        let queue = [
            "session",
            "queue",
            session,
            "--state-dir",
            state_arg,
            "--json",
        ];
        let receipt = [
            "session",
            "receipt",
            session,
            "--state-dir",
            state_arg,
            "--command",
            "12",
            "--json",
        ];
        let mut client = Client::connect(&socket, session, instance);
        let idle = client.request(json!({"id":"idle","body":{"op":"status","session":session}}));
        assert_eq!(idle["id"], "idle");
        assert_eq!(idle["ok"]["status"], "idle");
        assert!(idle["ok"]["revision"].is_string());
        assert!(idle["ok"]["turn"].is_null());
        let initial = cli(&root, &show);
        assert_eq!(initial.len(), 1, "new owner performed work: {initial:?}");
        assert_eq!(initial[0]["kind"], "status");
        assert_eq!(initial[0]["payload"]["status"], "idle");
        assert_eq!(
            cli(&root, &queue)[0]["payload"],
            json!({"steering":[],"follow_ups":[]})
        );

        let ask = client.request(json!({"id":"ask","body":{
            "op":"ask","session":session,"command":"11","text":QUESTION
        }}));
        assert_eq!(ask["id"], "ask");
        assert_eq!(ask["ok"]["command"], "11");
        assert_eq!(ask["ok"]["admitted"], true);
        assert!(ask["ok"]["revision"].is_string());
        let turn = ask["ok"]["turn"].as_str().unwrap();

        let mut lost = Client::connect(&socket, session, instance);
        lost.send(json!({"id":"lost","body":{
            "op":"follow_up","session":session,"command":"12","text":QUESTION
        }}));
        let original = wait_for("follow-up admission", || {
            let reply =
                client.request(json!({"id":"receipt","body":{"op":"receipt","command":"12"}}));
            assert_eq!(reply["id"], "receipt");
            (reply["ok"]["admitted"] == true).then(|| reply["ok"].clone())
        });
        assert_eq!(original["command"], "12");
        assert!(original["revision"].is_string());
        assert!(original["turn"].is_null());
        let admitted = cli(&root, &receipt);
        assert_eq!(admitted[0]["payload"]["admitted"], true);
        assert_eq!(
            admitted[0]["revision"].to_string(),
            original["revision"].as_str().unwrap()
        );
        assert!(admitted[0]["turn"].is_null());
        assert_eq!(
            cli(&root, &queue)[0]["payload"],
            json!({"steering":[],"follow_ups":["12"]})
        );
        drop(lost);

        let settled = wait_for("the first tool settlement", || {
            let events = cli(&root, &show);
            let settlement = if mode == "guest" {
                "guest_settled"
            } else {
                "tool_settled"
            };
            let ready = events.iter().any(|row| row["kind"] == settlement);
            ready.then_some(events)
        });
        assert!(!settled.iter().any(|row| row["kind"] == "answer"));

        let read_queue = |client: &mut Client| {
            let reply = client.request(json!({"id":"q","body":{"op":"queued","session":session}}));
            assert_eq!(reply["id"], "q");
            assert_eq!(reply["ok"].as_object().unwrap().len(), 4);
            reply["ok"].clone()
        };
        let expected = settled.last().unwrap()["revision"].to_string();
        let private_steering = "private steering input for this socket test";
        let steer = |id: &str, command: &str, text: &str| {
            json!({"id":id,"body":{"op":"steer","session":session,
                "command":command,"turn":turn,"expected":expected,"text":text}})
        };
        let mut lost_steer = Client::connect(&socket, session, instance);
        lost_steer.send(steer("lost-steer", "14", private_steering));
        let original_steer = wait_for("steering admission", || {
            let reply =
                client.request(json!({"id":"receipt","body":{"op":"receipt","command":"14"}}));
            (reply["ok"]["admitted"] == true).then(|| reply["ok"].clone())
        });
        drop(lost_steer);
        assert_eq!(original_steer["turn"], turn);
        let pending = wait_for("steering in the owner's queue", || {
            let pending = read_queue(&mut client);
            (pending["revision"] == original_steer["revision"]).then_some(pending)
        });
        let queue_row = &cli(&root, &queue)[0];
        assert_eq!(
            pending,
            json!({
                "revision":queue_row["revision"].to_string(), "cursor":queue_row["cursor"],
                "steering":["14"], "follow_ups":["12"]
            })
        );
        let stale = client.request(steer("stale", "15", private_steering));
        assert_eq!(stale, json!({"id":"stale","error":"conflict"}));
        let rejected = client.request(json!({"id":"r","body":{"op":"receipt","command":"15"}}));
        assert_eq!(rejected["ok"]["admitted"], false);

        let pending_changes = changes(&mut reader, &origin);
        assert_ne!(pending_changes["next"].as_str().unwrap(), origin);
        let trace = pending_changes["trace"].as_str().unwrap();
        for private in [session, QUESTION, private_steering] {
            assert!(!trace.contains(private));
        }
        let before_crash: Value = serde_json::from_str(trace).unwrap();
        assert_eq!(before_crash["through_head"], true);
        let before_crash = before_crash["events"].as_array().unwrap().clone();
        assert!(!before_crash.is_empty() && before_crash.len() <= 32);
        let mut watch = Client::connect(&socket, session, instance);
        daemons.signal(pid, "-KILL");
        watch.closed();
        wait_for("crashed owner exit", || (!daemons.owns(pid)).then_some(()));
        assert_eq!(
            cli(&root, &queue)[0]["payload"],
            json!({"steering":["14"],"follow_ups":["12"]})
        );

        let restarted = daemons.launch(&state, mode, Some(session));
        let restarted = daemons.result(restarted);
        assert_eq!(restarted["session"], session);
        assert_ne!(restarted["instance"], instance);
        let next_instance = restarted["instance"].as_str().unwrap();
        let next_pid = restarted["pid"].as_u64().unwrap() as u32;
        assert_eq!(daemons.owners().len(), 1);
        let mut reader = connect_changes(next_instance);
        let recovered = changes(&mut reader, &origin);
        let recovered: Value = serde_json::from_str(recovered["trace"].as_str().unwrap()).unwrap();
        assert!(
            recovered["events"]
                .as_array()
                .unwrap()
                .starts_with(&before_crash)
        );
        let after = changes(&mut reader, pending_changes["next"].as_str().unwrap());
        let suffix: Value = serde_json::from_str(after["trace"].as_str().unwrap()).unwrap();
        assert_eq!(suffix["events"].as_array().unwrap().len(), 1);
        assert_eq!(suffix["events"][0]["kind"], "stopped");
        assert_eq!(suffix["through_head"], true);
        let mut client = Client::connect(&socket, session, next_instance);
        let held = client.request(json!({"id":"held","body":{"op":"status","session":session}}));
        assert_eq!(held["ok"]["status"], "held");
        assert_eq!(held["ok"]["turn"], turn);
        let queued = read_queue(&mut client);
        assert_eq!(queued["revision"], held["ok"]["revision"]);
        assert_eq!(queued["steering"], json!(["14"]));
        assert_eq!(queued["follow_ups"], json!(["12"]));
        let retry_steer = client.request(steer("again", "14", private_steering));
        assert_eq!(retry_steer, json!({"id":"again","ok":original_steer}));
        let changed = client.request(steer("conflict", "14", "changed"));
        assert_eq!(changed, json!({"id":"conflict","error":"conflict"}));
        let retry = client.request(json!({"id":"retry","body":{
            "op":"follow_up","session":session,"command":"12","text":QUESTION
        }}));
        assert_eq!(retry, json!({"id":"retry","ok":original}));
        let conflict = client.request(json!({"id":"conflict","body":{
            "op":"follow_up","session":session,"command":"12","text":"changed"
        }}));
        assert_eq!(conflict, json!({"id":"conflict","error":"conflict"}));
        assert_eq!(
            cli(&root, &queue)[0]["payload"],
            json!({"steering":["14"],"follow_ups":["12"]})
        );

        let withdrawn = client.request(json!({"id":"withdraw","body":{
            "op":"withdraw","session":session,"command":"16","queued":"14",
            "expected":queued["revision"]
        }}));
        assert_eq!(withdrawn["ok"]["admitted"], true);
        assert_eq!(withdrawn["ok"]["turn"], turn);
        let after_withdrawal = read_queue(&mut client);
        assert_eq!(after_withdrawal["revision"], withdrawn["ok"]["revision"]);
        assert_eq!(after_withdrawal["steering"], json!([]));
        assert_eq!(after_withdrawal["follow_ups"], json!(["12"]));
        let revision = after_withdrawal["revision"].as_str().unwrap();

        let resume = client.request(json!({"id":"resume","body":{
            "op":"resume","session":session,"command":"13","turn":turn,"expected":revision
        }}));
        assert_eq!(resume["id"], "resume");
        assert_eq!(resume["ok"]["command"], "13");
        assert_eq!(resume["ok"]["admitted"], true);
        assert_eq!(resume["ok"]["turn"], turn);
        assert!(resume["ok"]["revision"].is_string());
        wait_for("the queued follow-up to finish", || {
            let events = cli(&root, &show);
            (events.last().unwrap()["payload"]["status"] == "finished").then_some(())
        });
        let events = history(&root, state_arg, session);
        let promoted: Vec<_> = events
            .iter()
            .filter(|row| row["kind"] == "promoted")
            .collect();
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0]["payload"]["command"], "12");
        let steering_events: Vec<_> = events
            .iter()
            .filter(|row| row["payload"]["command"] == "14")
            .map(|row| row["kind"].as_str().unwrap())
            .collect();
        assert_eq!(steering_events, ["accepted", "withdrawn"]);
        let public = format!("{retry_steer}{withdrawn}{after_withdrawal}{events:?}");
        for input in [private_steering, QUESTION] {
            assert!(!public.contains(input));
        }
        assert_eq!(
            cli(&root, &queue)[0]["payload"],
            json!({"steering":[],"follow_ups":[]})
        );
        let after = client.request(json!({"id":"after","body":{"op":"receipt","command":"12"}}));
        assert_eq!(after, json!({"id":"after","ok":original}));
        let after_steer = client.request(json!({"id":"after-steer","body":{
            "op":"receipt","command":"14"
        }}));
        assert_eq!(after_steer, json!({"id":"after-steer","ok":original_steer}));

        let first_page = changes(&mut reader, &origin);
        let token = first_page["next"].as_str().unwrap().to_owned();
        let saved = changes(&mut reader, &token);
        assert!(saved["trace"].is_string());
        let mut head = token.clone();
        let mut page = saved.clone();
        for _ in 0..=events.len() {
            if page["trace"].is_null() {
                break;
            }
            assert!(page["trace"].is_string());
            let next = page["next"].as_str().unwrap();
            assert_ne!(next, head);
            head = next.to_owned();
            page = changes(&mut reader, &head);
        }
        assert_eq!(page, json!({"trace":null,"next":head.as_str()}));

        let mut watch = Client::connect(&socket, session, next_instance);
        daemons.signal(next_pid, "-TERM");
        watch.closed();
        wait_for("owner shutdown", || (!daemons.owns(next_pid)).then_some(()));
        wait_for("socket cleanup", || (!socket.exists()).then_some(()));

        let reopened = daemons.launch(&state, mode, Some(session));
        let reopened = daemons.result(reopened);
        assert_eq!(reopened["session"], session);
        let reopened_instance = reopened["instance"].as_str().unwrap();
        assert_ne!(reopened_instance, next_instance);
        assert_eq!(history(&root, state_arg, session), events);
        let mut reader = connect_changes(reopened_instance);
        assert_eq!(changes(&mut reader, &token), saved);
        assert_eq!(
            changes(&mut reader, &head),
            json!({"trace":null,"next":head.as_str()})
        );
        let reopened_pid = reopened["pid"].as_u64().unwrap() as u32;
        daemons.signal(reopened_pid, "-TERM");
        reader.closed();
        wait_for("reopened owner shutdown", || {
            (!daemons.owns(reopened_pid)).then_some(())
        });
        wait_for("socket cleanup", || (!socket.exists()).then_some(()));
        unchanged(&root);
    }
}

#[test]
fn private_endpoint_rejects_checkout_links_public_directories_and_unrelated_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    let state = temp.path().join("state");
    let dir = temp.path().join("run");
    let link = temp.path().join("link");
    symlink(&dir, &link).unwrap();
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    for path in [root.join("run"), dir.clone(), state.clone()] {
        Daemons::new(&root, &path).reject(&state, "direct", None);
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    Daemons::new(&root, &link).reject(&state, "direct", None);
    let file = dir.join("owner.sock");
    fs::write(&file, b"keep").unwrap();
    Daemons::new(&root, &dir).reject(&state, "direct", None);
    assert_eq!(fs::read(file).unwrap(), b"keep");
    assert!(!state.exists());
    unchanged(&root);
}

#[test]
fn drain_preserves_an_outstanding_follow_up_until_withdrawal_allows_idle_exit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    let state = temp.path().join("state");
    let dir = temp.path().join("run");
    let socket = dir.join("owner.sock");
    let mut daemons = Daemons::new(&root, &dir);
    let first = daemons.launch(&state, "direct", None);
    let ready = daemons.result(first);
    let session = ready["session"].as_str().unwrap();
    let mut client = Client::connect(&socket, session, ready["instance"].as_str().unwrap());
    for (op, id) in [("ask", "1"), ("follow_up", "2")] {
        let reply = client.request(json!({"id":id,"body":{
            "op":op,"session":session,"command":id,"text":QUESTION
        }}));
        assert_eq!(reply["ok"]["admitted"], true);
    }
    let show = [
        "session",
        "show",
        session,
        "--state-dir",
        state.to_str().unwrap(),
        "--json",
    ];
    wait_for("paused after a tool", || {
        cli(&root, &show)
            .iter()
            .any(|row| row["kind"] == "tool_settled")
            .then_some(())
    });
    // A partial request must not hold the owner open during shutdown.
    client.0.get_mut().write_all(b"{").unwrap();
    let pid = ready["pid"].as_u64().unwrap() as u32;
    daemons.signal(pid, "-TERM");
    client.closed();
    wait_for("graceful exit", || (!daemons.owns(pid)).then_some(()));
    assert!(!socket.exists());

    let mut restart = daemons.command(&state, "direct", Some(session));
    daemons
        .launchers
        .push(Capture::spawn(restart.args(["--idle-seconds", "1"])));
    let ready = daemons.result(1);
    thread::sleep(Duration::from_millis(1400));
    let mut client = Client::connect(&socket, session, ready["instance"].as_str().unwrap());
    let held = client.request(json!({"id":"s","body":{"op":"status","session":session}}));
    assert_eq!(held["ok"]["status"], "held");
    let withdrawn = client.request(json!({"id":"w","body":{
        "op":"withdraw","session":session,"command":"3","queued":"2",
        "expected":held["ok"]["revision"]
    }}));
    assert_eq!(withdrawn["ok"]["admitted"], true);
    drop(client);
    wait_for("idle exit", || {
        (!socket.exists() && daemons.owners().is_empty()).then_some(())
    });
    unchanged(&root);
}
