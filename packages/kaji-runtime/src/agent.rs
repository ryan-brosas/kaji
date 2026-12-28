//! Provider-neutral, bounded agent turns.
use crate::fabric::Program;
use std::io::{Error, Result};

#[derive(Debug, PartialEq)]
pub enum Message {
    User(String),
    Call(Program),
    Result(String),
    Assistant(String),
}

pub enum Action {
    Execute(Program),
    Finish(String),
}

pub trait Provider {
    fn next(&mut self, history: &[Message]) -> Result<Action>;
}

pub fn run(
    provider: &mut impl Provider,
    prompt: String,
    input: &str,
    max_turns: usize,
) -> Result<Vec<Message>> {
    let mut history = vec![Message::User(prompt)];
    for _ in 0..max_turns {
        match provider.next(&history)? {
            Action::Execute(program) => {
                let output = program.run(input)?;
                history.push(Message::Call(program));
                history.push(Message::Result(output));
            }
            Action::Finish(answer) => {
                history.push(Message::Assistant(answer));
                return Ok(history);
            }
        }
    }
    Err(Error::other("agent turn limit reached"))
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Counter;
    impl Provider for Counter {
        fn next(&mut self, history: &[Message]) -> Result<Action> {
            if history.len() == 1 {
                return Ok(Action::Execute(Program {
                    steps: vec![crate::fabric::Step::Count {}],
                }));
            }
            assert_eq!(history.len(), 3);
            assert!(matches!(history[1], Message::Call(_)));
            assert_eq!(history[2], Message::Result("2".into()));
            Ok(Action::Finish("two lines".into()))
        }
    }

    #[test]
    fn provider_receives_only_final_output() {
        let history = run(&mut Counter, "count".into(), "a\nb", 2).unwrap();
        assert_eq!(
            history.last(),
            Some(&Message::Assistant("two lines".into()))
        );
    }

    #[test]
    fn finishing_requires_a_turn() {
        assert_eq!(
            run(&mut Counter, "count".into(), "a\nb", 1)
                .unwrap_err()
                .to_string(),
            "agent turn limit reached"
        );
    }
}
