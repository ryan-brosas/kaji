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

fn read_only_method<'a>(
    schema: &'a Value,
    name: &str,
    inputs: &[(&str, &str)],
) -> Result<&'a Value, String> {
    let methods = schema["methods"].as_array().ok_or("missing methods")?;
    let method = methods
        .iter()
        .find(|method| method["name"] == name)
        .ok_or_else(|| format!("missing {name}"))?;
    let params = method["params"]
        .as_array()
        .ok_or_else(|| format!("missing {name} params"))?;
    for &(field, expected_type) in inputs {
        let param = params
            .iter()
            .find(|param| param["name"] == field)
            .ok_or_else(|| format!("missing {name}.{field}"))?;
        let ty = &param["schema"]["type"];
        if ty != expected_type
            && !ty
                .as_array()
                .is_some_and(|types| types.iter().any(|ty| ty == expected_type))
        {
            return Err(format!("wrong type for {name}.{field}"));
        }
    }
    for param in params {
        if param["required"] == true && !inputs.iter().any(|(field, _)| param["name"] == *field) {
            return Err(format!(
                "unexpected requirement on {name}: {}",
                param["name"]
            ));
        }
    }
    referenced_schema(schema, &method["result"]["schema"], name)
}

fn referenced_schema<'a>(
    schema: &'a Value,
    reference: &Value,
    name: &str,
) -> Result<&'a Value, String> {
    let pointer = reference["$ref"]
        .as_str()
        .and_then(|reference| reference.strip_prefix('#'))
        .ok_or_else(|| format!("missing local reference for {name}"))?;
    let target = schema
        .pointer(pointer)
        .ok_or_else(|| format!("unresolved reference for {name}"))?;
    if target["type"] != "object" {
        return Err(format!("wrong object type for {name}"));
    }
    Ok(target)
}

fn result_field<'a>(
    object: &'a Value,
    name: &str,
    field: &str,
    required: bool,
) -> Result<&'a Value, String> {
    let property = object["properties"]
        .get(field)
        .filter(|property| property.is_object())
        .ok_or_else(|| format!("missing {name}.{field}"))?;
    if required
        && !object["required"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|value| value == field))
    {
        return Err(format!("{name}.{field} is not required"));
    }
    Ok(property)
}

fn check_result_fields(
    object: &Value,
    name: &str,
    fields: &[(&str, &str, bool)],
) -> Result<(), String> {
    for &(field, expected_type, required) in fields {
        if result_field(object, name, field, required)?["type"] != expected_type {
            return Err(format!("wrong type for {name}.{field}"));
        }
    }
    Ok(())
}

