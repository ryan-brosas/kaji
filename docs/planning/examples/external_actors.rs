//! Synthetic normalized observations. No CLI, network or external credentials.
#![forbid(unsafe_code)]
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Actor {
    Pi,
    Codex,
    ClaudeCode,
    OpenCode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Signal {
    HerdrDone,
    PiAgentEnd,
    OpenCodeQueued,
    PiSettled,
    CodexCompleted,
    ClaudeResult,
    OpenCodeFinished,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Evidence {
    Reproduction(u32),
    Patch { repro: u32, revision: u32 },
    Review(u32),
    TestProposal(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Report {
    actor: Actor,
    generation: u32,
    message: u32,
    signal: Signal,
    evidence: Evidence,
}

#[derive(Default)]
struct Team {
    generations: BTreeMap<Actor, u32>,
    seen: BTreeMap<(Actor, u32), Report>,
    repro: Option<u32>,
    patch: Option<u32>,
    reviewed: bool,
    proposed: bool,
    tested: bool,
}

impl Team {
    // The worker binds actor and generation. IDs are fixture-local.
    fn receive(&mut self, r: Report) -> Result<&'static str, &'static str> {
        use Actor::*;
        use Signal::*;
        if r.generation != *self.generations.get(&r.actor).unwrap_or(&1) {
            return Err("stale program");
        }
        let key = (r.actor, r.message);
        if let Some(old) = self.seen.get(&key) {
            return if *old == r {
                Ok("duplicate")
            } else {
                Err("message conflict")
            };
        }
        match (r.actor, r.signal, r.evidence) {
            (_, HerdrDone, _) | (Pi, PiAgentEnd, _) | (OpenCode, OpenCodeQueued, _) => {
                return Ok("progress");
            }
            (Pi, PiSettled, Evidence::Reproduction(id)) if self.repro.is_none() => {
                self.repro = Some(id)
            }
            (Codex, CodexCompleted, Evidence::Patch { repro, revision })
                if self.repro == Some(repro) && self.patch.is_none_or(|old| revision > old) =>
            {
                self.patch = Some(revision);
                self.reviewed = false;
                self.proposed = false;
                self.tested = false;
            }
            (ClaudeCode, ClaudeResult, Evidence::Review(p)) if self.patch == Some(p) => {
                self.reviewed = true
            }
            (OpenCode, OpenCodeFinished, Evidence::TestProposal(p)) if self.patch == Some(p) => {
                self.proposed = true
            }
            _ => return Err("wrong role, dependency or revision"),
        }
        self.seen.insert(key, r);
        Ok("accepted")
    }
    fn replace_program(&mut self, actor: Actor) {
        *self.generations.entry(actor).or_insert(1) += 1;
    }
    // Only a separate trusted test runner can supply this fact.
    fn verify(&mut self, p: u32, passed: bool) -> Result<(), &'static str> {
        if self.patch != Some(p) || !self.proposed {
            return Err("no matching test proposal");
        }
        self.tested = passed;
        Ok(())
    }
    fn ready_for_operator(&self) -> bool {
        self.reviewed && self.tested
    }
}

fn scenario() -> [Report; 4] {
    use Actor::*;
    use Signal::*;
    [
        Report {
            actor: Pi,
            generation: 1,
            message: 1,
            signal: PiSettled,
            evidence: Evidence::Reproduction(9),
        },
        Report {
            actor: Codex,
            generation: 1,
            message: 2,
            signal: CodexCompleted,
            evidence: Evidence::Patch {
                repro: 9,
                revision: 1,
            },
        },
        Report {
            actor: ClaudeCode,
            generation: 1,
            message: 3,
            signal: ClaudeResult,
            evidence: Evidence::Review(1),
        },
        Report {
            actor: OpenCode,
            generation: 1,
            message: 4,
            signal: OpenCodeFinished,
            evidence: Evidence::TestProposal(1),
        },
    ]
}

fn main() {
    let mut team = Team::default();
    for r in scenario() {
        println!(
            "{:?} terminal status → {}",
            r.actor,
            team.receive(Report {
                signal: Signal::HerdrDone,
                ..r
            })
            .unwrap()
        );
        if r.actor == Actor::Pi {
            team.receive(Report {
                signal: Signal::PiAgentEnd,
                ..r
            })
            .unwrap();
        }
        if r.actor == Actor::OpenCode {
            team.receive(Report {
                signal: Signal::OpenCodeQueued,
                ..r
            })
            .unwrap();
        }
        println!("{:?} → {}", r.evidence, team.receive(r).unwrap());
    }
    println!("Ready before clean test: {}", team.ready_for_operator());
    team.verify(1, true).unwrap();
    println!("Ready for operator review: {}", team.ready_for_operator());
    team.replace_program(Actor::Codex);
    println!("Old Codex process → {:?}", team.receive(scenario()[1]));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_does_not_commit_work() {
        let mut t = Team::default();
        for r in scenario() {
            assert_eq!(
                t.receive(Report {
                    signal: Signal::HerdrDone,
                    ..r
                }),
                Ok("progress")
            );
        }
        assert_eq!(
            t.receive(Report {
                signal: Signal::PiAgentEnd,
                ..scenario()[0]
            }),
            Ok("progress")
        );
        assert_eq!(
            t.receive(Report {
                signal: Signal::OpenCodeQueued,
                ..scenario()[3]
            }),
            Ok("progress")
        );
        assert!(t.seen.is_empty());
    }
    #[test]
    fn redelivery_and_conflict() {
        let mut t = Team::default();
        let r = scenario()[0];
        t.receive(r).unwrap();
        assert_eq!(t.receive(r), Ok("duplicate"));
        assert_eq!(
            t.receive(Report {
                evidence: Evidence::Reproduction(10),
                ..r
            }),
            Err("message conflict")
        );
    }
    #[test]
    fn review_and_test_in_either_order() {
        let [a, b, c, d] = scenario();
        for order in [[a, b, c, d], [a, b, d, c]] {
            let mut t = Team::default();
            for r in order {
                t.receive(r).unwrap();
            }
            assert!(!t.ready_for_operator());
            t.verify(1, false).unwrap();
            assert!(!t.ready_for_operator());
            t.verify(1, true).unwrap();
            assert!(t.ready_for_operator());
        }
    }
    #[test]
    fn new_patch_invalidates_both_checks() {
        let mut t = Team::default();
        for r in scenario() {
            t.receive(r).unwrap();
        }
        t.verify(1, true).unwrap();
        t.receive(Report {
            message: 5,
            evidence: Evidence::Patch {
                repro: 9,
                revision: 2,
            },
            ..scenario()[1]
        })
        .unwrap();
        assert!(!t.ready_for_operator() && !t.reviewed && !t.proposed);
        assert!(t.verify(1, true).is_err());
        assert!(
            t.receive(Report {
                message: 6,
                ..scenario()[2]
            })
            .is_err()
        );
    }
    #[test]
    fn reject_self_review_and_old_program() {
        let mut t = Team::default();
        let [a, b, c, _] = scenario();
        assert!(t.receive(b).is_err());
        t.receive(a).unwrap();
        t.receive(b).unwrap();
        assert!(
            t.receive(Report {
                actor: Actor::Codex,
                ..c
            })
            .is_err()
        );
        t.replace_program(Actor::ClaudeCode);
        assert_eq!(t.receive(c), Err("stale program"));
        assert!(t.receive(Report { generation: 2, ..c }).is_ok());
    }
}
