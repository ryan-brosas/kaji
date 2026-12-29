//! Optional active-turn editor. The ordinary event feed remains unread,
//! ready to print the authoritative transcript once the screen closes.
use super::{Editor, Input, Result, Screen, read, terminal};
use kaji_runtime::session::{
    Change, Command, CommandId, Cursor, Error, Feed, Session, SessionHandle, TurnId,
};

pub(in crate::inspect) struct Guide<'a> {
    pub(in crate::inspect) profile: &'a str,
    pub(in crate::inspect) guest: bool,
}

impl Guide<'_> {
    pub(in crate::inspect) async fn run(
        self,
        mut screen: Screen<impl std::io::Write>,
        session: &Session,
        mut turn: TurnId,
        after: Cursor,
        stop: CommandId,
        question: &str,
    ) -> Result<bool> {
        let handle = session.handle();
        let mut events = handle.subscribe(Some(after));
        let mode = if self.guest { "guest" } else { "direct" };
        let mut editor = Editor::default();
        let mut notice = String::new();
        let mut phase = "Running";
        loop {
            let queue = session.queued();
            let newest = queue.steering.last().copied();
            let follow = queue.follow_ups.last().copied();
            let (cols, lines) = terminal::size()?;
            let small = cols < 56 || lines < 12;
            let width = usize::from(cols.saturating_sub(1));
            if small {
                screen.paint(&["Resize to 56x12 or press Ctrl-C to stop"
                    .chars()
                    .take(width)
                    .collect()])?;
            } else {
                screen.paint(&[
                    format!("Guide  {mode}  {}  {phase}", self.profile),
                    if self.profile == "scripted" {
                        "The recording keeps its original answer."
                    } else {
                        "Further model requests may incur charges."
                    }
                    .into(),
                    format!(
                        "Steering {}  revision {}",
                        queue.steering.len(),
                        queue.revision
                    ),
                    newest.map_or_else(String::new, |id| format!("Newest {id}")),
                    format!("Follow-ups {}  turn {turn}", queue.follow_ups.len()),
                    follow.map_or_else(String::new, |id| format!("Newest {id}")),
                    editor.draft.line(width),
                    notice.clone(),
                    "Enter steer   Ctrl-U withdraw newest   Ctrl-C stop".into(),
                    "Alt-Enter queue follow-up   Ctrl-X withdraw newest".into(),
                    "Esc clear draft   Ctrl-Z undo".into(),
                ])?;
            }
            let input = tokio::select! {
                entry = events.next() => {
                    let entry = entry?.ok_or(Error::Unconfirmed)?;
                    match entry.change {
                        Change::Answer { .. } => {
                            if handle.snapshot().await?.cursor == entry.cursor {
                                return Ok(false);
                            }
                            (turn, _) = crate::inspect::promotion(&entry, &mut events).await?;
                            editor.switch_turn();
                            notice = if editor.undo.is_some() {
                                "Started queued follow-up. Ctrl-Z restores draft."
                            } else {
                                "Started queued follow-up"
                            }.into();
                            phase = "Running";
                        }
                        Change::ReconciliationRequired |
                        Change::Failed { .. } | Change::Stopped => return Ok(false),
                        Change::ToolSettled { .. } | Change::GuestSettled { .. } => phase = "Tool settled",
                        Change::Prepared { .. } => phase = "Prepared",
                        Change::PreparationDiscarded => phase = "Refreshing",
                        Change::Steered(_) => phase = "Steered",
                        _ => {}
                    }
                    continue;
                }
                event = read() => editor.input(event?, small),
            };
            let expected = queue.revision;
            let command = match input {
                Input::Stop => return Ok(true),
                Input::Escape => {
                    editor = Editor::default();
                    notice.clear();
                    continue;
                }
                Input::Updated(message) => {
                    notice = message.into();
                    continue;
                }
                Input::Withdraw | Input::WithdrawFollowUp => {
                    let steering = matches!(input, Input::Withdraw);
                    let Some(command) = (if steering { newest } else { follow }) else {
                        notice = if steering {
                            "No pending steering"
                        } else {
                            "No pending follow-up"
                        }
                        .into();
                        continue;
                    };
                    Command::Withdraw { command, expected }
                }
                Input::FollowUp => {
                    if editor.draft.text.trim().is_empty() {
                        notice = "Enter a follow-up".into();
                        continue;
                    }
                    if self.profile == "scripted" && editor.draft.text != question {
                        notice = "Use the recorded question".into();
                        continue;
                    }
                    Command::FollowUpAt {
                        turn,
                        expected,
                        text: editor.draft.text.clone(),
                    }
                }
                Input::Enter => {
                    if editor.draft.text.trim().is_empty() {
                        notice = "Enter guidance".into();
                        continue;
                    }
                    Command::SteerAt {
                        turn,
                        expected,
                        text: editor.draft.text.clone(),
                    }
                }
            };
            let id = loop {
                let id = crate::inspect::command_id();
                if id != stop && handle.receipt(id).await?.is_none() {
                    break id;
                }
            };
            let success = match &command {
                Command::Withdraw { command, .. } => format!("Withdrawn {command}"),
                Command::FollowUpAt { .. } if width < 56 => format!("Queued next {id}"),
                Command::FollowUpAt { .. } => format!("Queued follow-up {id}"),
                _ => format!("Queued steer {id}"),
            };
            notice = match handle.submit(id, command).await {
                Ok(_) => {
                    if matches!(input, Input::Enter | Input::FollowUp) {
                        editor = Editor::default();
                    }
                    success
                }
                Err(Error::Busy) => "Queue full. Draft kept.".into(),
                Err(Error::Conflict) => "Turn changed. Review the queue before retrying.".into(),
                Err(e) => return Err(e.into()),
            };
        }
    }
}
