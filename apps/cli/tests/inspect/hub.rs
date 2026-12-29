use super::super::{MARKER, rows};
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

    fn events(&self, headers: &[(&str, &str)]) -> EventStream {
        self.try_events(headers).expect("event stream rejected")
    }

    fn try_events(&self, headers: &[(&str, &str)]) -> Result<EventStream, u16> {
        let mut stream = UnixStream::connect(&self.socket).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.set_write_timeout(Some(WAIT)).unwrap();
        let mut request = String::from("GET /api/events HTTP/1.0\r\nConnection: close\r\n");
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).unwrap();

        // Do not read ahead into the event body when a test leaves it unread.
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            assert_eq!(stream.read(&mut byte).unwrap(), 1);
            head.push(byte[0]);
        }
        let head = std::str::from_utf8(&head).unwrap();
        self.no_cursors(head);
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        if status != 200 {
            return Err(status);
        }
        let head = head.to_ascii_lowercase();
        assert!(head.contains("\r\ncontent-type: text/event-stream"));
        assert!(head.contains("\r\ncache-control: no-store"));
        Ok(EventStream {
            reader: BufReader::new(stream),
            wire: Vec::new(),
        })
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

#[derive(Debug, PartialEq)]
struct SseEvent {
    event: String,
    id: String,
    data: String,
}

struct EventStream {
    reader: BufReader<UnixStream>,
    wire: Vec<u8>,
}

impl EventStream {
    fn next(&mut self) -> Option<SseEvent> {
        let (mut event, mut id, mut data) = (None, None, None);
        loop {
            let mut line = String::new();
            if self.reader.read_line(&mut line).unwrap() == 0 {
                assert!(event.is_none() && id.is_none() && data.is_none());
                return None;
            }
            assert!(line.ends_with('\n'), "incomplete SSE line");
            self.wire.extend_from_slice(line.as_bytes());
            let line = line.trim_end_matches(&['\r', '\n'][..]);
            if line.is_empty() {
                if event.is_none() && id.is_none() && data.is_none() {
                    continue;
                }
                return Some(SseEvent {
                    event: event.unwrap(),
                    id: id.unwrap(),
                    data: data.unwrap(),
                });
            }
            if line.starts_with(':') {
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value).to_owned();
            match field {
                "event" => assert!(event.replace(value).is_none()),
                "id" => assert!(id.replace(value).is_none()),
                "data" => assert!(data.replace(value).is_none()),
                _ => {}
            }
        }
    }
}