fn check_read_only_schema(schema: &Value) -> Result<(), String> {
    if schema["info"]["version"] != "0.1.23" {
        return Err("expected Herdr Core 0.1.23".into());
    }
    let hello = read_only_method(
        schema,
        "hello",
        &[("generation", "integer"), ("framed", "boolean")],
    )?;
    let status = read_only_method(schema, "server.status", &[])?;
    let terminal = read_only_method(schema, "terminal.get", &[("terminal", "string")])?;
    let read = read_only_method(
        schema,
        "terminal.read",
        &[("terminal", "string"), ("lines", "integer")],
    )?;

    check_result_fields(
        hello,
        "hello",
        &[
            ("generation", "integer", true),
            ("version", "string", true),
            ("framed", "boolean", true),
            ("methods", "array", true),
        ],
    )?;
    if hello["properties"]["methods"]["items"]["type"] != "string" {
        return Err("wrong type for hello.methods items".into());
    }
    check_result_fields(status, "server.status", &[("version", "string", true)])?;
    for (name, result) in [("hello", hello), ("server.status", status)] {
        let core = result_field(result, name, "core", true)?;
        let core = referenced_schema(schema, core, &format!("{name}.core"))?;
        check_result_fields(core, "core", &[("id", "string", true)])?;
    }
    check_result_fields(
        terminal,
        "terminal.get",
        &[
            ("address", "string", true),
            ("created_ms", "integer", true),
            ("labels", "object", true),
            ("state", "string", true),
            ("keep", "boolean", false),
            ("rm", "boolean", false),
        ],
    )?;
    if terminal["properties"]["labels"]["additionalProperties"]["type"] != "string" {
        return Err("wrong type for terminal.get.labels values".into());
    }
    for (field, expected) in [("exit_code", "integer"), ("reason", "string")] {
        let ty = &result_field(terminal, "terminal.get", field, false)?["type"];
        if ty != expected && ty != &json!([expected, "null"]) && ty != &json!(["null", expected]) {
            return Err(format!("wrong type for terminal.get.{field}"));
        }
    }
    check_result_fields(
        read,
        "terminal.read",
        &[
            ("text", "string", true),
            ("complete", "boolean", true),
            ("how", "string", true),
        ],
    )?;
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
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some("--read-only") {
        let path = args.next().ok_or("usage: --read-only PATH")?;
        if args.next().is_some() {
            return Err("usage: --read-only PATH".into());
        }
        let schema: Value = serde_json::from_reader(std::fs::File::open(path)?)?;
        check_read_only_schema(&schema)?;
        println!(
            "OpenRPC read-only field check passed for {}",
            schema["info"]["version"]
        );
        return Ok(());
    }
    if let Some(path) = first {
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

    fn pilot_schema() -> Value {
        json!({
            "info": {"version": "0.1.23"},
            "methods": [
                {"name": "hello", "params": [
                    {"name": "generation", "schema": {"type": ["integer", "null"]}},
                    {"name": "framed", "schema": {"type": "boolean"}}
                ], "result": {"schema": {"$ref": "#/components/schemas/Hello"}}},
                {"name": "server.status", "params": [], "result": {"schema": {"$ref": "#/components/schemas/Status"}}},
                {"name": "terminal.get", "params": [
                    {"name": "terminal", "required": true, "schema": {"type": "string"}}
                ], "result": {"schema": {"$ref": "#/components/schemas/Terminal"}}},
                {"name": "terminal.read", "params": [
                    {"name": "terminal", "required": true, "schema": {"type": "string"}},
                    {"name": "lines", "schema": {"type": "integer"}}
                ], "result": {"schema": {"$ref": "#/components/schemas/Read"}}}
            ],
            "components": {"schemas": {
                "Hello": {"type": "object", "required": ["generation", "version", "core", "framed", "methods"], "properties": {
                    "generation": {"type": "integer"}, "version": {"type": "string"},
                    "core": {"$ref": "#/components/schemas/Core"}, "framed": {"type": "boolean"},
                    "methods": {"type": "array", "items": {"type": "string"}}
                }},
                "Status": {"type": "object", "required": ["version", "core"], "properties": {
                    "version": {"type": "string"}, "core": {"$ref": "#/components/schemas/Core"}
                }},
                "Core": {"type": "object", "required": ["id"], "properties": {"id": {"type": "string"}}},
                "Terminal": {"type": "object", "required": ["address", "created_ms", "labels", "state"], "properties": {
                    "address": {"type": "string"}, "created_ms": {"type": "integer"},
                    "labels": {"type": "object", "additionalProperties": {"type": "string"}},
                    "state": {"type": "string"}, "reason": {"type": ["string", "null"]}, "exit_code": {"type": ["integer", "null"]},
                    "keep": {"type": "boolean"}, "rm": {"type": "boolean"}
                }},
                "Read": {"type": "object", "required": ["text", "complete", "how"], "properties": {
                    "text": {"type": "string"}, "complete": {"type": "boolean"}, "how": {"type": "string"}
                }}
            }}
        })
    }

    #[test]
    fn read_only_schema_rejects_new_required_input() {
        let mut schema = pilot_schema();
        assert_eq!(check_read_only_schema(&schema), Ok(()));
        schema["methods"][1]["params"] = json!([{"name": "new_input", "required": true}]);
        assert_eq!(
            check_read_only_schema(&schema),
            Err("unexpected requirement on server.status: \"new_input\"".into())
        );
    }

    #[test]
    fn read_only_schema_rejects_wrong_result_shape() {
        let mut schema = pilot_schema();
        schema["components"]["schemas"]["Read"]["properties"]["text"]["type"] = json!("integer");
        assert_eq!(
            check_read_only_schema(&schema),
            Err("wrong type for terminal.read.text".into())
        );
    }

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
