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

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Command {
    Ask { text: String },
    Steer { turn: TurnId, text: String },
    FollowUp { text: String },
    Stop { turn: TurnId },
    Resume { turn: TurnId, expected: Revision },
}