fn assert_event_id(id: &str) {
    assert_eq!(id.len(), 32);
    assert!(
        id.bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );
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
fn event_stream_authenticates_before_validating_resume_headers() {
    let session = Recording::new("direct");
    let hub = Hub::start(&session, None);
    let unknown = "00000000000000000000000000000000";

    let mut headers = AUTH.to_vec();
    headers[1].1 = "other";
    headers.push(("Last-Event-ID", "malformed"));
    assert_eq!(hub.request("GET", "/api/events", &headers).status, 403);
    headers[1] = AUTH[1];
    headers[2].1 = "0";
    assert_eq!(hub.request("GET", "/api/events", &headers).status, 403);
    assert_eq!(hub.request("GET", "/api/events", &AUTH[..2]).status, 403);

    for token in [
        "",
        "0",
        "0000000000000000000000000000000",
        "000000000000000000000000000000000",
        "0000000000000000000000000000000G",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        let mut headers = AUTH.to_vec();
        headers.push(("Last-Event-ID", token));
        assert_eq!(
            hub.request("GET", "/api/events", &headers).status,
            400,
            "{token:?}"
        );
    }
    let mut headers = AUTH.to_vec();
    headers.push(("Last-Event-ID", unknown));
    assert_eq!(hub.request("GET", "/api/events", &headers).status, 410);
    headers.push(("Last-Event-ID", unknown));
    assert_eq!(hub.request("GET", "/api/events", &headers).status, 400);
    for name in ["X-Kaji-Page", "X-Kaji-Trace"] {
        let mut headers = AUTH.to_vec();
        headers.push((name, unknown));
        assert_eq!(hub.request("GET", "/api/events", &headers).status, 400);
        headers.push(("Last-Event-ID", unknown));
        assert_eq!(hub.request("GET", "/api/events", &headers).status, 400);
    }
    hub.stop();
}

#[test]
fn full_stream_capacity_does_not_block_the_session_timeline() {
    let session = Recording::new("guest");
    let root = session.dir.path();
    let id = session.id.as_str();
    let flags = ["--state-dir", "state", "--json"];
    let log = rows(&run(root, &[&["session", "show", id][..], &flags].concat()));
    let after = history(&log).last().unwrap()["cursor"].as_str().unwrap();
    let trace = |range: &[&str]| {
        run(
            root,
            &[&["session", "trace", id][..], &flags, range].concat(),
        )
    };
    let expected_snapshot = trace(&[]);
    let hub = Hub::start(&session, None);
    let mut initial = hub.events(&AUTH);
    let snapshot = initial.next().unwrap();
    assert_eq!(snapshot.event, "snapshot");
    assert_event_id(&snapshot.id);
    assert_eq!(snapshot.data, expected_snapshot.trim());
    assert!(initial.next().is_none());

    let appended = branches(&session, "guest", &log)();
    let events = history(&appended);
    assert!(!events.is_empty());
    let through = events[events.len().min(32) - 1]["cursor"].as_str().unwrap();
    let expected_updates = trace(&["--after", after, "--through", through]);
    let mut headers = AUTH.to_vec();
    headers.push(("Last-Event-ID", &snapshot.id));
    let first = hub.events(&headers);
    let second = hub.events(&headers);
    let deadline = Instant::now() + Duration::from_secs(2) + WAIT;
    assert_eq!(hub.request("GET", "/api/events", &AUTH).status, 503);
    assert_eq!(hub.request("GET", "/api/session", &AUTH).status, 200);

    // Keep both clients connected without reading their event bodies. Two new
    // streams must fit at once after the documented two-second lifetime.
    let (mut resumed, other) = loop {
        assert!(Instant::now() < deadline, "stream capacity did not return");
        let start = Instant::now();
        let pair = hub
            .try_events(&headers)
            .and_then(|a| hub.try_events(&headers).map(|b| (a, b)));
        match pair {
            // A retry that waits through one replacement's entire life
            // could reuse the same slot twice and miss a leaked permit.
            Ok(streams) if start.elapsed() < Duration::from_secs(2) => break streams,
            Ok(_) | Err(503) => thread::sleep(Duration::from_millis(100)),
            Err(status) => panic!("unexpected event stream status: {status}"),
        }
    };
    assert_eq!(hub.request("GET", "/api/events", &AUTH).status, 503);
    let updates = resumed.next().unwrap();
    assert_eq!(updates.event, "updates");
    assert_event_id(&updates.id);
    assert_ne!(updates.id, snapshot.id);
    assert_eq!(updates.data, expected_updates.trim());
    drop((first, second, resumed, other));
    hub.stop();
}

// Start each branch from the same answer, advancing the session
// revision. Keep the original receipt log available to the caller.
fn branches<'a>(
    session: &'a Recording,
    mode: &'a str,
    log: &[Value],
) -> impl FnMut() -> Vec<Value> + use<'a> {
    let parent = log.iter().find(|e| e["kind"] == "answer").unwrap()["cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut revision = log.last().unwrap()["revision"].to_string();
    move || {
        let child = run_scripted(
            &session.dir.path().join("repo"),
            "../state",
            mode,
            &[
                "session",
                "branch",
                &session.id,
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
    }
}

#[test]
fn event_stream_follows_a_live_append_without_exposing_private_data() {
    let session = Recording::new("direct");
    let root = session.dir.path();
    let id = session.id.as_str();
    let flags = ["--state-dir", "state", "--json"];
    let log = rows(&run(root, &[&["session", "show", id][..], &flags].concat()));
    let original = history(&log);
    let answer = original.iter().find(|e| e["kind"] == "answer").unwrap()["payload"]["text"]
        .as_str()
        .unwrap();
    let mut after = original.last().unwrap()["cursor"].as_str().unwrap();
    let trace = |range: &[&str]| {
        run(
            root,
            &[&["session", "trace", id][..], &flags, range].concat(),
        )
    };
    let expected = trace(&[]);
    let hub = Hub::start(&session, None);
    let mut stream = hub.events(&AUTH);
    let snapshot = stream.next().unwrap();
    assert_eq!(snapshot.event, "snapshot");
    assert_event_id(&snapshot.id);
    assert_eq!(snapshot.data, expected.trim());

    let started = Instant::now();
    let appended = branches(&session, "direct", &log)();
    let events = history(&appended);
    assert!(!events.is_empty());
    let mut count = 0;
    let mut seen = vec![snapshot.id];
    while let Some(event) = stream.next() {
        assert_eq!(event.event, "updates");
        assert_event_id(&event.id);
        assert!(!seen.contains(&event.id));
        seen.push(event.id);
        let actual: Value = serde_json::from_str(&event.data).unwrap();
        let n = actual["events"].as_array().unwrap().len();
        assert!((1..=32).contains(&n));
        count += n;
        let through = events[count - 1]["cursor"].as_str().unwrap();
        // A later append can change the through_head flag.
        let expected: Value =
            serde_json::from_str(&trace(&["--after", after, "--through", through])).unwrap();
        assert_eq!(actual["events"], expected["events"]);
        assert_eq!(actual["blake3"], expected["blake3"]);
        after = through;
    }
    assert!(started.elapsed() < WAIT);
    assert_eq!(count, events.len());
    let wire = std::str::from_utf8(&stream.wire).unwrap();
    for private in [
        id,
        QUESTION,
        answer,
        MARKER.trim(),
        "src/main.rs",
        "tests/cli.rs",
    ] {
        assert!(!wire.contains(private));
    }
    for event in original.iter().chain(&events) {
        assert!(!wire.contains(event["cursor"].as_str().unwrap()));
    }
    hub.stop();
    unchanged(&root.join("repo"));
}

#[test]
fn event_stream_resumes_a_guest_session_in_bounded_replayable_batches() {
    let session = Recording::new("guest");
    let root = session.dir.path();
    let id = session.id.as_str();
    let flags = ["--state-dir", "state", "--json"];
    let log = rows(&run(root, &[&["session", "show", id][..], &flags].concat()));
    let after = history(&log).last().unwrap()["cursor"].as_str().unwrap();
    let trace = |range: &[&str]| {
        run(
            root,
            &[&["session", "trace", id][..], &flags, range].concat(),
        )
    };
    let hub = Hub::start(&session, None);
    let mut start = hub.events(&AUTH);
    let snapshot = start.next().unwrap();
    assert_eq!(snapshot.data, trace(&[]).trim());
    let mut append = branches(&session, "guest", &log);
    let mut later = append();
    later.extend(append());
    let events = history(&later);
    assert!((33..=64).contains(&events.len()));
    let split = events[31]["cursor"].as_str().unwrap();

    let headers = |key| {
        let mut h = AUTH.to_vec();
        h.push(("Last-Event-ID", key));
        h
    };
    // Discard unapplied updates and reconnect from the saved snapshot.
    while start.next().is_some() {}
    let mut resumed = hub.events(&headers(&snapshot.id));
    let first = resumed.next().unwrap();
    let second = resumed.next().unwrap();
    assert_eq!(first.event, "updates");
    assert_eq!(second.event, "updates");
    assert_event_id(&first.id);
    assert_event_id(&second.id);
    assert_ne!(first.id, snapshot.id);
    assert_ne!(first.id, second.id);
    assert_eq!(
        first.data,
        trace(&["--after", after, "--through", split]).trim()
    );
    assert_eq!(second.data, trace(&["--after", split]).trim());
    let mut retry = hub.events(&headers(&snapshot.id));
    assert_eq!(retry.next().unwrap(), first);
    assert_eq!(retry.next().unwrap(), second);
    assert!(resumed.next().is_none());
    let mut continuation = hub.events(&headers(&first.id));
    assert_eq!(continuation.next().unwrap(), second);
    for event in events {
        assert!(
            !std::str::from_utf8(&resumed.wire)
                .unwrap()
                .contains(event["cursor"].as_str().unwrap())
        );
    }
    drop((retry, continuation));
    hub.stop();
    let restarted = Hub::start(&session, None);
    assert_eq!(
        restarted
            .request("GET", "/api/events", &headers(&second.id))
            .status,
        410
    );
    restarted.stop();
    unchanged(&root.join("repo"));
}

#[test]
fn hub_walks_pinned_history_while_the_cli_appends() {
    for mode in ["direct", "guest"] {
        let session = Recording::new(mode);
        let root = session.dir.path();
        let id = session.id.as_str();
        let flags = ["--state-dir", "state", "--json"];
        let mut log = rows(&run(root, &[&["session", "show", id][..], &flags].concat()));
        let mut append = branches(&session, mode, &log);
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
