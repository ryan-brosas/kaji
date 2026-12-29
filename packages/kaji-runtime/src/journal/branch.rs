//! Questions form a tree within a session. The event stream, reservations
//! and command receipts stay in their original order across every branch.
use super::*;

impl Journal {
    pub(super) fn answer(&self, cursor: &Cursor) -> Result<(usize, &Committed), Error> {
        let index = self
            .position(Some(cursor))?
            .checked_sub(1)
            .ok_or(Error::ExpiredCursor)?;
        let event = &self.events[index];
        if !matches!(event.change, Change::Answer { .. }) || event.cursor != *cursor {
            return Err(Error::Conflict);
        }
        Ok((index, event))
    }

    // Use only admitted user text. Earlier model output, pages, handles
    // and pending commands must never be promoted into a user instruction.
    pub(super) fn branch_prompt(&self, from: &Cursor, text: &str) -> Result<String, Error> {
        const LIMIT: usize = 2048;
        if text.is_empty() || text.len() > LIMIT || text.trim().is_empty() {
            return Err(Error::Denied);
        }
        let mut path = vec![text];
        let mut size = text.len();
        let mut cursor = from;
        let mut upper = self.events.len();
        loop {
            let (end, answer) = self.answer(cursor)?;
            let turn = answer.turn.ok_or(Error::Conflict)?;
            let start = usize::try_from(turn.0)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .ok_or(Error::Conflict)?;
            if end >= upper || start >= end {
                return Err(Error::Conflict);
            }
            let first = &self.events[start];
            let (Change::Accepted(id) | Change::Promoted(id)) = first.change else {
                return Err(Error::Conflict);
            };
            if first.turn != Some(turn) {
                return Err(Error::Conflict);
            }
            for event in self.events[start + 1..end].iter().rev() {
                if let Change::Steered(command) = event.change {
                    let Some((
                        Command::Steer { turn: target, text }
                        | Command::SteerAt {
                            turn: target, text, ..
                        },
                        _,
                    )) = self.commands.get(&command)
                    else {
                        return Err(Error::Conflict);
                    };
                    if *target != turn || event.turn != Some(turn) {
                        return Err(Error::Conflict);
                    }
                    size += text.len() + 1;
                    if size > LIMIT {
                        return Err(Error::Denied);
                    }
                    path.push(text);
                }
            }
            let (question, parent) = match self.commands.get(&id).map(|(cmd, _)| cmd) {
                Some(
                    Command::Ask { text }
                    | Command::FollowUp { text }
                    | Command::FollowUpAt { text, .. },
                ) => (text, None),
                Some(Command::Branch { from, text, .. }) => (text, Some(from)),
                _ => return Err(Error::Conflict),
            };
            size += question.len() + 1;
            if size > LIMIT {
                return Err(Error::Denied);
            }
            path.push(question);
            let Some(parent) = parent else { break };
            cursor = parent;
            upper = start;
        }
        path.reverse();
        let prompt = path.join("\n");
        if serde_json::to_string(&prompt)
            .map_err(|_| Error::Denied)?
            .len()
            > LIMIT
        {
            return Err(Error::Denied);
        }
        Ok(prompt)
    }
}
