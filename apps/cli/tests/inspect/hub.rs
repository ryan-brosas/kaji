use super::super::rows;
use super::{QUESTION, Recording, history, run, run_scripted, unchanged};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5);
const AUTH: [(&str, &str); 3] = [
    ("Host", "hub.example"),
    ("X-Kaji-Viewer", "alice"),
    ("X-Kaji-View", "1"),
];

struct Hub<'a> {
    session: &'a Recording,
    child: Child,
    socket: PathBuf,
}

impl<'a> Hub<'a> {
    fn start(session: &'a Recording, input: Option<&str>) -> Self {
        let root = session.dir.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
        command
            .current_dir(root)
            .env_clear()
            .args([
                "hub",
                &session.id,
                "--state-dir",
                "state",
                "--socket-dir",
                "view",
            ])
            .args(["--origin", "https://hub.example", "--viewer", "alice"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        if input.is_some() {
            command.arg("--inspector").stdin(Stdio::piped());
        }
        let mut hub = Self {
            session,
            child: command.spawn().unwrap(),
            socket: root.join("view/hub.sock"),
        };
        if let Some(input) = input {
            hub.child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        let stdout = hub.child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = tx.send(result);
        });
        assert_eq!(rx.recv_timeout(WAIT).unwrap().unwrap(), "ready\n");
        hub
    }

    fn request(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> Response {
        let mut stream = UnixStream::connect(&self.socket).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.set_write_timeout(Some(WAIT)).unwrap();
        let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        self.no_cursors(&raw);
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert!(
            head.to_ascii_lowercase()
                .contains("\r\ncache-control: no-store")
        );
        Response {
            status,
            body: body.to_owned(),
        }
    }

    fn no_cursors(&self, text: &str) {
        for (index, cursor) in self.session.cursors.iter().enumerate() {
            assert!(!text.contains(cursor), "private cursor {index} leaked");
        }
    }

    fn signal(&mut self, signal: &str) {
        let child = &mut self.child;
        assert!(child.try_wait().unwrap().is_none(), "hub exited early");
        let id = child.id().to_string();
        assert!(
            Command::new("kill")
                .args([signal, &id])
                .status()
                .unwrap()
                .success()
        );
    }

    fn stop(mut self) {
        self.signal("-INT");
        let deadline = Instant::now() + WAIT;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "hub did not stop on SIGINT");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(self.child.wait().unwrap().success());
        assert!(!self.socket.exists());
    }
}

impl Drop for Hub<'_> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Response {
    status: u16,
    body: String,
}

impl Response {
    fn json(&self) -> Value {
        assert!(
            (200..300).contains(&self.status),
            "{} {}",
            self.status,
            self.body
        );
        serde_json::from_str(&self.body).unwrap()
    }

    fn denied(&self) {
        assert!(
            self.status >= 400,
            "unexpected response: {} {}",
            self.status,
            self.body
        );
    }
}

