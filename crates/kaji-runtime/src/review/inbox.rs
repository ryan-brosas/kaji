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

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delivery {
    message: Message,
    sender: String,
    image: String,
}

impl Message {
    fn load(&self, name: &str, source: &str) -> Result<(Board, String, program::Invocation)> {
        let board = team::show(&self.dir)?;
        if board.board != self.board || board.processed(self.revision) {
            return Err(denied("stale inbox message"));
        }
        let row = board
            .log
            .iter()
            .find(|r| r.revision == self.revision)
            .ok_or_else(|| denied("missing inbox message"))?;
        let team::Action::Message { to, text } = &row.request.action else {
            return Err(denied("expected a direct message"));
        };
        if to != name {
            return Err(denied("different message recipient"));
        }
        let sender = row.request.actor.clone();
        let inputs = [
            ("message".into(), text.clone()),
            ("sender".into(), sender.clone()),
        ]
        .into();
        let invocation = program::Invocation::bind(source, inputs)
            .map_err(|_| denied("reviewer rejected message inputs"))?;
        Ok((board, sender, invocation))
    }

    pub(super) fn pin(mut self, root: &Path, name: &str, source: &str) -> Result<Delivery> {
        self.dir = self.dir.canonicalize()?;
        if self.dir.starts_with(root) {
            return Err(denied("use an external board"));
        }
        let (board, sender, invocation) = self.load(name, source)?;
        if board.log.iter().any(|r| matches!(r.request.action, team::Action::AdmitReview {message,..} if message == self.revision)) {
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
