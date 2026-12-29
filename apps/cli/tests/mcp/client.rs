use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdout, Command, Stdio},
};

pub(super) struct Client {
    pub(super) child: Child,
    pub(super) output: BufReader<ChildStdout>,
    pub(super) id: usize,
}

impl Client {
    pub(super) fn start(cmd: &mut Command) -> Self {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            output,
            id: 0,
        }
    }

    pub(super) fn send(&mut self, frame: &str) {
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(frame.as_bytes())
            .unwrap();
    }

    pub(super) fn read(&mut self) -> Value {
        let mut line = String::new();
        let len = self.output.read_line(&mut line).unwrap();
        assert!((1..=65536).contains(&len) && line.ends_with('\n'));
        assert!(!line.contains("UNGRANTED"));
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["jsonrpc"], "2.0");
        reply
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let request = json!({"jsonrpc":"2.0", "id":self.id, "method":method, "params":params});
        self.send(&format!("{request}\n"));
        let reply = self.read();
        assert_eq!(reply["id"], self.id);
        reply
    }

    pub(super) fn initialize(&mut self, version: &str) -> Value {
        self.request("initialize", json!({
            "protocolVersion":version, "clientInfo":{"name":"test","version":"1"}, "capabilities":{}
        }))
    }

    pub(super) fn ready(&mut self) {
        let hello = self.initialize("2025-06-18");
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        self.send("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
    }

    pub(super) fn close(mut self) {
        drop(self.child.stdin.take());
        assert!(self.output.fill_buf().unwrap().is_empty());
        let output = self.child.wait_with_output().unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
    }
}

pub(super) fn call(c: &mut Client, tool: &str, args: Value) -> Value {
    let reply = c.request("tools/call", json!({"name":tool,"arguments":args}));
    let result = &reply["result"];
    let data: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["structuredContent"], data);
    assert_eq!(result["isError"], data.get("error").is_some());
    data
}

pub(super) fn deadline() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 300
}