#[test]
fn refuses_origins_browsers_would_rewrite_before_opening_state() {
    let root = tempfile::tempdir().unwrap();
    for origin in [
        "https://HUB.example",
        "https://hub.example:443",
        "https://127.1",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .current_dir(root.path())
            .args(["hub", "1", "--state-dir", "missing", "--socket-dir", "view"])
            .args(["--origin", origin, "--viewer", "alice"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{origin}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn hub_reopens_report_with_authorized_identity_and_revokes_it_on_sighup() {
    for mode in ["direct", "guest"] {
        let session = Recording::new(mode);
        let root = session.dir.path();
        let id = session.id.as_str();
        let show = ["session", "show", id, "--state-dir", "state", "--json"];
        let trace = ["session", "trace", id, "--state-dir", "state", "--json"];
        let before = run(root, &show);
        let raw_trace = run(root, &trace);
        let expected: Value = serde_json::from_str(&raw_trace).unwrap();
        let [a, b, c] = &session.cursors;
        let input = json!([c, a, b, a, b]).to_string();
        let mut hub = Hub::start(&session, Some(&input));

        let response = hub.request("GET", "/api/session", &AUTH);
        // Trace v1 hashes the exact bytes of the event array, including field order.
        assert!(response.body.contains(raw_trace.trim()));
        let view = response.json();
        let report_trace = view["report"]["trace"].as_str().unwrap().to_owned();
        assert_eq!(report_trace.len(), 64);
        assert!(report_trace.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(
            view,
            json!({"v":1,"trace":expected,"report":{
                "trace":report_trace,"repeated":[2,3],"total":2,"truncated":false
            }}),
            "{mode}"
        );
        let mut same_origin = AUTH.to_vec();
        same_origin.extend([
            ("Origin", "https://hub.example"),
            ("Sec-Fetch-Site", "same-origin"),
        ]);
        assert_eq!(
            hub.request("GET", "/api/session", &same_origin).json(),
            view
        );
        let mut event_headers = AUTH.to_vec();
        event_headers.push(("X-Kaji-Trace", &report_trace));
        assert_eq!(
            hub.request("GET", "/api/event/3", &event_headers).json(),
            json!({"v":1,"event":{"trace":report_trace,"first":3,
                "kind":expected["events"][1]["kind"],"observations":[3,5]}}),
            "{mode}"
        );

        let mut denied = vec![vec![AUTH[0], AUTH[2]], AUTH[..2].to_vec()];
        for (index, value) in [(0, "other.example"), (1, "bob"), (2, "0")] {
            let mut headers = AUTH.to_vec();
            headers[index].1 = value;
            denied.push(headers);
        }
        for extra in [
            ("Origin", "https://other.example"),
            ("Sec-Fetch-Site", "cross-site"),
            ("X-Kaji-Viewer", "alice"),
        ] {
            let mut headers = AUTH.to_vec();
            headers.push(extra);
            denied.push(headers);
        }
        for mut headers in denied {
            hub.request("GET", "/api/session", &headers).denied();
            headers.push(("X-Kaji-Trace", &report_trace));
            hub.request("GET", "/api/event/3", &headers).denied();
        }
        hub.request("POST", "/api/session", &AUTH).denied();
        hub.request("GET", "/api/event/3", &AUTH).denied();
        hub.request("GET", "/api/event/1", &event_headers).denied();
        let other_trace = if report_trace == "0".repeat(64) {
            "1".repeat(64)
        } else {
            "0".repeat(64)
        };
        let mut other_headers = AUTH.to_vec();
        other_headers.push(("X-Kaji-Trace", &other_trace));
        hub.request("GET", "/api/event/3", &other_headers).denied();

        hub.signal("-HUP");
        let deadline = Instant::now() + WAIT;
        loop {
            let view = hub.request("GET", "/api/session", &AUTH).json();
            if view["report"].is_null() {
                assert_eq!(view, json!({"v":1,"trace":expected,"report":null}));
                break;
            }
            assert!(Instant::now() < deadline, "inspector was not revoked");
            thread::sleep(Duration::from_millis(10));
        }
        hub.request("GET", "/api/event/3", &event_headers).denied();
        hub.stop();
        assert_eq!(run(root, &show), before);
        assert_eq!(
            serde_json::from_str::<Value>(&run(root, &trace)).unwrap(),
            expected
        );
        unchanged(&root.join("repo"));
    }
}

#[test]
fn hub_without_inspector_shows_only_the_session_trace() {
    let session = Recording::new("direct");
    let root = session.dir.path();
    let id = session.id.as_str();
    let show = ["session", "show", id, "--state-dir", "state", "--json"];
    let before = run(root, &show);
    let trace = ["session", "trace", id, "--state-dir", "state", "--json"];
    let expected: Value = serde_json::from_str(&run(root, &trace)).unwrap();
    let hub = Hub::start(&session, None);
    assert_eq!(
        hub.request("GET", "/api/session", &AUTH).json(),
        json!({"v":1,"trace":expected,"report":null})
    );
    let mut event_headers = AUTH.to_vec();
    event_headers.push((
        "X-Kaji-Trace",
        "0000000000000000000000000000000000000000000000000000000000000000",
    ));
    hub.request("GET", "/api/event/3", &event_headers).denied();
    hub.stop();
    assert_eq!(run(root, &show), before);
    unchanged(&root.join("repo"));
}

#[test]
fn page_requests_check_identity_before_resolving_one_reference() {
    let session = Recording::new("direct");
    let hub = Hub::start(&session, None);
    let mut headers = AUTH.to_vec();
    let unknown = ("X-Kaji-Page", "00000000000000000000000000000000");
    headers.push(unknown);
    headers[1].1 = "other";
    assert_eq!(hub.request("GET", "/api/session", &headers).status, 403);
    headers[1] = AUTH[1];
    assert_eq!(hub.request("GET", "/api/session", &headers).status, 410);
    headers.push(unknown);
    assert_eq!(hub.request("GET", "/api/session", &headers).status, 400);
    hub.stop();
}

#[test]
fn hub_walks_pinned_history_while_the_cli_appends() {
    for mode in ["direct", "guest"] {
        let session = Recording::new(mode);
        let root = session.dir.path();
        let id = session.id.as_str();
        let flags = ["--state-dir", "state", "--json"];
        let mut log = rows(&run(root, &[&["session", "show", id][..], &flags].concat()));
        let parent = log.iter().find(|e| e["kind"] == "answer").unwrap()["cursor"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut revision = log.last().unwrap()["revision"].to_string();
        let mut append = || {
            let child = run_scripted(
                &root.join("repo"),
                "../state",
                mode,
                &[
                    "session",
                    "branch",
                    id,
                    "--from",
                    &parent,
                    "--expected",
                    &revision,
                    QUESTION,
                ],
                0,
            );
            revision = child.last().unwrap()["revision"].to_string();
            child
        };
        for _ in 0..16 {
            log.extend(append());
        }
        let events = history(&log);
        assert!((300..=512).contains(&events.len()));
        let through = events.last().unwrap()["cursor"].as_str().unwrap();
        let split = events[events.len() - 257]["cursor"].as_str().unwrap();
        let trace = |range: &[&str]| {
            run(
                root,
                &[&["session", "trace", id][..], &flags, range].concat(),
            )
        };
        let hub = Hub::start(&session, None);
        let tail = hub.request("GET", "/api/session", &AUTH);
        assert!(tail.body.contains(trace(&["--after", split]).trim()));
        let page = tail.json();
        let older = page["page"]["older"].as_str().unwrap();
        let current = page["page"]["current"].as_str().unwrap();
        assert_ne!(current, older);
        let headers = |key| {
            let mut headers = AUTH.to_vec();
            headers.push(("X-Kaji-Page", key));
            headers
        };
        append();
        let verify = || run(root, &[&["session", "verify", id][..], &flags].concat());
        let before = verify();
        let pinned = hub.request("GET", "/api/session", &headers(current));
        assert!(
            pinned
                .body
                .contains(trace(&["--after", split, "--through", through]).trim())
        );
        assert_eq!(pinned.json()["page"], page["page"]);
        let previous = hub.request("GET", "/api/session", &headers(older));
        assert!(previous.body.contains(trace(&["--through", split]).trim()));
        assert_eq!(
            previous.json()["page"],
            json!({"current":older,"older":null})
        );
        for event in &events {
            let cursor = event["cursor"].as_str().unwrap();
            assert!(!previous.body.contains(cursor) && !tail.body.contains(cursor));
        }
        let latest = hub.request("GET", "/api/session", &AUTH).json();
        assert_ne!(latest["page"]["current"], current);
        assert_eq!(latest["trace"]["through_head"], true);
        hub.stop();

        let restarted = Hub::start(&session, None);
        assert_eq!(
            restarted
                .request("GET", "/api/session", &headers(older))
                .status,
            410
        );
        assert_eq!(
            restarted.request("GET", "/api/session", &AUTH).json()["trace"],
            latest["trace"]
        );
        restarted.stop();
        assert_eq!(verify(), before);
        unchanged(&root.join("repo"));
    }
}
