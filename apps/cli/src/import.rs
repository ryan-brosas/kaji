//! An explicit, one-use stdio client for a trusted operator's read-only list.
//! No imported tool joins a model catalog or the outward-facing MCP server.
mod stdio;

use kaji_runtime::program::{
    self, decode_object,
    import::{
        Catalog, IMPORT_LIST_LIMIT, Projection, QueryProgram, RunFile, ToolSummary,
        binding_receipt, descriptor, query_receipt, snapshot, valid_label as label,
    },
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
       kaji import explore /trusted/PROFILE.json REGISTRATION CATALOG --guest PROGRAM --file RELATIVE [--file RELATIVE ...]
       kaji import call /trusted/PROFILE.json REGISTRATION SERVER.TOOL DIGEST [TEXT]
       kaji import run /trusted/PROFILE.json REGISTRATION SERVER.TOOL DIGEST [--text TEXT]
                       (--bind KEY PROGRAM | --guest PROGRAM [--record RUN | --record-report RUN | --resume RUN])
                       --file RELATIVE [--file RELATIVE ...]

Registration fingerprints a private profile and its sibling server without
launching it. Review both before listing and approve the listed tool digest
before calling. Results are untrusted text. Use a new absolute RUN path
in a private directory outside the repo. --record saves the lookup decision.
--record-report also saves local file excerpts. Resume never contacts the server.";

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
        Err("import_uncertain") => {
            eprintln!(
                "Import failed (import_uncertain). Check the original request before any new call."
            );
            ExitCode::FAILURE
        }
        Err(code) => {
            eprintln!("Import failed ({code}). Check the server and approvals before retrying.");
            ExitCode::FAILURE
        }
    }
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
    allowed: Vec<String>,
}

#[derive(Clone)]
struct Call {
    alias: String,
    digest: String,
    text: Option<String>,
    projection: Projection,
}

fn command(args: &[&str]) -> Result<Value> {
    let (path, pin, call) = match args {
        ["register", path] => (*path, None, None),
        ["list", path, pin] => {
            let mut listing = exchange(path, Some(pin), None)?;
            listing["catalog"] = json!(catalog(&listing)?.digest());
            return Ok(listing);
        }
        ["explore", path, pin, digest, "--guest", file, rest @ ..] => {
            return explore(path, pin, digest, file, rest);
        }
        ["call", path, pin, alias, digest, tail @ ..] if tail.len() <= 1 => (
            *path,
            Some(*pin),
            Some(Call::new(alias, digest, tail.first().copied())?),
        ),
        ["run", path, pin, alias, digest, rest @ ..] => {
            let (text, rest) = match rest {
                ["--text", text, rest @ ..] => (Some(*text), rest),
                _ => (None, rest),
            };
            return run_program(path, pin, Call::new(alias, digest, text)?, rest);
        }
        _ => return Err("usage"),
    };
    exchange(path, pin, call)
}

impl Call {
    fn new(alias: &str, digest: &str, text: Option<&str>) -> Result<Self> {
        if text.is_some_and(|s| s.len() > 1024) {
            return Err("usage");
        }
        Ok(Self {
            alias: alias.into(),
            digest: digest.into(),
            text: text.map(str::to_owned),
            projection: Projection::Text,
        })
    }
}

fn lookup(path: &str, pin: &str, call: Call) -> Result<String> {
    let response = exchange(path, Some(pin), Some(call))?;
    if response["isError"] != false {
        return Err("tool_error");
    }
    let Some([Value::String(text)]) = response["untrusted_text"].as_array().map(Vec::as_slice)
    else {
        return Err("expected_one_text");
    };
    if text.trim().is_empty() {
        return Err("expected_one_text");
    }
    Ok(text.clone())
}

fn grants(args: &[&str]) -> Result<Vec<String>> {
    if args.len() > 64 {
        return Err("usage");
    }
    super::program::files(&args.iter().map(OsString::from).collect::<Vec<_>>()).ok_or("usage")
}

