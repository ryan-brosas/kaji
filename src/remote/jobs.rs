//! An authenticated request can start one prepared proposal or read its
//! evidence. Acceptance and cleanup require a separate operator on the host.
use super::{Endpoint, Helper, digest};
use kaji_runtime::fix::{MAX_PATCH, Report};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

pub(super) const HELP: &str = "Usage: kaji remote job start /trusted/JOB.json
       kaji remote job show /trusted/JOB.json
       kaji remote job collect /trusted/JOB.json

Start one approved verification, check evidence or export the accepted patch.
The host operator must accept the verified result separately.";

pub(super) fn run(args: &[OsString]) -> ExitCode {
    if matches!(args,[help] if help=="-h" || help=="--help") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let [op, path] = args else {
        eprintln!("{HELP}");
        return 2.into();
    };
    let Some(action @ ("start" | "show" | "collect")) = op.to_str() else {
        eprintln!("{HELP}");
        return 2.into();
    };
    let result = client(Path::new(path), action, Endpoint::send).and_then(|reply| {
        if action == "collect" {
            let mut out = io::stdout().lock();
            out.write_all(reply["patch"].as_str()?.as_bytes()).ok()?;
            out.flush().ok()
        } else {
            Helper::Job.write(&reply)
        }
    });
    if result.is_some() {
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "Remote job unconfirmed. Check the profile and run remote job show before any new submission."
        );
        ExitCode::FAILURE
    }
}

fn request(action: &str, id: &str, approval: &str, arch: &str) -> Option<Value> {
    if !matches!(action, "start" | "show" | "collect")
        || !digest(approval)
        || id.parse::<u128>().ok()?.to_string() != id
    {
        return None;
    }
    Some(
        json!({"protocol":"kaji-ssh-job/1","runtime":kaji_runtime::VERSION,"os":"linux","arch":arch,
        "action":action,"id":id,"digest":approval}),
    )
}

pub(super) fn helper(req: &Value, assignment: crate::job::Assignment) -> Option<Value> {
    let action = req["action"].as_str()?;
    let id = req["id"].as_str()?;
    let approval = req["digest"].as_str()?;
    if *req != request(action, id, approval, std::env::consts::ARCH)? {
        return None;
    }
    crate::job::remote(assignment, action, id, approval).ok()
}

pub(super) fn client(
    path: &Path,
    action: &str,
    send: impl FnOnce(&Endpoint, Helper, &Value) -> Option<Value>,
) -> Option<Value> {
    let endpoint = Endpoint::load(path, &["id", "digest"])?;
    let profile = endpoint.profile();
    let id = profile["id"].as_str()?;
    let req = request(
        action,
        id,
        profile["digest"].as_str()?,
        profile["arch"].as_str()?,
    )?;
    let mut reply = send(&endpoint, Helper::Job, &req)?;
    if reply["id"] != id {
        return None;
    }
    let status = reply["status"].as_str()?;
    let fields = reply.as_object()?.len();
    match (action, status, fields) {
        ("collect", "accepted", 5) if digest(reply["digest"].as_str()?) => {
            let patch = reply["patch"].as_str()?;
            if patch.is_empty() || patch.len() > MAX_PATCH || patch.contains('\0') {
                return None;
            }
        }
        ("show", "not_submitted", 3) => (),
        ("start", "submitted", 4) if reply["reused"] == false => (),
        (
            op,
            "running"
            | "stopping"
            | "stopped"
            | "uncertain"
            | "accepted"
            | "cleaned"
            | "cleanup_pending"
            | "failed"
            | "start_failed"
            | "awaiting_acceptance",
            _,
        ) => match op {
            "start" if fields == 4 && reply["reused"] == true => (),
            "show"
                if fields == 8
                    && reply["cleanup_pending"].is_boolean()
                    && reply["revision"].as_u64()? >= 2
                    && digest(reply["digest"].as_str()?) =>
            {
                for key in ["baseline", "candidate"] {
                    serde_json::from_value::<Option<Report>>(reply.get(key)?.clone()).ok()?;
                }
            }
            _ => return None,
        },
        _ => return None,
    }
    reply["host"] = profile["host"].clone();
    reply["account"] = profile["account"].clone();
    reply["port"] = json!(endpoint.port);
    Some(reply)
}
