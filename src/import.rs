//! An explicit, one-use stdio client for a trusted operator's read-only list.
//! No imported tool joins a model catalog or the outward-facing MCP server.
mod stdio;

use kaji_runtime::program::{
    decode_object,
    import::{descriptor, snapshot},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use stdio::Peer;

type Result<T> = std::result::Result<T, &'static str>;
const VERSION: &str = "2025-11-25";
const HELP: &str = "Usage: kaji import register /trusted/PROFILE.json
       kaji import list /trusted/PROFILE.json REGISTRATION
       kaji import call /trusted/PROFILE.json REGISTRATION SERVER.TOOL DIGEST [TEXT]

Registration fingerprints a private profile and its sibling server without
launching it. Review both before listing and approve the listed tool digest
before calling. Results are untrusted text.";

pub fn run(args: &[OsString]) -> ExitCode {
    if matches!(args,[arg] if arg=="-h" || arg=="--help") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let Some(args) = args.iter().map(|s| s.to_str()).collect::<Option<Vec<_>>>() else {
        return 2.into();
    };
    match command(&args) {
        Ok(value) => {
            let mut out = io::stdout().lock();
            if writeln!(out, "{value}").and_then(|_| out.flush()).is_err()
                || value["isError"] == true
            {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err("usage") => {
            eprintln!("{HELP}");
            2.into()
        }
        Err(code) => {
            eprintln!("Import failed ({code}). Check the server and approvals before retrying.");
            ExitCode::FAILURE
        }
    }
}

fn label(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn only(value: &Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.keys().all(|k| fields.contains(&k.as_str())))
}

// Advertisements are pinned, never enabled. Only a static tool list can
// supply a descriptor. Reverse requests and list change notifications fail.
fn capabilities(value: &Value) -> bool {
    value.get("tools").is_some()
        && value.as_object().is_some_and(|caps| {
            caps.iter().all(|(name, v)| match name.as_str() {
                "tools" => v == &json!({}) || v == &json!({"listChanged":false}),
                "prompts" => {
                    only(v, &["listChanged"]) && v.get("listChanged").is_none_or(Value::is_boolean)
                }
                "resources" => {
                    only(v, &["subscribe", "listChanged"])
                        && ["subscribe", "listChanged"]
                            .iter()
                            .all(|k| v.get(k).is_none_or(Value::is_boolean))
                }
                "logging" | "completions" => only(v, &[]),
                _ => false,
            })
        })
}

struct Profile {
    path: PathBuf,
    registration: String,
    id: String,
    allowed: HashSet<String>,
}

struct Call {
    alias: String,
    digest: String,
    text: Option<String>,
}

fn command(args: &[&str]) -> Result<Value> {
    let (path, pin, call) = match args {
        ["register", path] => (*path, None, None),
        ["list", path, pin] => (*path, Some(*pin), None),
        ["call", path, pin, alias, digest, tail @ ..]
            if tail.len() <= 1 && tail.first().is_none_or(|s| s.len() <= 1024) =>
        {
            (
                *path,
                Some(*pin),
                Some(Call {
                    alias: alias.to_string(),
                    digest: digest.to_string(),
                    text: tail.first().map(|s| s.to_string()),
                }),
            )
        }
        _ => return Err("usage"),
    };
    let (profile, image, registration) = snapshot(Path::new(path)).ok_or("invalid_registration")?;
    let id = profile["id"]
        .as_str()
        .filter(|s| label(s))
        .ok_or("invalid_profile")?;
    let names = profile["read_only"].as_array().ok_or("invalid_profile")?;
    let mut allowed = HashSet::new();
    if !only(&profile, &["id", "read_only"])
        || !(1..=16).contains(&names.len())
        || !names.iter().all(|v| {
            v.as_str()
                .is_some_and(|name| label(name) && allowed.insert(name.to_owned()))
        })
    {
        return Err("invalid_profile");
    }
    let Some(pin) = pin else {
        return Ok(json!({"id":id,"read_only":names,"registration":registration}));
    };
    if pin != registration {
        return Err("registration_changed");
    }
    let profile = Profile {
        path: path.into(),
        registration,
        id: id.into(),
        allowed,
    };
    let parent = Path::new(path).parent().ok_or("invalid_registration")?;
    let output = stdio::session(parent, image, move |peer| profile.dispatch(peer, call))?;
    // A server may take time to close after sending its final frame.
    current(Path::new(path), pin)?;
    Ok(output)
}

fn current(path: &Path, registration: &str) -> Result<()> {
    if snapshot(path).is_some_and(|(_, _, rev)| rev == registration) {
        Ok(())
    } else {
        Err("registration_changed")
    }
}

impl Profile {
    fn dispatch(&self, peer: &mut Peer, call: Option<Call>) -> Result<Value> {
        let hello = peer.request(
            "initialize",
            json!({"protocolVersion":VERSION,
            "clientInfo":{"name":"kaji","version":kaji_runtime::VERSION},"capabilities":{}}),
        )?;
        let info = &hello["serverInfo"];
        let caps = &hello["capabilities"];
        if hello["protocolVersion"] != VERSION
            || !only(&hello, &["protocolVersion", "serverInfo", "capabilities"])
            || !capabilities(caps)
            || !only(info, &["name", "version"])
            || !["name", "version"].iter().all(|k| {
                info[k].as_str().is_some_and(|v| {
                    (1..=128).contains(&v.len()) && !v.chars().any(char::is_control)
                })
            })
        {
            return Err("unsupported_handshake");
        }
        peer.initialized()?;
        let tools = self.discover(peer, &hello)?;
        let Some(call) = call else {
            return Ok(
                json!({"server":self.id,"registration":self.registration,"handshake":hello,"tools":tools}),
            );
        };
        let tool = tools
            .iter()
            .find(|tool| tool["alias"] == call.alias && tool["digest"] == call.digest)
            .ok_or("stale_descriptor")?;
        let arguments = match (field(&tool["inputSchema"])?, call.text) {
            (None, None) => json!({}),
            (Some(key), Some(text)) => json!({(key):text}),
            _ => return Err("invalid_arguments"),
        };
        current(&self.path, &self.registration)?;
        let result = peer.request(
            "tools/call",
            json!({"name":tool["name"],"arguments":arguments}),
        )?;
        let (failed, text) = content(&result)?;
        Ok(json!({"alias":call.alias,"digest":call.digest,"isError":failed,"untrusted_text":text}))
    }

    fn discover(&self, peer: &mut Peer, hello: &Value) -> Result<Vec<Value>> {
        let mut params = json!({});
        let mut tools = Vec::new();
        let mut seen = HashSet::new();
        let mut cursors = HashSet::new();
        for _ in 0..4 {
            let page = peer.request("tools/list", params)?;
            if !only(&page, &["tools", "nextCursor"]) {
                return Err("invalid_catalog");
            }
            for tool in page["tools"].as_array().ok_or("invalid_catalog")? {
                let name = tool["name"]
                    .as_str()
                    .filter(|s| label(s))
                    .ok_or("invalid_tool")?;
                if !seen.insert(name.to_owned()) || seen.len() > 32 {
                    return Err("invalid_catalog");
                }
                if !self.allowed.contains(name) {
                    continue;
                }
                if !only(tool, &["name", "description", "inputSchema", "annotations"])
                    || tool
                        .get("description")
                        .is_some_and(|v| v.as_str().is_none_or(|s| s.len() > 1024))
                    || tool.get("annotations").is_some_and(|v| {
                        !v.is_object()
                            || v.get("readOnlyHint").is_some_and(|h| h != true)
                            || ["destructiveHint", "openWorldHint"]
                                .iter()
                                .any(|k| v.get(k).is_some_and(|h| h != false))
                    })
                {
                    return Err("unsupported_tool");
                }
                field(&tool["inputSchema"])?;
                let digest = descriptor(&self.registration, hello, tool).ok_or("invalid_tool")?;
                tools.push(
                    json!({"name":name,"alias":format!("{}.{name}",self.id),"digest":digest,
                    "inputSchema":tool["inputSchema"],"untrusted_description":tool["description"]}),
                );
            }
            let Some(cursor) = page.get("nextCursor") else {
                return Ok(tools);
            };
            let cursor = cursor
                .as_str()
                .filter(|s| (1..=256).contains(&s.len()))
                .ok_or("invalid_cursor")?;
            if !cursors.insert(cursor.to_owned()) {
                return Err("repeated_cursor");
            }
            params = json!({"cursor":cursor});
        }
        Err("page_limit")
    }
}

// Exact equality rejects unknown constraints, including references. Only a
// closed empty object or a single required plain string is supported.
fn field(schema: &Value) -> Result<Option<&str>> {
    let bad = "unsupported_schema";
    if schema["type"] != "object"
        || schema["additionalProperties"] != false
        || !only(
            schema,
            &["type", "properties", "required", "additionalProperties"],
        )
    {
        return Err(bad);
    }
    let props = schema["properties"].as_object().ok_or(bad)?;
    if props.is_empty() && schema.get("required").is_none_or(|v| *v == json!([])) {
        return Ok(None);
    }
    let (key, spec) = props.iter().next().ok_or(bad)?;
    if props.len() != 1
        || !label(key)
        || schema["required"] != json!([key])
        || *spec != json!({"type":"string"})
    {
        return Err(bad);
    }
    Ok(Some(key))
}

fn content(result: &Value) -> Result<(bool, Vec<&str>)> {
    if !only(
        result,
        &["isError", "content", "structuredContent", "_meta"],
    ) {
        return Err("unsupported_content");
    }
    let failed = match result.get("isError") {
        None => false,
        Some(v) => v.as_bool().ok_or("invalid_result")?,
    };
    let blocks = result["content"].as_array().ok_or("invalid_result")?;
    let mut text = Vec::new();
    let mut bytes = 0;
    for block in blocks {
        if !only(block, &["type", "text", "_meta"]) || block["type"] != "text" {
            return Err("unsupported_content");
        }
        let value = block["text"].as_str().ok_or("invalid_result")?;
        bytes += value.len();
        if text.len() >= 8 || bytes > 8192 {
            return Err("result_limit");
        }
        text.push(value);
    }
    // A redundant JSON fallback can be verified without granting a second
    // output channel. Never surface structured data absent from the text.
    if let Some(mirror) = result.get("structuredContent")
        && (text.len() != 1 || decode_object(text[0].as_bytes()).as_ref() != Some(mirror))
    {
        return Err("unsupported_content");
    }
    Ok((failed, text))
}