fn current_program(path: &Path, fingerprint: &str) -> Result<()> {
    if program::source(path).is_ok_and(|(_, id)| id == fingerprint) {
        Ok(())
    } else {
        Err("program_changed")
    }
}

pub(crate) fn saved_catalog(path: &Path, expected: &str) -> Option<Catalog> {
    let listing = program::import::read_listing(path)?;
    if listing["catalog"] != expected {
        return None;
    }
    catalog(&listing).ok()
}

// Only the approved aliases and schema field names cross into the checker.
fn catalog(listing: &Value) -> Result<Catalog> {
    let invalid = "invalid_catalog";
    let mut tools = Vec::new();
    for tool in listing["tools"].as_array().ok_or(invalid)? {
        tools.push(ToolSummary {
            alias: tool["alias"].as_str().ok_or(invalid)?.into(),
            digest: tool["digest"].as_str().ok_or(invalid)?.into(),
            input: field(&tool["inputSchema"])?.map(str::to_owned),
            output: tool
                .get("outputSchema")
                .map(output)
                .transpose()?
                .flatten()
                .map(|(key, _)| key.to_owned()),
        });
    }
    Catalog::new(
        listing["registration"].as_str().ok_or(invalid)?,
        listing["server"].as_str().ok_or(invalid)?,
        &listing["handshake"],
        tools,
    )
    .ok_or(invalid)
}

fn explore(path: &str, pin: &str, digest: &str, file: &str, args: &[&str]) -> Result<Value> {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("usage");
    }
    let files = grants(args)?;
    let file = Path::new(file);
    let (source, fingerprint) = program::source(file).map_err(|_| "invalid_program")?;
    let root = Path::new(".");
    let revisions = program::revisions(root, files).map_err(|_| "invalid_grants")?;
    // This is a fresh list operation. Close the channel before compiling
    // the program, and never give it an import callback.
    let listing = exchange(path, Some(pin), None)?;
    let invocation = catalog(&listing)?
        .compile(&source, digest)
        .map_err(|e| match e {
            program::Error::Runtime(code) => code,
            _ => "invalid_program",
        })?;
    current_program(file, &fingerprint)?;
    let report = invocation
        .run_pinned(root, &revisions)
        .map_err(|_| "program_failed")?;
    current_program(file, &fingerprint)?;
    current(Path::new(path), pin)?;
    Ok(program_report(
        json!({"registration":pin,"catalog":digest,"calls":0}),
        invocation.requirements().image,
        report,
    ))
}

