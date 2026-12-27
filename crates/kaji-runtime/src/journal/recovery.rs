//! A scripted turn's restart decisions. A reservation alone never authorizes
//! a new dispatch. Only the original caller can supply a reconciled reply.
use crate::session::Error;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Fact {
    Asked(String),
    Reserved(u64),
    Searches,
    Read { slot: u64, text: String },
    Answer(String),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Step {
    Ask,
    Reserve(u64),
    Reconcile(u64),
    Read(u64),
    Done,
}

#[derive(Debug)]
pub(crate) struct Trace(Step);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    fact: Fact,
}

impl Trace {
    pub(crate) fn replay(rows: &[Vec<u8>]) -> Result<Self, Error> {
        let mut trace = Self(Step::Ask);
        for row in rows {
            let record: Record = serde_json::from_slice(row).map_err(|_| Error::Conflict)?;
            if record.version != 1 {
                return Err(Error::Conflict);
            }
            trace.0 = trace.advance(&record.fact)?;
        }
        Ok(trace)
    }

    pub(crate) fn next(&self) -> Step {
        self.0
    }

    fn advance(&self, fact: &Fact) -> Result<Step, Error> {
        match (self.next(), fact) {
            (Step::Ask, Fact::Asked(text)) if !text.is_empty() => Ok(Step::Reserve(1)),
            (Step::Reserve(id), Fact::Reserved(attempt)) if id == *attempt => {
                Ok(Step::Reconcile(id))
            }
            (Step::Reconcile(1), Fact::Searches) => Ok(Step::Read(0)),
            (Step::Read(id), Fact::Read { slot, text }) if id == *slot && !text.is_empty() => {
                Ok(if id == 0 {
                    Step::Read(1)
                } else {
                    Step::Reserve(2)
                })
            }
            (Step::Reconcile(2), Fact::Answer(text)) if !text.is_empty() => Ok(Step::Done),
            _ => Err(Error::Conflict),
        }
    }

    pub(crate) fn encode(&self, fact: &Fact) -> Result<Vec<u8>, Error> {
        self.advance(fact)?;
        serde_json::to_vec(&Record {
            version: 1,
            fact: fact.clone(),
        })
        .map_err(|_| Error::Conflict)
    }
}
