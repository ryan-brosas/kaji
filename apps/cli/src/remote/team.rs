//! One forced-command connection per request. Only member-scoped commands
//! accepted by the server schema may leave the client.
use super::{Endpoint, Helper};
use kaji_runtime::fix::team::{MAX_REQUEST, peer::Envelope};
use serde_json::{Value, json};
use std::{ffi::OsString, path::Path, process::ExitCode};

pub(super) const HELP: &str = "Usage: kaji remote team view PROFILE
       kaji remote team inbox PROFILE AFTER
       kaji remote team send PROFILE REQUEST.json";

pub(super) fn run(args: &[OsString]) -> ExitCode {
    if matches!(args,[help] if help=="--help"|| help=="-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let result = dispatch(args, Endpoint::send).and_then(|v| Helper::Team.write(&v));
    if result.is_some() {
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "{HELP}\nTeam request unconfirmed. Check the binding and view before retrying with the same ID."
        );
        ExitCode::FAILURE
    }
}

pub(super) fn dispatch(
    args: &[OsString],
    send: impl FnOnce(&Endpoint, Helper, &Value) -> Option<Value>,
) -> Option<Value> {
    let (path, body) = match args {
        [op, p] if op == "view" => (p, json!({"op":"view"})),
        [op, p, after] if op == "inbox" => (
            p,
            json!({"op":"inbox","after":after.to_str()?.parse::<u64>().ok()?}),
        ),
        [op, p, file] if op == "send" => {
            let mut body: Value = kaji_runtime::program::decode_object(
                crate::read(Path::new(file), MAX_REQUEST).ok()?.as_bytes(),
            )?;
            if body
                .as_object_mut()?
                .insert("op".into(), json!("send"))
                .is_some()
            {
                return None;
            }
            (p, body)
        }
        _ => return None,
    };
    let endpoint = Endpoint::load(Path::new(path), &["member", "board"])?;
    let profile = endpoint.profile();
    let board = profile["board"].as_str()?;
    let member = profile["member"].as_str()?;
    if board.parse::<u128>().ok()?.to_string() != board || member.is_empty() || member.len() > 64 {
        return None;
    }
    let request = json!({"protocol":"kaji-team/1","runtime":kaji_runtime::VERSION,"os":"linux","arch":profile["arch"],"board":board,"member":member,"body":body});
    serde_json::from_value::<Envelope>(request.clone()).ok()?;
    let mut response = send(&endpoint, Helper::Team, &request)?;
    let result = &response["result"];
    let rev = result["revision"].as_u64()?;
    if response.as_object()?.len() != 2
        || rev == 0
        || result["board"] != board
        || result["member"] != member
    {
        return None;
    }
    match body["op"].as_str()? {
        "send"
            if result["id"] == body["id"]
                && rev == body["expected"].as_u64()?.checked_add(1)? => {}
        "view" if result["tasks"].is_object() && result["remaining"].is_u64() => (),
        "inbox"
            if result["entries"].as_array()?.len() <= 64
                && result["more"].is_boolean()
                && (body["after"].as_u64()?..=rev).contains(&result["through"].as_u64()?) => {}
        _ => return None,
    }
    Some(response["result"].take())
}
