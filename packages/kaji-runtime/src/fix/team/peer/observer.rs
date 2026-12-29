//! Read-only projection of one operator-pinned peer. A cursor is a position,
//! never an authority. Reauthorize the binding even on a cursor replay.
use super::*;
use std::io::{Error, ErrorKind};

pub struct Observer {
    path: PathBuf,
    pub(super) stamp: blake3::Hash,
}

/// Status of one local request for independent review. The owner may
/// observe the decision, never a patch or another peer's work.
#[derive(Clone, Copy)]
pub struct Workflow {
    revision: u64,
    until: u64,
    id: blake3::Hash,
}

impl Workflow {
    fn target<'a>(
        reader: &Observer,
        revision: u64,
        binding: &Binding,
        board: &'a Board,
    ) -> Result<(blake3::Hash, &'a Path, &'a Artifact, Status)> {
        let unavailable = || denied("review request unavailable");
        let receipt = board
            .log
            .iter()
            .find(|row| row.revision == revision)
            .ok_or_else(unavailable)?;
        let Action::RequestReview {
            task,
            epoch,
            plan,
            digest,
        } = &receipt.request.action
        else {
            return Err(unavailable());
        };
        let work = board.tasks.get(task).ok_or_else(unavailable)?;
        let current = work.plan.as_ref().ok_or_else(unavailable)?;
        let proof = receipt.verified.as_ref().ok_or_else(unavailable)?;
        // Board replay enforces the assigned reviewer's decision for this
        // exact plan and digest before either Reviewed or Completed.
        if receipt.request.actor != binding.member
            || work.owner.as_ref() != Some(&binding.member)
            || work.epoch != *epoch
            || current.revision != *plan
            || current.verified.as_ref() != Some(proof)
            || &proof.digest != digest
            || !matches!(
                work.status,
                Status::AwaitingReview | Status::Reviewed | Status::Completed
            )
        {
            return Err(unavailable());
        }
        let mut hash = blake3::Hasher::new_derive_key("kaji/team/1 workflow");
        hash.update(reader.stamp.as_bytes());
        serde_json::to_writer(&mut hash, &(receipt, &work.reviewer, &current.fix_dir))?;
        Ok((hash.finalize(), &current.fix_dir, proof, work.status))
    }

    pub fn open(reader: &Observer, revision: u64, until: u64) -> Result<Self> {
        active(until)?;
        let (binding, board) = reader.snapshot()?;
        let (id, ..) = Self::target(reader, revision, &binding, &board)?;
        let grant = Self {
            id,
            revision,
            until,
        };
        grant.get(reader)?;
        Ok(grant)
    }

    pub fn get(&self, reader: &Observer) -> Result<Value> {
        active(self.until)?;
        let (binding, board) = reader.snapshot()?;
        let (id, dir, expected, _) = Self::target(reader, self.revision, &binding, &board)?;
        require(id == self.id, "changed review request")?;
        // Observe only an immediate child of the operator's private fix
        // root. Accepted requires the failing baseline and passing candidate.
        let proof = binding.observe(dir, Evidence::Accepted)?;
        require(&proof == expected, "changed verification")?;
        // A release or a binding change during the evidence read revokes access.
        let (binding, board) = reader.snapshot()?;
        let (id, .., state) = Self::target(reader, self.revision, &binding, &board)?;
        require(id == self.id, "changed review request")?;
        active(self.until)?;
        Ok(
            json!({"id":id.to_hex().as_str(),"state":state,"baseline":"failed",
            "candidate":"passed","review":if state==Status::AwaitingReview {"pending"} else {"recorded"}}),
        )
    }
}

impl Observer {
    /// Keep the same binding for the lifetime of this local connection.
    pub fn open(path: &Path) -> Result<Self> {
        let (binding, stamp) = Binding::load(path)?;
        binding.authorize(&show(&binding.dir)?)?;
        Ok(Self {
            path: path.to_owned(),
            stamp,
        })
    }

    pub(super) fn current(&self) -> Result<Binding> {
        let (binding, stamp) = Binding::load(&self.path)?;
        require(stamp == self.stamp, "peer binding changed")?;
        Ok(binding)
    }

    pub(super) fn snapshot(&self) -> Result<(Binding, Board)> {
        let binding = self.current()?;
        let board = show(&binding.dir)?;
        binding.authorize(&board)?;
        self.current()?;
        Ok((binding, board))
    }

    /// Only the viewer's work, pending offers and review duties. Omit
    /// dependency names which may belong to unrelated actors.
    pub fn assignments(&self) -> Result<Value> {
        let (binding, board) = self.snapshot()?;
        let assignments = board.assignments(&binding.member);
        Ok(json!({"revision":board.revision,"assignments":assignments}))
    }

    /// Project this binding's current context. Never trust a caller-supplied
    /// member or reuse the previous projection after a board change.
    pub fn context(&self, search: Option<&str>) -> Result<Value> {
        let (binding, board) = self.snapshot()?;
        board.scoped_context(&binding.member, &binding.board, search, |dir| {
            binding.scoped(dir)
        })
    }

    /// Read only this peer's own action kinds. Trace positions are scoped to
    /// this binding and cannot resume an inbox read or an operator export.
    pub fn trace(&self, through: Option<&str>) -> Result<Value> {
        let (binding, board) = self
            .snapshot()
            .map_err(|_| denied("cannot verify trace scope"))?;
        board.trace_page(&binding.member, Some(&self.stamp), through)
    }

    fn cursor(&self, revision: u64) -> String {
        let mut hash = blake3::Hasher::new_derive_key("kaji/team/1 observer cursor");
        hash.update(self.stamp.as_bytes());
        hash.update(&revision.to_le_bytes());
        hash.finalize().to_hex().to_string()
    }

    /// Return at most four entries to accommodate escaped text in both MCP
    /// result representations. Reading does not acknowledge a message.
    pub fn inbox(&self, cursor: Option<&str>) -> Result<Value> {
        let (binding, board) = self.snapshot()?;
        let after = match cursor {
            None => 0,
            // A board has at most MAX_LOG + 1 revisions. Never scan any
            // unbounded client input or accept an offset from another peer.
            Some(value) => (1..=board.revision)
                .find(|n| self.cursor(*n) == value)
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid peer cursor"))?,
        };
        let page = binding.inbox(&board, after, 4)?;
        let through = page["through"]
            .as_u64()
            .ok_or_else(|| denied("missing position"))?;
        Ok(json!({"entries":page["entries"],"more":page["more"],"cursor":self.cursor(through)}))
    }
}
