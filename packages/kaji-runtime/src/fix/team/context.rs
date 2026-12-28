//! One local view for a named actor. Keep unrelated board revisions, raw
//! receipts, filesystem paths and other members' assignments out of the input.
use super::*;
use serde_json::{Value, json};

const MAX_BYTES: usize = 8192;
const MAX_ENTRIES: usize = 8;

/// Read current duties and the newest whole addressed messages and replies.
/// An optional literal matches message text only. The result is stable across
/// unrelated traffic. The trusted local operator controls access to the board.
pub fn context(dir: &Path, member: &str, board: &str, search: Option<&str>) -> Result<Value> {
    show(dir)?.context(member, board, search)
}

impl Board {
    pub(super) fn assignments(&self, member: &str) -> Value {
        let mut assignments = json!({});
        for (name, work) in &self.tasks {
            let mine = work.owner.as_deref() == Some(member);
            let offered = work.assignment.as_ref().is_some_and(|a| a.peer == member);
            let review = work.reviewer.as_deref() == Some(member);
            if (mine || offered || review) && work.status != Status::Completed {
                assignments[name] = json!({"status":work.status, "mine":mine, "offered":offered, "reviewer":review});
            }
        }
        assignments
    }

    pub(super) fn context(&self, member: &str, board: &str, search: Option<&str>) -> Result<Value> {
        self.scoped_context(member, board, search, |_| true)
    }

    pub(super) fn scoped_context(
        &self,
        member: &str,
        board: &str,
        search: Option<&str>,
        owner_scope: impl Fn(&Path) -> bool,
    ) -> Result<Value> {
        if let Some(term) = search {
            state::content(term)
                .map_err(|_| Error::new(ErrorKind::InvalidInput, "invalid search term"))?;
        }
        let inbox = self.inbox(member, board, 0)?;
        let mut assignments = self.assignments(member);
        for (name, work) in &self.tasks {
            if let Some(task) = assignments.get_mut(name) {
                task["epoch"] = json!(work.epoch);
                if let Some(plan) = &work.plan
                    && (work.reviewer.as_deref() == Some(member) || owner_scope(&plan.fix_dir))
                {
                    task["plan"] = json!(plan.revision);
                }
            }
        }
        let mut messages = Vec::new();
        let mut matched = 0;
        for r in inbox.entries.into_iter().rev() {
            let (text, reply) = match &r.request.action {
                Action::Message { text, .. } => (text, None),
                Action::Reply { text, message } => (text, Some(*message)),
                _ => continue,
            };
            if search.is_some_and(|term| !text.contains(term)) {
                continue;
            }
            matched += 1;
            if messages.len() < MAX_ENTRIES {
                messages.push(json!({"revision":r.revision,"from":r.request.actor,"text":text,"reply_to":reply}));
            }
        }
        messages.reverse();
        // Account for JSON escaping and the envelope. Evict oldest whole
        // records, never truncate a message into a different assertion.
        for first in 0..=messages.len() {
            let kept = &messages[first..];
            let result = json!({"v":1, "assignments":assignments,
                "omitted":matched - kept.len(), "messages":kept});
            if serde_json::to_vec(&result)?.len() <= MAX_BYTES {
                return Ok(result);
            }
        }
        Err(denied("oversized assignments"))
    }
}
