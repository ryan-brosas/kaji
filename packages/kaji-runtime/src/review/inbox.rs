//! Deliver one addressed board entry to a named, local read-only program.
//! Only its reference and checked image ID enter the assignment.
use super::*;
use crate::fix::team::{self, Board};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub dir: PathBuf,
    pub board: String,
    pub revision: u64,
}

/// One future direct message after an operator-reviewed board snapshot.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboxWatch {
    pub dir: PathBuf,
    pub board: String,
    pub after: u64,
    pub sender: String,
}

impl InboxWatch {
    fn snapshot(&self, name: &str) -> Result<Board> {
        let board = team::show(&self.dir)?;
        if board.board != self.board
            || board.revision < self.after
            || self.sender == name
            || !board.member(name)
            || !board.member(&self.sender)
        {
            return Err(denied("stale inbox watch or inactive members"));
        }
        Ok(board)
    }

    pub(super) fn pin(mut self, root: &Path, name: &str, source: &str) -> Result<Self> {
        self.dir = external(root, &self.dir)?;
        if self.snapshot(name)?.revision != self.after {
            return Err(denied("stale board revision"));
        }
        // Check the program now. Rebind the actual message before admission.
        program::Invocation::bind(source, inputs(&self.sender, "message"))
            .map_err(|_| denied("reviewer rejected message inputs"))?;
        Ok(self)
    }

    pub(super) fn first(&self, name: &str) -> Result<Option<Message>> {
        // Search the append-only log, not the filtered inbox. A withdrawn,
        // processed or claimed first match must never authorize its successor.
        let board = self.snapshot(name)?;
        let row = board.log.iter().find(|row| {
            row.revision > self.after
                && row.request.actor == self.sender
                && matches!(&row.request.action, team::Action::Message { to, .. } if to == name)
        });
        Ok(row.map(|r| Message {
            dir: self.dir.clone(),
            board: self.board.clone(),
            revision: r.revision,
        }))
    }
}

fn inputs(sender: &str, text: &str) -> std::collections::BTreeMap<String, String> {
    [
        ("message".into(), text.into()),
        ("sender".into(), sender.into()),
    ]
    .into()
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delivery {
    message: Message,
    sender: String,
    image: String,
}

fn external(root: &Path, dir: &Path) -> Result<PathBuf> {
    let dir = dir.canonicalize()?;
    if dir.starts_with(root) {
        return Err(denied("use an external board"));
    }
    Ok(dir)
}

impl Message {
    /// Select a specific message from a known board snapshot. Starting and
    /// running the review will recheck that message without selecting again.
    pub fn next(root: &Path, name: &str, dir: &Path, board: &str, expected: u64) -> Result<Self> {
        let dir = external(&root.canonicalize()?, dir)?;
        let snapshot = team::show(&dir)?;
        if snapshot.revision != expected {
            return Err(denied("stale board revision"));
        }
        let revision = snapshot
            .deliveries(name, board)?
            .into_iter()
            .find(|d| matches!(d.status, team::DeliveryStatus::Stored))
            .ok_or_else(|| denied("no stored inbox message"))?
            .message;
        Ok(Self {
            dir,
            board: snapshot.board,
            revision,
        })
    }

    fn load(&self, name: &str, source: &str) -> Result<(Board, String, program::Invocation)> {
        let board = team::show(&self.dir)?;
        if board.board != self.board {
            return Err(denied("stale inbox message"));
        }
        let (sender, text) = board.pending_message(name, self.revision)?;
        let sender = sender.to_owned();
        let invocation = program::Invocation::bind(source, inputs(&sender, text))
            .map_err(|_| denied("reviewer rejected message inputs"))?;
        Ok((board, sender, invocation))
    }

    pub(super) fn pin(
        mut self,
        root: &Path,
        name: &str,
        source: &str,
        owner: Option<&str>,
    ) -> Result<Delivery> {
        self.dir = external(root, &self.dir)?;
        let (board, sender, invocation) = self.load(name, source)?;
        if board.log.iter().any(|r| {
            matches!(&r.request.action,
            team::Action::AdmitReview {message, session}
            if *message == self.revision && owner != Some(session.as_str()))
        }) {
            return Err(denied("message already admitted"));
        }
        Ok(Delivery {
            message: self,
            sender,
            image: invocation.requirements().image,
        })
    }
}

impl Delivery {
    pub(super) fn run(
        &self,
        session: &str,
        assignment: &Assignment,
        source: &str,
    ) -> Result<program::Report> {
        let name = &assignment.reviewer;
        let (board, sender, invocation) = self.message.load(name, source)?;
        if self.sender != sender || self.image != invocation.requirements().image {
            return Err(denied("inbox input changed"));
        }
        assignment.check_files()?;
        team::admit_review(
            &self.message.dir,
            &board,
            name,
            self.message.revision,
            session,
        )?;
        // A crash here retries the same admission. Only the review writer
        // can commit the report, and it never posts its contents to the board.
        invocation
            .run_pinned(&assignment.root, &assignment.files)
            .map_err(Error::other)
    }
}
