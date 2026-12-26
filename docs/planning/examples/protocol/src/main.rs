//! Synthetic one-project control protocol. Authentication and durable storage omitted.
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

const LIMIT: usize = 4096;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    id: String,
    body: Body,
}
#[derive(Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Body {
    Hello {
        major: u16,
    },
    Steer {
        command: String,
        expected: usize,
        text: String,
    },
    Changes {
        after: usize,
    },
    Report {
        attempt: String,
        lease: u32,
        report: String,
    },
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Channel {
    Client,
    Worker,
}
#[derive(Default)]
struct Host {
    events: Vec<Value>,
    receipts: std::collections::HashMap<(Channel, String), (Body, usize)>,
    done: bool,
}
impl Host {
    fn handle(&mut self, ch: Channel, ready: &mut bool, b: Body) -> Result<Value, &'static str> {
        use Body::*;
        if let Hello { major } = b {
            if *ready {
                return Err("already_ready");
            }
            if major != 1 {
                return Err("incompatible");
            }
            *ready = true;
            return Ok(json!({"major":1,"max_bytes":LIMIT}));
        }
        if !*ready {
            return Err("hello_required");
        }
        let (key, kind) = match (ch, &b) {
            (Channel::Client, Changes { after }) => {
                if *after > self.events.len() {
                    return Err("reset_required");
                }
                let end = (*after + 8).min(self.events.len());
                return Ok(json!({"events":self.events[*after..end],"next":end}));
            }
            (Channel::Client, Steer { command, text, .. }) if !text.is_empty() => {
                (command, "steer_queued")
            }
            (Channel::Worker, Report { report, .. }) => (report, "attempt_finished"),
            _ => return Err("forbidden"),
        };
        if key.is_empty() {
            return Err("invalid");
        }
        let key = (ch, key.clone());
        if let Some((old, seq)) = self.receipts.get(&key) {
            if old != &b {
                return Err("id_conflict");
            }
            return Ok(json!({"accepted":seq}));
        }
        match &b {
            Steer { expected, .. } if *expected != self.events.len() => {
                return Err("stale_revision");
            }
            Report { attempt, lease, .. } => {
                if attempt != "A1" || *lease != 7 || self.done {
                    return Err("stale_lease");
                }
                self.done = true;
            }
            _ => {}
        }
        let seq = self.events.len() + 1;
        self.events.push(json!({"seq":seq,"kind":kind}));
        self.receipts.insert(key, (b, seq));
        Ok(json!({"accepted":seq}))
    }
}
fn serve(
    host: &mut Host,
    ch: Channel,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let mut ready = false;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = (&mut input)
            .take((LIMIT + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(());
        }
        if n > LIMIT || !line.ends_with(b"\n") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "oversize or incomplete record",
            ));
        }
        let reply = match serde_json::from_slice::<Frame>(&line) {
            Ok(Frame { id, body }) if !id.is_empty() && id.len() <= 64 => {
                match host.handle(ch, &mut ready, body) {
                    Ok(value) => json!({"id":id,"ok":value}),
                    Err(code) => json!({"id":id,"error":code}),
                }
            }
            _ => json!({"id":null,"error":"invalid_record"}),
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
}
fn main() -> io::Result<()> {
    serve(
        &mut Host::default(),
        match std::env::args().nth(1).as_deref() {
            None => Channel::Client,
            Some("--worker-fixture") => Channel::Worker,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected --worker-fixture",
                ));
            }
        },
        io::stdin().lock(),
        io::stdout().lock(),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    fn exchange(host: &mut Host, ch: Channel, ops: Vec<Value>) -> Vec<Value> {
        let mut bytes = vec![];
        for (id, body) in ops.into_iter().enumerate() {
            writeln!(bytes, "{}\r", json!({"id":id.to_string(),"body":body})).unwrap()
        }
        let mut out = vec![];
        serve(
            host,
            ch,
            io::BufReader::with_capacity(1, &bytes[..]),
            &mut out,
        )
        .unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }
    fn hello() -> Value {
        json!({"op":"hello","major":1})
    }
    fn steer(text: &str) -> Value {
        json!({"op":"steer","command":"C1","expected":0,"text":text})
    }
    #[test]
    fn reconnect_after_lost_reply() {
        let mut host = Host::default();
        exchange(&mut host, Channel::Client, vec![hello(), steer("猫\nline")]);
        let r = exchange(
            &mut host,
            Channel::Client,
            vec![
                hello(),
                steer("猫\nline"),
                steer("other"),
                json!({"op":"changes","after":0}),
            ],
        );
        assert_eq!(r[1]["ok"]["accepted"], 1);
        assert_eq!(r[2]["error"], "id_conflict");
        assert_eq!(r[3]["ok"]["next"], 1);
    }
    #[test]
    fn handshake_and_scope() {
        let mut host = Host::default();
        let r = exchange(
            &mut host,
            Channel::Worker,
            vec![
                json!({"op":"hello","major":2}),
                steer("x"),
                hello(),
                steer("x"),
            ],
        );
        assert_eq!(r[0]["error"], "incompatible");
        assert_eq!(r[1]["error"], "hello_required");
        assert_eq!(r[3]["error"], "forbidden");
        assert!(host.events.is_empty());
    }
    #[test]
    fn worker_receipts_and_client_catchup() {
        let mut host = Host::default();
        let report = |lease| json!({"op":"report","attempt":"A1","lease":lease,"report":"R1"});
        let r = exchange(
            &mut host,
            Channel::Worker,
            vec![hello(), report(6), report(7), report(7)],
        );
        assert_eq!(r[1]["error"], "stale_lease");
        assert_eq!(r[2]["ok"], r[3]["ok"]);
        let r = exchange(
            &mut host,
            Channel::Client,
            vec![
                hello(),
                report(7),
                steer("x"),
                json!({"op":"changes","after":0}),
                json!({"op":"changes","after":2}),
            ],
        );
        assert_eq!(r[1]["error"], "forbidden");
        assert_eq!(r[2]["error"], "stale_revision");
        assert_eq!(
            r[3]["ok"]["events"],
            json!([{"seq":1,"kind":"attempt_finished"}])
        );
        assert_eq!(r[4]["error"], "reset_required");
    }
    #[test]
    fn incomplete_and_oversize_are_fatal() {
        for data in [vec![b'x'; LIMIT + 1], b"{}".to_vec()] {
            let mut out = vec![];
            assert!(serve(&mut Host::default(), Channel::Client, &data[..], &mut out).is_err());
            assert!(out.is_empty());
        }
    }
}
