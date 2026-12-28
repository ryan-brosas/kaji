//! Local turn fixture. The example uses memory and the restart tests use SQLite.
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod inspect;
#[cfg(test)]
mod journal;
#[cfg(test)]
mod recovery;

const QUESTION: &str = "Where does Kaji reject extra arguments and which test covers it?";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Read {
    Exit,
    Test,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Event {
    User(String),
    Attempt(usize),
    Batch { attempt: usize, calls: Vec<Read> },
    Receipt { slot: usize, evidence: String },
    Answer { attempt: usize, text: String },
    Stopped,
}

#[derive(Debug, PartialEq)]
enum Next {
    Prepare,
    Wait(usize),
    Dispatch(usize, Read),
    Done,
}

#[derive(Default)]
struct View {
    question: String,
    attempt: usize,
    pending: bool,
    calls: Vec<Read>,
    evidence: Vec<String>,
    done: bool,
}

impl View {
    fn next(&self) -> Next {
        if self.done {
            Next::Done
        } else if self.pending {
            Next::Wait(self.attempt)
        } else if let Some(call) = self.calls.get(self.evidence.len()) {
            Next::Dispatch(self.evidence.len(), *call)
        } else {
            Next::Prepare
        }
    }

    fn replay(events: &[Event]) -> Result<Self, &'static str> {
        let mut state = Self::default();
        for (i, event) in events.iter().enumerate() {
            match (state.next(), event) {
                (_, Event::User(q)) if i == 0 && !q.is_empty() => state.question = q.clone(),
                _ if i == 0 => return Err("missing question"),
                (Next::Prepare, Event::Attempt(id)) if *id == state.attempt + 1 && *id <= 2 => {
                    state.attempt = *id;
                    state.pending = true;
                }
                (Next::Wait(1), Event::Batch { attempt: 1, calls }) if calls.len() == 2 => {
                    state.pending = false;
                    state.calls = calls.clone();
                }
                (Next::Dispatch(expected, _), Event::Receipt { slot, evidence })
                    if *slot == expected =>
                {
                    state.evidence.push(evidence.clone())
                }
                (Next::Wait(2), Event::Answer { attempt: 2, .. }) => state.done = true,
                (Next::Done, _) => return Err("already terminal"),
                (_, Event::Stopped) => state.done = true,
                _ => return Err("unexpected transition"),
            }
        }
        if events.is_empty() {
            return Err("empty session");
        }
        Ok(state)
    }

    fn context(&self, limit: usize) -> Result<String, &'static str> {
        if self.next() != Next::Prepare {
            return Err("incomplete turn");
        }
        let prompt = serde_json::to_string(&(&self.question, &self.calls, &self.evidence)).unwrap();
        if prompt.len() > limit {
            return Err("context full");
        }
        Ok(prompt)
    }
}

// A closed catalog of two searches over immutable source, with no arbitrary file access.
fn search(call: Read, allowed: bool) -> Result<String, &'static str> {
    if !allowed {
        return Err("read revoked");
    }
    let (path, source, needle) = match call {
        Read::Exit => (
            "src/main.rs",
            include_str!("../../../../../apps/cli/src/main.rs"),
            "return ExitCode::from(2)",
        ),
        Read::Test => (
            "tests/cli.rs",
            include_str!("../../../../../apps/cli/tests/cli.rs"),
            "fn rejects_extra_arguments",
        ),
    };
    let (line, text) = source
        .lines()
        .enumerate()
        .find(|(_, s)| s.contains(needle))
        .ok_or("missing evidence")?;
    Ok(format!("{path}:{} {}", line + 1, text.trim()))
}

// The scripted provider consumes only the projected request.
fn provider(id: usize, prompt: &str) -> Event {
    let (_, calls, results): (String, Vec<Read>, Vec<String>) =
        serde_json::from_str(prompt).unwrap();
    if calls.is_empty() {
        Event::Batch {
            attempt: id,
            calls: vec![Read::Exit, Read::Test],
        }
    } else {
        Event::Answer {
            attempt: id,
            text: results.join("\n"),
        }
    }
}