fn run_program(path: &str, pin: &str, call: Call, args: &[&str]) -> Result<Value> {
    let (key, file, options) = match args {
        ["--bind", key, file, rest @ ..] if program::valid_payload_key(key) => {
            (Some(*key), file, rest)
        }
        ["--guest", file, rest @ ..] => (None, file, rest),
        _ => return Err("usage"),
    };
    let (run, rest) = match options {
        [
            flag @ ("--record" | "--record-report" | "--resume"),
            path,
            rest @ ..,
        ] if key.is_none() => (Some((*flag, Path::new(path))), rest),
        _ => (None, options),
    };
    let files = grants(rest)?;
    let source_path = Path::new(file);
    let (source, fingerprint) = program::source(source_path).map_err(|_| "invalid_program")?;
    let check_source = || current_program(source_path, &fingerprint);
    let root = Path::new(".");
    let binding = |image: &str, revisions: &[(String, String)]| {
        binding_receipt(
            pin,
            &call.alias,
            &call.digest,
            call.text.as_deref(),
            &fingerprint,
            image,
            revisions,
        )
        .ok_or("invalid_result")
    };
    let (image, receipt, report) = if let Some(key) = key {
        program::check_import(&source, key).map_err(|_| "invalid_program")?;
        let text = lookup(path, pin, call.clone())?;
        let invocation = program::Invocation::bind(&source, [(key.into(), text)].into())
            .map_err(|_| "invalid_program")?;
        check_source()?;
        let revisions = program::revisions(root, files).map_err(|_| "invalid_grants")?;
        let report = invocation
            .run_pinned(root, &revisions)
            .map_err(|_| "program_failed")?;
        let image = invocation.requirements().image;
        let receipt = binding(&image, &revisions)?;
        (image, Some(receipt), report)
    } else {
        let (program, projection) = QueryProgram::compile_projection(&source, &call.alias)
            .map_err(|_| "invalid_program")?;
        // Reject an unapproved alias even when the guest skips the lookup.
        let (profile, _) = registered(path)?;
        if profile.registration != pin {
            return Err("registration_changed");
        }
        if !profile
            .allowed
            .iter()
            .any(|name| format!("{}.{name}", profile.id) == call.alias)
            || call.digest.len() != 64
            || !call.digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("stale_descriptor");
        }
        let image = program.requirements().image;
        let revisions = program::revisions(root, files).map_err(|_| "invalid_grants")?;
        let binding = binding(&image, &revisions)?;
        let invoke = || {
            check_source()?;
            lookup(
                path,
                pin,
                Call {
                    projection,
                    ..call.clone()
                },
            )
        };
        let (report, receipt) = match run {
            Some(("--record-report", path)) => {
                program.record_report(root, &revisions, &binding, path, invoke)
            }
            Some((flag, path)) => {
                let file = if flag == "--record" {
                    RunFile::Record(path)
                } else {
                    RunFile::Resume(path)
                };
                program.run_saved(root, &revisions, &binding, file, invoke)
            }
            None => {
                let mut receipt = None;
                program
                    .run_pinned(root, &revisions, || {
                        let text = invoke()?;
                        receipt = Some(query_receipt(&binding, &text));
                        Ok(text)
                    })
                    .map(|report| (report, receipt))
            }
        }
        .map_err(|err| match err {
            program::Error::Runtime(code) => code,
            _ => "program_failed",
        })?;
        (image, receipt, report)
    };
    check_source()?;
    current(Path::new(path), pin)?;
    let replayed = matches!(run, Some(("--resume", _)));
    let called = receipt.is_some() && !replayed;
    let mut import = json!({"registration":pin,"alias":call.alias,"digest":call.digest,
        "calls":usize::from(called),"receipt":receipt});
    if let Some(key) = key {
        import["key"] = json!(key);
    }
    if run.is_some() {
        import["replayed"] = json!(replayed);
    }
    Ok(program_report(import, image, report))
}

fn program_report(import: Value, image: String, report: program::Report) -> Value {
    json!({
        "import":import,
        "image":image, "result":report.result, "isError": report.result.is_err(),
        "evidence":report.evidence,"calls":report.calls,"bytes_read":report.bytes_read,
    })
}

fn registered(path: &str) -> Result<(Profile, Vec<u8>)> {
    let (profile, image, registration) = snapshot(Path::new(path)).ok_or("invalid_registration")?;
    let id = profile["id"]
        .as_str()
        .filter(|s| label(s))
        .ok_or("invalid_profile")?;
    let names = profile["read_only"].as_array().ok_or("invalid_profile")?;
    if !only(&profile, &["id", "read_only"]) || !(1..=16).contains(&names.len()) {
        return Err("invalid_profile");
    }
    let mut allowed = Vec::new();
    for value in names {
        let name = value
            .as_str()
            .filter(|s| label(s))
            .ok_or("invalid_profile")?;
        if allowed.iter().any(|prior| prior == name) {
            return Err("invalid_profile");
        }
        allowed.push(name.to_owned());
    }
    let profile = Profile {
        path: path.into(),
        registration,
        id: id.into(),
        allowed,
    };
    Ok((profile, image))
}

