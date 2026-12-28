//! One operator-prepared review. Keep report contents, paths, digests
//! and the full assignment in the operator's private journal.
use super::{Fault, PARAMS, descriptor, tool_error, tool_result};
use kaji_runtime::review::Outcome;
pub(super) use kaji_runtime::review::RunGrant;
use serde_json::{Value, json};

pub(super) fn tools() -> Vec<Value> {
    let mut start = descriptor(
        "workflow_start",
        "Run the operator's assigned local reviewer once. Retrying returns the existing receipt.",
    );
    start["annotations"] = json!({"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false});
    vec![
        start,
        descriptor(
            "workflow_get",
            "Read this assignment's status and usage without the private report.",
        ),
        descriptor("receipt_get", "Check if this review committed a report."),
    ]
}

pub(super) fn call(binding: &mut Option<RunGrant>, name: &str) -> Result<Value, Fault> {
    if !matches!(name, "workflow_start" | "workflow_get" | "receipt_get") {
        return Err(PARAMS);
    }
    let unknown = || {
        tool_error(
            "outcome_unknown",
            "Check receipt_get before retrying this assignment.",
        )
    };
    let current = if let Some(grant) = binding.as_ref() {
        if name == "workflow_start" {
            match grant.run() {
                Ok(report) => Some(report),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(unknown()),
                Err(_) => grant.get().ok(),
            }
        } else {
            grant.get().ok()
        }
    } else {
        None
    };
    let Some(review) = current else {
        *binding = None;
        return Ok(tool_error(
            "scope_revoked",
            "Ask the operator to check the assignment and deadline.",
        ));
    };
    let view = review.view;
    let mut data = json!({"id":view.session,"revision":view.revision});
    match view.outcome {
        Outcome::Ready if name == "workflow_start" => {
            return Ok(unknown());
        }
        Outcome::Ready => {
            data["state"] = json!(if name == "workflow_get" {
                "ready"
            } else {
                "absent"
            })
        }
        Outcome::Reported {
            result,
            calls,
            bytes_read,
            ..
        } if name == "workflow_get" => {
            data["state"] = json!("reported");
            data["ok"] = json!(result.is_ok());
            data["calls"] = json!(calls);
            data["bytes_read"] = json!(bytes_read);
        }
        Outcome::Reported { .. } => data["state"] = json!("committed"),
        Outcome::Cancelled => unreachable!("a cancelled review cannot satisfy a run grant"),
    }
    Ok(tool_result(data, false))
}
