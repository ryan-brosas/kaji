//! Operator-provisioned assignments only. No project path, source, grant or
//! command is accepted over the wire.
use kaji_runtime::review::{self, Action, Outcome};
use serde_json::{Value, json};
use ssh::{Endpoint, Helper};
use std::{ffi::OsString, path::Path, process::ExitCode};

#[cfg(feature = "fix")]
mod jobs;
pub(crate) mod ssh;
#[cfg(feature = "fix")]
mod team;
#[cfg(test)]
mod tests;

const HELP: &str = "Usage: kaji remote review /trusted/PROFILE.json
       kaji remote show /trusted/PROFILE.json

Run one named review on an existing SSH host. Show retrieves status only.
Use a private profile directory outside the checkout with known_hosts and identity files.";
const ASSIGNMENT: &str = ".kaji-remote-review";

pub fn run(args: &[OsString]) -> ExitCode {
    let result = match args {
        [arg] if arg == "--help" || arg == "-h" => {
            println!("{HELP}");
            #[cfg(feature = "fix")]
            println!("{}\n{}", jobs::HELP, team::HELP);
            return ExitCode::SUCCESS;
        }
        [arg] if arg == "helper" => Helper::Review.serve(helper),
        [op, path] if op == "review" || op == "show" => {
            let op = if op == "show" { "show" } else { "review" };
            client(Path::new(path), op, Endpoint::send)
                .and_then(|value| Helper::Review.write(&value))
        }
        #[cfg(feature = "fix")]
        [arg] if arg == "job-helper" => {
            Helper::Job.serve(|req| jobs::helper(req, crate::job::Assignment::Proposal))
        }
        #[cfg(feature = "author")]
        [arg, kind] if arg == "job-helper" && kind == "--draft" => {
            Helper::Job.serve(|req| jobs::helper(req, crate::job::Assignment::Draft))
        }
        #[cfg(feature = "fix")]
        [cmd, rest @ ..] if cmd == "job" => return jobs::run(rest),
        #[cfg(feature = "fix")]
        [cmd, rest @ ..] if cmd == "team" => return team::run(rest),
        _ => {
            eprintln!("{HELP}");
            return 2.into();
        }
    };
    if result.is_some() {
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "Remote request unconfirmed. Check the profile and use show before any new submission."
        );
        ExitCode::FAILURE
    }
}

fn request(action: &str, reviewer: &str, digest: &str, arch: &str) -> Value {
    json!({
        "protocol":"kaji-ssh-review/1", "runtime":kaji_runtime::VERSION,
        "os":"linux", "arch":arch, "action":action, "reviewer":reviewer, "digest":digest
    })
}

fn helper(req: &Value) -> Option<Value> {
    let action = req["action"].as_str()?;
    if !matches!(action, "review" | "show") {
        return None;
    }

    // The dedicated account starts in its operator-controlled login directory.
    let dir = Path::new(ASSIGNMENT);
    let current = review::show(dir).ok()?;
    if current.view.assignment.is_inbox_review() || current.view.assignment.requires_queue() {
        return None;
    }
    let digest = match &current.view.outcome {
        Outcome::Ready => &current.digest,
        Outcome::Reported {
            request,
            queued_by: None,
            ..
        } => request,
        Outcome::Cancelled | Outcome::Queued { .. } | Outcome::Reported { .. } => return None,
    };
    if *req
        != request(
            action,
            &current.view.assignment.reviewer,
            digest,
            std::env::consts::ARCH,
        )
    {
        return None;
    }
    let report = if action == "review" {
        // Rechecks the digest under the writer lease, verifies the root,
        // reviewer and pinned input revisions, or returns a committed receipt.
        review::decide(dir, digest, Action::Run).ok()?
    } else {
        current
    };
    Some(json!({"session":report.view.session,
        "receipt":report.digest, "outcome":report.view.outcome}))
}

fn label(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn client(
    path: &Path,
    action: &str,
    send: impl FnOnce(&Endpoint, Helper, &Value) -> Option<Value>,
) -> Option<Value> {
    let endpoint = Endpoint::load(path, &["reviewer", "digest"])?;
    let profile = endpoint.profile();
    let name = profile["reviewer"].as_str()?;
    let expected = profile["digest"].as_str()?;
    if !label(name) || !digest(expected) {
        return None;
    }
    let req = request(action, name, expected, profile["arch"].as_str()?);
    let mut response = send(&endpoint, Helper::Review, &req)?;
    if response.as_object()?.len() != 4
        || !digest(response["receipt"].as_str()?)
        || response["session"].as_str()?.parse::<u128>().is_err()
    {
        return None;
    }
    let outcome: Outcome = serde_json::from_value(response["outcome"].take()).ok()?;
    match &outcome {
        Outcome::Ready if action == "show" && response["receipt"] == expected => (),
        Outcome::Reported {
            request,
            queued_by: None,
            calls,
            bytes_read,
            ..
        } if request == expected && *calls <= 32 && *bytes_read <= 16 * 1024 * 1024 => (),
        _ => return None,
    }
    Some(
        json!({"host":profile["host"],"account":profile["account"],"port":endpoint.port,"request":req,"session":response["session"],
        "receipt":response["receipt"],"outcome":outcome}),
    )
}
