//! A peer never supplies a sender, local directory or lead decision.
//! The operator provisions one private binding per forced command.
use super::{
    Action, Artifact, Board, Evidence, Request, Status, bounded, denied, evidence, require, show,
    state, submit,
};
use rustix::{
    fs::{CWD, Mode, OFlags, ResolveFlags, openat2},
    process::geteuid,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Result},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

mod message;
pub use message::MessageGrant;
mod observer;
pub use observer::{Observer, Workflow};

fn active(until: u64) -> Result<()> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(std::io::Error::other)?
        .as_secs();
    require(
        (1..=3600).contains(&until.saturating_sub(now)),
        "invalid peer grant deadline",
    )
}

const PROTOCOL: &str = "kaji-team/1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    dir: PathBuf,
    board: String,
    member: String,
    fix_root: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    protocol: String,
    runtime: String,
    os: String,
    arch: String,
    board: String,
    member: String,
    body: Body,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Body {
    View {},
    Inbox {
        after: u64,
    },
    Send {
        id: String,
        expected: u64,
        action: Command,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Claim {
        task: String,
    },
    Release {
        task: String,
        epoch: u32,
    },
    Message {
        to: String,
        text: String,
    },
    WithdrawMessage {
        message: u64,
    },
    Processed {
        message: u64,
    },
    Reply {
        message: u64,
        text: String,
    },
    Plan {
        task: String,
        epoch: u32,
        text: String,
        fix: String,
        digest: String,
    },
    RequestReview {
        task: String,
        epoch: u32,
        plan: u64,
        digest: String,
    },
    Review {
        task: String,
        epoch: u32,
        plan: u64,
        digest: String,
    },
    Reject {
        task: String,
        epoch: u32,
        plan: u64,
        reason: String,
    },
    Complete {
        task: String,
        epoch: u32,
        fix: String,
        digest: String,
    },
}

pub(in crate::fix) fn private(path: &Path, directory: bool) -> Result<File> {
    require(
        path.is_absolute() && path.canonicalize()?.as_os_str() == path.as_os_str(),
        "expected canonical path",
    )?;
    let flags = if directory {
        OFlags::PATH | OFlags::DIRECTORY
    } else {
        OFlags::RDONLY | OFlags::NONBLOCK
    };
    let file = File::from(openat2(
        CWD,
        path,
        flags | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?);
    let m = file.metadata()?;
    require(
        m.uid() == geteuid().as_raw()
            && m.mode() & 0o077 == 0
            && (directory || (m.is_file() && m.nlink() == 1)),
        "expected private operator files",
    )?;
    Ok(file)
}

impl Binding {
    fn load(path: &Path) -> Result<(Self, blake3::Hash)> {
        private(
            path.parent().ok_or_else(|| denied("invalid binding"))?,
            true,
        )?;
        let mut bytes = Vec::new();
        let file = private(path, false)?;
        let meta = file.metadata()?;
        file.take(8193).read_to_end(&mut bytes)?;
        require(bytes.len() <= 8192, "oversized binding")?;
        let binding: Self = serde_json::from_slice(&bytes)?;
        private(&binding.dir, true)?;
        private(&binding.fix_root, true)?;
        require(
            !binding.dir.starts_with(&binding.fix_root)
                && !binding.fix_root.starts_with(&binding.dir)
                && !path.starts_with(&binding.fix_root)
                && !path.starts_with(&binding.dir),
            "overlapping peer roots",
        )?;
        let mut stamp = blake3::Hasher::new_derive_key("kaji/team/1 observer binding");
        stamp.update(&meta.dev().to_le_bytes());
        stamp.update(&meta.ino().to_le_bytes());
        stamp.update(&meta.ctime().to_le_bytes());
        stamp.update(&meta.ctime_nsec().to_le_bytes());
        stamp.update(&bytes);
        Ok((binding, stamp.finalize()))
    }

    fn authorize(&self, board: &Board) -> Result<()> {
        require(
            board.board == self.board && board.peers.contains(&self.member),
            "invalid peer binding",
        )
    }

    fn fix(&self, label: &str) -> Result<PathBuf> {
        require(
            state::name(label) && !label.starts_with('.'),
            "invalid fix label",
        )?;
        Ok(self.fix_root.join(label))
    }

    fn scoped(&self, dir: &Path) -> bool {
        dir.file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| self.fix(s).ok())
            .is_some_and(|path| path.as_os_str() == dir.as_os_str())
    }

    // Called by Board::apply only after ownership, epoch and status checks.
    // A retry recovers its acknowledgement without reopening a moved fix.
    fn observe(&self, dir: &Path, required: Evidence) -> Result<Artifact> {
        require(self.scoped(dir), "fix outside binding")?;
        let root = private(&self.fix_root, true)?;
        let session = File::from(openat2(
            &root,
            dir.file_name().ok_or_else(|| denied("invalid fix"))?,
            OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::PATH,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
        )?);
        let tracked = session.metadata()?;
        let actual = dir.symlink_metadata()?;
        require(
            (tracked.dev(), tracked.ino()) == (actual.dev(), actual.ino()),
            "fix replaced",
        )?;
        evidence(dir, required)
    }

    fn send(&self, id: &str, expected: u64, action: Command) -> Result<Value> {
        require(state::name(id), "invalid request ID")?;
        let action = match action {
            Command::Claim { task } => Action::Claim { task },
            Command::Release { task, epoch } => Action::Release { task, epoch },
            Command::Message { to, text } => Action::Message { to, text },
            Command::WithdrawMessage { message } => Action::WithdrawMessage { message },
            Command::Processed { message } => Action::Processed { message },
            Command::Reply { message, text } => Action::Reply { message, text },
            Command::Plan {
                task,
                epoch,
                text,
                fix,
                digest,
            } => Action::Plan {
                task,
                epoch,
                text,
                fix_dir: self.fix(&fix)?,
                digest,
            },
            Command::RequestReview {
                task,
                epoch,
                plan,
                digest,
            } => Action::RequestReview {
                task,
                epoch,
                plan,
                digest,
            },
            Command::Review {
                task,
                epoch,
                plan,
                digest,
            } => Action::Review {
                task,
                epoch,
                plan,
                digest,
            },
            Command::Reject {
                task,
                epoch,
                plan,
                reason,
            } => Action::Reject {
                task,
                epoch,
                plan,
                reason,
            },
            Command::Complete {
                task,
                epoch,
                fix,
                digest,
            } => Action::Complete {
                task,
                epoch,
                fix_dir: self.fix(&fix)?,
                digest,
            },
        };
        // Give each peer its own command keys on the shared ledger.
        let key = serde_json::to_vec(&(PROTOCOL, &self.board, &self.member, id))?;
        let request = Request {
            id: blake3::hash(&key).to_hex().to_string(),
            board: self.board.clone(),
            actor: self.member.clone(),
            expected,
            action,
        };
        let receipt = submit(
            &self.dir,
            request,
            |b| self.authorize(b),
            |p, a| self.observe(p, a),
        )?;
        Ok(json!({"id":id,"revision":receipt.revision}))
    }

    fn view(&self, board: &Board) -> Value {
        let mut tasks = json!({});
        for (id, work) in &board.tasks {
            let mine = work.owner.as_ref() == Some(&self.member);
            let mut task = json!({"status":work.status, "requires":work.requires, "mine":mine});
            if let Some(assignment) = &work.assignment {
                task["assigned_to_me"] = json!(assignment.peer == self.member);
            }
            if let Some(reviewer) = &work.reviewer {
                task["review_required"] = json!(true);
                if reviewer == &self.member {
                    task["reviewer"] = json!(true);
                    if let Some(plan) = work
                        .plan
                        .as_ref()
                        .filter(|_| work.status != Status::Completed)
                    {
                        task["epoch"] = json!(work.epoch);
                        task["plan"] = json!(plan.revision);
                        if let Some(proof) = &plan.verified {
                            task["digest"] = json!(proof.digest);
                        }
                    }
                }
            }
            if mine {
                task["epoch"] = json!(work.epoch);
                if let Some(plan) = work.plan.as_ref().filter(|p| self.scoped(&p.fix_dir)) {
                    task["plan"] = json!(plan.revision);
                }
            }
            tasks[id] = task;
        }
        json!({"revision":board.revision, "lead":board.lead, "remaining":board.remaining,"tasks":tasks})
    }

    fn inbox(&self, board: &Board, after: u64, limit: usize) -> Result<Value> {
        let inbox = board.inbox(&self.member, &self.board, after)?;
        let mut entries = Vec::new();
        let mut through = after;
        let mut more = false;
        for receipt in inbox.entries {
            match &receipt.request.action {
                Action::Assign { .. }
                | Action::Message { .. }
                | Action::Processed { .. }
                | Action::Reply { .. } => (),
                Action::RequestReview {
                    task, epoch, plan, ..
                } => {
                    let current = board.tasks.get(task).is_some_and(|work| {
                        work.reviewer.as_ref() == Some(&self.member)
                            && work.status == Status::AwaitingReview
                            && work.epoch == *epoch
                            && work.plan.as_ref().is_some_and(|p| p.revision == *plan)
                    });
                    if !current {
                        continue;
                    }
                }
                Action::Approve { task, epoch, plan }
                | Action::Review {
                    task, epoch, plan, ..
                }
                | Action::Reject {
                    task, epoch, plan, ..
                } => {
                    // Local inboxes retain decisions after reassignment.
                    // A peer can only read decisions for its current scope.
                    let current = board.tasks.get(task).is_some_and(|work| {
                        work.owner.as_ref() == Some(&self.member) && work.epoch == *epoch
                    });
                    let scoped = board.log.iter().any(|row| {
                        row.revision == *plan
                            && matches!(&row.request.action, Action::Plan { fix_dir, .. } if self.scoped(fix_dir))
                    });
                    if !current || !scoped {
                        continue;
                    }
                }
                _ => continue,
            }
            if entries.len() == limit {
                more = true;
                break;
            }
            through = receipt.revision;
            entries.push(json!({
                "revision":through,
                "from":receipt.request.actor,
                "action":receipt.request.action
            }));
        }
        if !more {
            through = inbox.revision;
        }
        Ok(json!({"revision":inbox.revision, "entries":entries,"through":through,"more":more}))
    }
}

/// Execute one request with the server-selected binding. Return only the
/// caller's projection, never the local board or an artifact receipt.
pub fn dispatch(path: &Path, request: &Envelope) -> Result<Value> {
    bounded(&request.body)?;
    let (binding, _) = Binding::load(path)?;
    require(
        request.protocol == PROTOCOL
            && request.runtime == crate::VERSION
            && request.os == std::env::consts::OS
            && request.arch == std::env::consts::ARCH
            && request.member == binding.member
            && request.board == binding.board,
        "wrong peer or board",
    )?;
    let mut result = match &request.body {
        Body::Send {
            id,
            expected,
            action,
        } => binding.send(id, *expected, action.clone())?,
        Body::View {} | Body::Inbox { .. } => {
            let board = show(&binding.dir)?;
            binding.authorize(&board)?;
            if let Body::Inbox { after } = &request.body {
                binding.inbox(&board, *after, 64)?
            } else {
                binding.view(&board)
            }
        }
    };
    result["member"] = json!(binding.member);
    result["board"] = json!(binding.board);
    Ok(result)
}