// A single writer validates the candidate history before replacing its serialized snapshot.
fn commit(bytes: &mut Vec<u8>, event: Event) -> Result<(), &'static str> {
    let mut log: Vec<Event> = serde_json::from_slice(bytes).map_err(|_| "invalid journal")?;
    log.push(event);
    View::replay(&log)?;
    *bytes = serde_json::to_vec(&log).unwrap();
    Ok(())
}

fn start() -> Vec<u8> {
    serde_json::to_vec(&[Event::User(QUESTION.into())]).unwrap()
}

fn step(bytes: &mut Vec<u8>, allowed: bool, limit: usize) -> Result<bool, &'static str> {
    let log: Vec<Event> = serde_json::from_slice(bytes).map_err(|_| "invalid journal")?;
    let view = View::replay(&log)?;
    advance(&view, allowed, limit, provider, |event| {
        commit(bytes, event)
    })
}

// A reservation must commit before inference. A restart sees only durable facts.
fn advance(
    view: &View,
    allowed: bool,
    limit: usize,
    infer: impl FnOnce(usize, &str) -> Event,
    mut append: impl FnMut(Event) -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    match view.next() {
        Next::Prepare => {
            let prompt = view.context(limit)?;
            let id = view.attempt + 1;
            append(Event::Attempt(id))?;
            append(infer(id, &prompt))?;
        }
        Next::Wait(_) => return Err("reconcile inference"),
        Next::Dispatch(slot, call) => {
            let evidence = search(call, allowed)?;
            append(Event::Receipt { slot, evidence })?;
        }
        Next::Done => return Ok(false),
    }
    Ok(true)
}

fn main() {
    let mut bytes = start();
    while step(&mut bytes, true, 512).unwrap() {}
    let events: Vec<Event> = serde_json::from_slice(&bytes).unwrap();
    for event in events {
        println!("{event:?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after_one_read() -> Vec<u8> {
        let mut bytes = start();
        for _ in 0..2 {
            assert!(step(&mut bytes, true, 512).unwrap());
        }
        bytes
    }

    #[test]
    fn resume_only_missing_read_and_finish_once() {
        let mut bytes = after_one_read();
        let log: Vec<Event> = serde_json::from_slice(&bytes).unwrap();
        let recovered = View::replay(&log).unwrap();
        assert_eq!(recovered.next(), Next::Dispatch(1, Read::Test));
        assert!(recovered.context(512).is_err());
        while step(&mut bytes, true, 512).unwrap() {}
        let log: Vec<Event> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(log.len(), 7);
        let Some(Event::Answer { text, .. }) = log.last() else {
            panic!()
        };
        assert!(text.contains("src/main.rs:") && text.contains("tests/cli.rs:"));
        assert!(!step(&mut bytes, false, 0).unwrap());
    }

    #[test]
    fn repeated_receipt_cannot_advance_another_slot() {
        let mut bytes = after_one_read();
        let before = bytes.clone();
        assert!(
            commit(
                &mut bytes,
                Event::Receipt {
                    slot: 0,
                    evidence: "again".into()
                }
            )
            .is_err()
        );
        assert_eq!(bytes, before);
    }

    #[test]
    fn revoke_between_calls() {
        let mut bytes = after_one_read();
        let before = bytes.clone();
        assert_eq!(step(&mut bytes, false, 512), Err("read revoked"));
        assert_eq!(bytes, before);
    }

    #[test]
    fn context_overflow_does_not_start_second_attempt() {
        let mut bytes = after_one_read();
        step(&mut bytes, true, 512).unwrap();
        let before = bytes.clone();
        assert_eq!(step(&mut bytes, true, 1), Err("context full"));
        assert_eq!(bytes, before);
    }

    #[test]
    fn unfinished_inference_needs_a_decision() {
        let mut bytes = start();
        commit(&mut bytes, Event::Attempt(1)).unwrap();
        assert_eq!(step(&mut bytes, true, 512), Err("reconcile inference"));
    }

    #[test]
    fn stop_wins_against_late_completion() {
        let mut bytes = start();
        commit(&mut bytes, Event::Attempt(1)).unwrap();
        commit(&mut bytes, Event::Stopped).unwrap();
        assert!(
            commit(
                &mut bytes,
                Event::Batch {
                    attempt: 1,
                    calls: vec![Read::Exit, Read::Test]
                }
            )
            .is_err()
        );
        assert!(!step(&mut bytes, true, 512).unwrap());
    }
}
