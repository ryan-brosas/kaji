//! A bounded pipeline over one host-supplied text buffer.
use serde::Deserialize;
use std::io::{Error, Result};

pub const MAX_INPUT: usize = 1024 * 1024;
pub const MAX_RESULT: usize = 8192;
pub const MAX_STEPS: usize = 32;

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Contains { text: String },
    Take { lines: usize },
    Count {},
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub steps: Vec<Step>,
}

impl Program {
    /// Each step consumes the previous step's lines. Only the final text escapes.
    pub fn run(&self, input: &str) -> Result<String> {
        if input.len() > MAX_INPUT {
            return Err(Error::other("input exceeds 1 MiB"));
        }
        if !(1..=MAX_STEPS).contains(&self.steps.len()) {
            return Err(Error::other("expected 1 to 32 steps"));
        }
        let mut lines: Vec<_> = input.lines().collect();
        let mut count;
        for step in &self.steps {
            match step {
                Step::Contains { text } => lines.retain(|line| line.contains(text)),
                Step::Take { lines: limit } => lines.truncate(*limit),
                Step::Count {} => {
                    let n = lines.len();
                    lines.clear();
                    count = n.to_string();
                    lines = vec![&count];
                }
            }
        }
        let value = lines.join("\n");
        if value.len() > MAX_RESULT {
            return Err(Error::other("result exceeds 8 KiB, narrow the program"));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_survive_until_count() {
        let p = Program {
            steps: vec![Step::Take { lines: 2 }, Step::Count {}],
        };
        assert_eq!(p.run("abc\r\n\r\ndef").unwrap(), "2");
    }

    #[test]
    fn bounds_apply_before_and_after_execution() {
        let p = Program {
            steps: vec![Step::Take { lines: 1 }],
        };
        assert!(p.run(&"x".repeat(MAX_INPUT + 1)).is_err());
        assert!(p.run(&"x".repeat(MAX_RESULT + 1)).is_err());
        assert!(p.run(&"x".repeat(MAX_RESULT)).is_ok());
        assert!(Program { steps: vec![] }.run("").is_err());
        assert!(
            Program {
                steps: (0..=MAX_STEPS).map(|_| Step::Count {}).collect()
            }
            .run("")
            .is_err()
        );
    }
}