fn exchange(path: &str, pin: Option<&str>, call: Option<Call>) -> Result<Value> {
    let (profile, image) = registered(path)?;
    let Some(pin) = pin else {
        return Ok(
            json!({"id":profile.id,"read_only":profile.allowed,"registration":profile.registration}),
        );
    };
    if pin != profile.registration {
        return Err("registration_changed");
    }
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
        if call.projection != Projection::Text {
            let shape = output(tool.get("outputSchema").ok_or("stale_descriptor")?)?;
            if !matches!((&call.projection, shape),
                (Projection::Field(name), Some((key, Shape::String)))
                | (Projection::List(name), Some((key, Shape::List(_))))
                    if name == key)
            {
                return Err("stale_descriptor");
            }
        }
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
        let (failed, text) = content(&result, tool.get("outputSchema"))?;
        // Project only after checking the schema and the entire text mirror.
        let text = match &call.projection {
            Projection::Field(key) if !failed => json!([result["structuredContent"][key]]),
            Projection::List(key) if !failed => {
                json!([result["structuredContent"][key].to_string()])
            }
            _ => json!(text),
        };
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
                if !self.allowed.iter().any(|allowed| allowed == name) {
                    continue;
                }
                if !only(
                    tool,
                    &[
                        "name",
                        "description",
                        "inputSchema",
                        "outputSchema",
                        "annotations",
                    ],
                ) || tool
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
                let output_schema = tool.get("outputSchema");
                let digest = descriptor(&self.registration, hello, tool).ok_or("invalid_tool")?;
                // Both names are validated labels. Descriptions never enter source.
                let alias = format!("{}.{name}", self.id);
                let mut listed = json!({"name":name,"alias":alias,"digest":digest,
                    "guest":{"query":format!("kaji.import_query({alias:?}).await?")},
                    "inputSchema":tool["inputSchema"],"untrusted_description":tool["description"]});
                if let Some(schema) = output_schema {
                    if let Some((key, shape)) = output(schema)? {
                        let method = match shape {
                            Shape::String => "field",
                            Shape::List(_) => "list",
                        };
                        listed["guest"][method] =
                            json!(format!("kaji.import_{method}({alias:?}, {key:?}).await?"));
                    }
                    listed["outputSchema"] = schema.clone();
                }
                tools.push(listed);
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

// Arguments never take lists. Results may declare one bounded list.
fn field(schema: &Value) -> Result<Option<&str>> {
    match output(schema)? {
        None => Ok(None),
        Some((key, Shape::String)) => Ok(Some(key)),
        Some((_, Shape::List(_))) => Err("unsupported_schema"),
    }
}

enum Shape {
    String,
    List(usize),
}

// Exact equality rejects unknown constraints, including references.
fn output(schema: &Value) -> Result<Option<(&str, Shape)>> {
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
    if props.len() != 1 || !label(key) || schema["required"] != json!([key]) {
        return Err(bad);
    }
    let shape = if *spec == json!({"type":"string"}) {
        Shape::String
    } else {
        let max = spec["maxItems"]
            .as_u64()
            .filter(|n| (1..=IMPORT_LIST_LIMIT as u64).contains(n))
            .ok_or(bad)?;
        if *spec != json!({"type":"array","items":{"type":"string"},"maxItems":max}) {
            return Err(bad);
        }
        Shape::List(max as usize)
    };
    Ok(Some((key, shape)))
}

fn content<'a>(result: &'a Value, output_schema: Option<&Value>) -> Result<(bool, Vec<&'a str>)> {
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
    if !failed && let Some(schema) = output_schema {
        let object = result["structuredContent"]
            .as_object()
            .ok_or("unsupported_content")?;
        let matches = match output(schema)? {
            None => object.is_empty(),
            Some((key, Shape::String)) => {
                object.len() == 1 && object.get(key).is_some_and(Value::is_string)
            }
            Some((key, Shape::List(max))) => {
                object.len() == 1
                    && object
                        .get(key)
                        .and_then(Value::as_array)
                        .is_some_and(|items| {
                            items.len() <= max && items.iter().all(Value::is_string)
                        })
            }
        };
        if !matches {
            return Err("unsupported_content");
        }
    }
    Ok((failed, text))
}
