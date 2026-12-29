use crate::session::{
    Command, CommandId, Error, Revision, Session, SessionHandle, SessionId, Status, TurnId,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fmt::Display, path::PathBuf, str::FromStr, sync::Arc};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Body {
    Ask {
        session: String,
        command: String,
        text: String,
    },
    Steer {
        session: String,
        command: String,
        turn: String,
        expected: String,
        text: String,
    },
    FollowUp {
        session: String,
        command: String,
        text: String,
    },
    FollowUpAt {
        session: String,
        command: String,
        turn: String,
        expected: String,
        text: String,
    },
    Stop {
        session: String,
        command: String,
        turn: String,
    },
    Resume {
        session: String,
        command: String,
        turn: String,
        expected: String,
    },
    Withdraw {
        session: String,
        command: String,
        queued: String,
        expected: String,
    },
    Status {
        session: String,
    },
    Queued {
        session: String,
    },
}

pub(super) struct Owner {
    session: Arc<Session>,
    instance: String,
}

pub(super) enum Action {
    Submit(CommandId, Command),
    Status,
    Queued,
}

fn canonical<T: FromStr + Display>(value: &str) -> Result<T, &'static str> {
    let parsed: T = value.parse().map_err(|_| "invalid_record")?;
    if parsed.to_string() != value {
        return Err("invalid_record");
    }
    Ok(parsed)
}

fn text(value: String) -> Result<String, &'static str> {
    if value.len() > 4096 || value.trim().is_empty() {
        return Err("invalid_record");
    }
    Ok(value)
}

fn error(error: Error) -> &'static str {
    match error {
        Error::Conflict => "conflict",
        Error::Busy => "busy",
        Error::Unconfirmed => "unconfirmed",
        Error::Denied => "denied",
        _ => "unavailable",
    }
}

impl Owner {
    pub(super) async fn new(
        dir: PathBuf,
        session: Arc<Session>,
        instance: String,
    ) -> Result<Self, Error> {
        if instance.len() != 16
            || !instance
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(Error::Denied);
        }
        Session::verify(dir, session.id()).await?;
        Ok(Self { session, instance })
    }

    pub(super) fn id(&self) -> SessionId {
        self.session.id()
    }

    pub(super) fn instance(&self) -> &str {
        &self.instance
    }

    pub(super) fn prepare(&self, body: Body) -> Result<Action, &'static str> {
        let (session, action) = match body {
            Body::Ask {
                session,
                command,
                text: value,
            } => (
                session,
                Action::Submit(canonical(&command)?, Command::Ask { text: text(value)? }),
            ),
            Body::Steer {
                session,
                command,
                turn,
                expected,
                text: value,
            } => (
                session,
                Action::Submit(
                    canonical(&command)?,
                    Command::SteerAt {
                        turn: canonical(&turn)?,
                        expected: canonical(&expected)?,
                        text: text(value)?,
                    },
                ),
            ),
            Body::FollowUp {
                session,
                command,
                text: value,
            } => (
                session,
                Action::Submit(
                    canonical(&command)?,
                    Command::FollowUp { text: text(value)? },
                ),
            ),
            Body::FollowUpAt {
                session,
                command,
                turn,
                expected,
                text: value,
            } => (
                session,
                Action::Submit(
                    canonical(&command)?,
                    Command::FollowUpAt {
                        turn: canonical(&turn)?,
                        expected: canonical(&expected)?,
                        text: text(value)?,
                    },
                ),
            ),
            Body::Stop {
                session,
                command,
                turn,
            } => (
                session,
                Action::Submit(
                    canonical(&command)?,
                    Command::Stop {
                        turn: canonical::<TurnId>(&turn)?,
                    },
                ),
            ),
            Body::Resume {
                session,
                command,
                turn,
                expected,
            } => (
                session,
                Action::Submit(
                    canonical(&command)?,
                    Command::Resume {
                        turn: canonical::<TurnId>(&turn)?,
                        expected: canonical::<Revision>(&expected)?,
                    },
                ),
            ),
            Body::Withdraw {
                session,
                command,
                queued,
                expected,
            } => (
                session,
                Action::Submit(
                    canonical(&command)?,
                    Command::Withdraw {
                        command: canonical::<CommandId>(&queued)?,
                        expected: canonical::<Revision>(&expected)?,
                    },
                ),
            ),
            Body::Status { session } => (session, Action::Status),
            Body::Queued { session } => (session, Action::Queued),
        };
        if canonical::<SessionId>(&session)? != self.id() {
            return Err("denied");
        }
        Ok(action)
    }

    pub(super) async fn dispatch(&self, action: Action) -> Result<Value, &'static str> {
        let handle = self.session.handle();
        match action {
            Action::Submit(id, command) => {
                let receipt = handle.submit(id, command).await.map_err(error)?;
                Ok(json!({
                    "command": receipt.command.to_string(),
                    "admitted": true,
                    "turn": receipt.turn.map(|turn| turn.to_string()),
                    "revision": receipt.revision.to_string()
                }))
            }
            Action::Queued => {
                let queue = self.session.queued();
                let ids =
                    |items: &[CommandId]| items.iter().map(ToString::to_string).collect::<Vec<_>>();
                Ok(json!({
                    "revision": queue.revision.to_string(),
                    "cursor": queue.cursor.as_str(),
                    "steering": ids(&queue.steering),
                    "follow_ups": ids(&queue.follow_ups)
                }))
            }
            Action::Status => {
                let snapshot = handle.snapshot().await.map_err(error)?;
                let (status, turn) = match snapshot.status {
                    Status::Idle => ("idle", None),
                    Status::Running(turn) => ("running", Some(turn)),
                    Status::Held(turn) => ("held", Some(turn)),
                    Status::Finished(turn) => ("finished", Some(turn)),
                    Status::Uncertain(turn) => ("uncertain", Some(turn)),
                };
                Ok(json!({
                    "status": status,
                    "turn": turn.map(|turn| turn.to_string()),
                    "revision": snapshot.revision.to_string()
                }))
            }
        }
    }
}
