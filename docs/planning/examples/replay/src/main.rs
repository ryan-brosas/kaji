//! Read-only projection of one synthetic, already authorized workflow.
use serde::Deserialize;
use std::collections::BTreeMap;

const DATA: &str = include_str!("../run.jsonl");
type Result<T> = std::result::Result<T, &'static str>;
#[derive(Deserialize, Debug, PartialEq)]
struct Record {
    seq: u32,
    env: String,
    #[serde(flatten)]
    event: Event,
}
#[derive(Deserialize, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Turn { actor: String },
    Program { parent: u32, actor: String },
    Patch { parent: u32, patch: String },
    Tested { parent: u32 },
    Reviewed { parent: u32 },
    Join { tests: u32, review: u32 },
    Approved { parent: u32 },
    Intent { parent: u32, effect: String },
    Applied { parent: u32, effect: String },
}
#[derive(Default, Debug)]
struct View {
    rows: BTreeMap<u32, Record>,
    latest_patch: Option<u32>,
    join: Option<u32>,
    approval: Option<u32>,
    pending: Option<u32>,
    applied: Option<u32>,
}
impl View {
    fn event(&self, id: u32) -> Result<&Event> {
        self.rows
            .get(&id)
            .map(|r| &r.event)
            .ok_or("missing causal predecessor")
    }
    fn push(&mut self, r: Record) -> Result<()> {
        use Event::*;
        let id = r.seq;
        if let Some(old) = self.rows.get(&id) {
            return if old == &r {
                Ok(())
            } else {
                Err("conflicting delivery")
            };
        }
        if id as usize != self.rows.len() + 1 {
            return Err("journal gap");
        }
        match &r.event {
            Turn { .. } if id == 1 => {}
            Program { parent, .. } if matches!(self.event(*parent)?, Turn { .. }) => {}
            Patch { parent, .. }
                if self.pending.is_none()
                    && self.applied.is_none()
                    && matches!(self.event(*parent)?, Program { .. }) =>
            {
                self.latest_patch = Some(id);
                self.join = None;
                self.approval = None;
            }
            Tested { parent } | Reviewed { parent }
                if matches!(self.event(*parent)?, Patch { .. }) => {}
            Join { tests, review } if self.join.is_none() => {
                match (self.event(*tests)?, self.event(*review)?) {
                    (Tested { parent: a }, Reviewed { parent: b })
                        if a == b && Some(*a) == self.latest_patch =>
                    {
                        self.join = Some(id)
                    }
                    _ => return Err("incompatible evidence"),
                }
            }
            Approved { parent } if self.join == Some(*parent) && self.approval.is_none() => {
                self.approval = Some(id)
            }
            Intent { parent, .. }
                if self.approval == Some(*parent)
                    && self.pending.is_none()
                    && self.applied.is_none() =>
            {
                self.pending = Some(id)
            }
            Applied { parent, effect }
                if self.pending == Some(*parent)
                    && matches!(self.event(*parent)?,Intent{effect:e,..} if e==effect) =>
            {
                self.pending = None;
                self.applied = Some(id)
            }
            _ => return Err("invalid transition"),
        }
        self.rows.insert(id, r);
        Ok(())
    }
    fn status(&self) -> &'static str {
        if self.applied.is_some() {
            "applied"
        } else if self.pending.is_some() {
            "outcome unknown at cursor"
        } else if self.approval.is_some() {
            "approved"
        } else if self.join.is_some() {
            "waiting for approval"
        } else {
            "waiting for evidence"
        }
    }
}
fn replay(data: &str, through: u32) -> Result<View> {
    let mut v = View::default();
    for line in data.lines() {
        let r: Record = serde_json::from_str(line).map_err(|_| "invalid event")?;
        if r.seq <= through {
            v.push(r)?
        }
    }
    if v.rows.len() != through as usize {
        return Err("incomplete prefix");
    }
    Ok(v)
}
fn main() -> Result<()> {
    let through = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "9".into())
        .parse()
        .map_err(|_| "expected a cursor")?;
    let v = replay(DATA, through)?;
    for r in v.rows.values() {
        println!("{:02} {:8} {:?}", r.seq, r.env, r.event)
    }
    println!("At {through}: {}", v.status());
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn step_through() {
        for (seq, state) in [
            (5, "waiting for evidence"),
            (6, "waiting for approval"),
            (7, "approved"),
            (8, "outcome unknown at cursor"),
            (9, "applied"),
        ] {
            assert_eq!(replay(DATA, seq).unwrap().status(), state)
        }
    }
    #[test]
    fn duplicate_delivery() {
        let s = format!("{}{}", DATA, DATA.lines().last().unwrap());
        assert_eq!(replay(&s, 9).unwrap().rows.len(), 9);
        assert_eq!(replay(&s, 9).unwrap().status(), "applied");
        let conflict = format!(
            "{}{}",
            DATA,
            DATA.lines().last().unwrap().replace("E9", "E2")
        );
        assert_eq!(replay(&conflict, 9).unwrap_err(), "conflicting delivery")
    }
    #[test]
    fn missing_record() {
        let s = DATA
            .lines()
            .filter(|s| !s.contains("tested"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(replay(&s, 9).unwrap_err(), "journal gap");
        assert_eq!(replay(DATA, 10).unwrap_err(), "incomplete prefix")
    }
    #[test]
    fn mixed_patches() {
        let mut v = replay(DATA, 4).unwrap();
        v.push(Record {
            seq: 5,
            env: "vps".into(),
            event: Event::Patch {
                parent: 2,
                patch: "P2".into(),
            },
        })
        .unwrap();
        v.push(Record {
            seq: 6,
            env: "vps".into(),
            event: Event::Reviewed { parent: 5 },
        })
        .unwrap();
        assert_eq!(
            v.push(Record {
                seq: 7,
                env: "laptop".into(),
                event: Event::Join {
                    tests: 4,
                    review: 6
                }
            }),
            Err("incompatible evidence")
        )
    }
    #[test]
    fn wrong_receipt_or_parent() {
        for s in [
            DATA.replacen("E9", "E8", 1),
            DATA.replace(r#""parent":7"#, r#""parent":6"#),
        ] {
            assert_eq!(replay(&s, 9).unwrap_err(), "invalid transition")
        }
    }
}
