//! Offline subset of the worker-side Herdr adapter. No sockets or command execution.
#![forbid(unsafe_code)]
use serde_json::{Value, json};
use std::io::{self, Read};

fn check_schema(schema: &Value) -> Result<(), String> {
    let methods = schema["methods"].as_array().ok_or("missing methods")?;
    for (name, fields) in [
        ("hello", "generation framed features"),
        ("terminal.run", "argv cwd labels keep rm"),
        ("terminal.get", "terminal"),
        ("terminal.read", "terminal lines"),
        ("events.subscribe", "terminal"),
        (
            "terminal.attach",
            "terminal cols rows observe history resize_notifications size_control",
        ),
        ("terminal.send", "terminal text"),
        ("terminal.wait", "terminal"),
    ] {
        let method = methods
            .iter()
            .find(|v| v["name"] == name)
            .ok_or_else(|| format!("missing {name}"))?;
        let params = method["params"].as_array().ok_or("missing params")?;
        for field in fields.split_whitespace() {
            if !params.iter().any(|p| p["name"] == field) {
                return Err(format!("missing {name}.{field}"));
            }
        }
        for p in params {
            if p["required"] == true && !fields.split_whitespace().any(|f| p["name"] == f) {
                return Err(format!("unexpected requirement on {name}"));
            }
        }
    }
    for field in [
        "channel",
        "terminal",
        "automatic_input",
        "resize_notifications",
        "size_control",
    ] {
        if schema["components"]["schemas"]["AttachResult"]["properties"][field].is_null() {
            return Err(format!("missing attach reply field {field}"));
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
struct Frame {
    channel: u32,
    kind: u8,
    payload: Vec<u8>,
}
impl Frame {
    fn read(reader: &mut impl Read) -> io::Result<Self> {
        let mut header = [0; 9];
        reader.read_exact(&mut header)?;
        let channel = u32::from_le_bytes(header[..4].try_into().unwrap());
        let kind = header[4];
        let len = u32::from_le_bytes(header[5..].try_into().unwrap()) as usize;
        if len > 16 * 1024 * 1024 || kind > 7 || (channel == 0 && kind != 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported frame",
            ));
        }
        let mut payload = vec![0; len];
        reader.read_exact(&mut payload)?;
        Ok(Self {
            channel,
            kind,
            payload,
        })
    }
}
#[derive(PartialEq, Debug, Clone, Copy)]
enum Device {
    Tui,
    Phone,
}
#[derive(PartialEq, Debug, Clone, Copy)]
struct Grant {
    device: Device,
    epoch: u64,
    expires: u64,
}
#[derive(Default)]
struct Broker {
    epoch: u64,
    writer: Option<Grant>,
    last: u64,
    live: bool,
}
impl Broker {
    fn fence(&mut self) {
        self.epoch += 1;
        self.writer = None;
        self.live = false;
        self.last = 0;
    }
    // Called only after a trusted fresh snapshot and worker identity check.
    fn reconcile(&mut self, same_program: bool) {
        self.fence();
        self.live = same_program;
    }
    fn claim(&mut self, device: Device, expected: u64, now: u64) -> Option<Grant> {
        if !self.live || expected != self.epoch || self.writer.is_some() {
            return None;
        }
        self.epoch += 1;
        let grant = Grant {
            device,
            epoch: self.epoch,
            expires: now + 30,
        };
        self.writer = Some(grant);
        Some(grant)
    }
    fn input(&mut self, g: Grant, seq: u64, now: u64) -> bool {
        if self.writer != Some(g) || now >= g.expires || self.last.checked_add(1) != Some(seq) {
            return false;
        }
        self.last = seq;
        true
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Some(path) = std::env::args().nth(1) {
        let schema: Value = serde_json::from_reader(std::fs::File::open(path)?)?;
        check_schema(&schema)?;
        println!(
            "OpenRPC field check passed for {}",
            schema["info"]["version"]
        );
    }
    let request = json!({"jsonrpc":"2.0","id":2,"method":"terminal.attach","params":{
 "terminal":"t7","cols":100,"rows":32,"observe":true,"history":0,"resize_notifications":true}});
    let body = request.to_string().into_bytes();
    let mut encoded = vec![0; 5];
    encoded.extend((body.len() as u32).to_le_bytes());
    encoded.extend(body);
    let frame = Frame::read(&mut encoded.as_slice())?;
    println!(
        "Simulated observer request: {}",
        String::from_utf8(frame.payload)?
    );
    let mut broker = Broker::default();
    broker.reconcile(true);
    let tui = broker.claim(Device::Tui, broker.epoch, 0).unwrap();
    assert!(broker.input(tui, 1, 1));
    broker.reconcile(true);
    let phone = broker.claim(Device::Phone, broker.epoch, 2).unwrap();
    assert!(!broker.input(tui, 2, 3));
    assert!(broker.input(phone, 1, 3));
    broker.fence();
    assert!(!broker.input(phone, 2, 4));
    println!("TUI → phone → disconnected. Stale input rejected.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_stream() {
        let bytes = [
            7, 0, 0, 0, 3, 4, 0, 0, 0, 80, 0, 24, 0, 7, 0, 0, 0, 0, 2, 0, 0, 0, 65, 66,
        ];
        let mut r = io::BufReader::with_capacity(1, &bytes[..]);
        assert_eq!(
            Frame::read(&mut r).unwrap(),
            Frame {
                channel: 7,
                kind: 3,
                payload: vec![80, 0, 24, 0]
            }
        );
        assert_eq!(Frame::read(&mut r).unwrap().payload, b"AB");
    }
    #[test]
    fn reject_truncation_and_oversize() {
        for b in [[1, 0, 0, 0, 0, 1, 0, 0, 0], [1, 0, 0, 0, 0, 1, 0, 0, 1]] {
            assert!(Frame::read(&mut b.as_slice()).is_err());
        }
    }
    #[test]
    fn no_implicit_takeover() {
        let mut b = Broker::default();
        b.reconcile(true);
        let version = b.epoch;
        let t = b.claim(Device::Tui, version, 0).unwrap();
        assert!(b.claim(Device::Phone, version, 1).is_none());
        assert!(b.claim(Device::Phone, b.epoch, 1).is_none());
        assert!(!b.input(t, 1, 30));
        b.reconcile(true);
        assert!(!b.input(t, 1, 31));
    }
    #[test]
    fn gap_and_duplicate() {
        let mut b = Broker::default();
        b.reconcile(true);
        let g = b.claim(Device::Phone, b.epoch, 0).unwrap();
        assert!(!b.input(g, 2, 1));
        assert!(b.input(g, 1, 2));
        assert!(!b.input(g, 1, 3));
    }
    #[test]
    fn replacement_shell_cannot_inherit_input() {
        let mut b = Broker::default();
        b.reconcile(true);
        let old = b.claim(Device::Tui, b.epoch, 0).unwrap();
        b.reconcile(false);
        assert!(!b.input(old, 1, 1));
        assert!(b.claim(Device::Phone, b.epoch, 2).is_none());
    }
}
