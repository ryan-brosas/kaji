use super::Cursor;
use std::{fmt, str::FromStr};

macro_rules! identity {
    ($name:ident, $number:ty, $visibility:vis) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        pub struct $name($visibility $number);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
        impl FromStr for $name {
            type Err = std::num::ParseIntError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                value.parse().map(Self)
            }
        }
    };
}
identity!(SessionId, u128, pub(crate));
identity!(BranchId, u128, pub(crate));
identity!(CommandId, u128, pub);
identity!(TurnId, u128, pub(crate));
identity!(EvidenceId, u128, pub(crate));
identity!(Revision, u64, pub(crate));

/// Token counts reviewed by the session operator against an independent
/// provider record. The digest identifies that record within this session.
/// This evidence cannot settle billing or authorize another request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedUsage {
    pub turn: TurnId,
    pub attempt: u64,
    pub reserved_cursor: Cursor,
    /// Lowercase, 64-digit BLAKE3 digest of a stable provider report identity.
    pub report_digest: String,
    pub input: u64,
    pub output: u64,
    pub cache: Option<super::CacheCounters>,
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Command {
    Ask {
        text: String,
    },
    /// Start a fresh turn at a completed answer in this session. Only user
    /// questions and applied steering on the selected path enter the prompt.
    Branch {
        from: Cursor,
        expected: Revision,
        text: String,
    },
    Steer {
        turn: TurnId,
        text: String,
    },
    FollowUp {
        text: String,
    },
    /// Remove one unconsumed steering instruction or follow-up at this head.
    Withdraw {
        command: CommandId,
        expected: Revision,
    },
    Stop {
        turn: TurnId,
    },
    Resume {
        turn: TurnId,
        expected: Revision,
    },
    /// Attach missing counts to an uncertain request. Use the same command
    /// ID and report when retrying after a lost acknowledgement.
    RecordUsage(ReviewedUsage),
    /// Authorize a new attempt despite a possible charge on this exact
    /// uncertain request. The original reservation is never refunded.
    ReplaceUncertain {
        turn: TurnId,
        attempt: u64,
        expected: Revision,
    },
    /// Queue steering only while the journal remains at the observed revision.
    SteerAt {
        turn: TurnId,
        expected: Revision,
        text: String,
    },
    /// Queue a new turn only if the observed turn and revision are still active.
    /// The receipt stays turnless. The promotion event identifies the new turn.
    FollowUpAt {
        turn: TurnId,
        expected: Revision,
        text: String,
    },
}
