//! Restricted grammar experiment. Only the reviewed example is compiled by rustc.
#[path = "collections/loop_vm.rs"]
mod loop_vm;
use serde::{Deserialize, Serialize};
use syn::{Block, Expr, Lit, Stmt};
use tokio::{sync::oneshot, task::JoinSet};

const SOURCE: &str = include_str!("../collection-guest.rs");
const FILE: &str = include_str!("../../../../../apps/cli/tests/cli.rs");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Error {
    Invalid,
    Limit,
    Denied,
    Failed,
    Protocol,
}
type Result<T> = std::result::Result<T, Error>;
type Lane = Result<Option<usize>>;

#[derive(Debug, PartialEq, Eq)]
struct Output {
    cap: usize,
    lines: Vec<usize>,
}
impl Output {
    fn push(&mut self, line: usize) -> Result<()> {
        if self.lines.len() >= self.cap {
            return Err(Error::Limit);
        }
        self.lines.push(line);
        Ok(())
    }
}

include!("support/collection_frontend.rs");

#[derive(Serialize, Deserialize)]
struct Join {
    group: usize,
    slots: [Option<Lane>; 2],
}
impl Join {
    fn accept(&mut self, group: usize, lane: usize, result: Lane) -> Result<()> {
        if group != self.group || lane >= 2 || self.slots[lane].is_some() {
            return Err(Error::Protocol);
        }
        self.slots[lane] = Some(result);
        Ok(())
    }
    fn finish(self) -> Result<[Lane; 2]> {
        let [Some(a), Some(b)] = self.slots else {
            return Err(Error::Protocol);
        };
        Ok([a, b])
    }
}

struct Host {
    credits: usize,
    allowed: bool,
    completed: Vec<(usize, usize)>,
}
impl Default for Host {
    fn default() -> Self {
        Self {
            credits: 8,
            allowed: true,
            completed: vec![],
        }
    }
}
impl Host {
    fn collector(&self, cap: usize) -> Result<Output> {
        Ok(Output { cap, lines: vec![] })
    }
    fn lookup(&self, q: &str) -> String {
        q.to_owned()
    }
    async fn join2(&mut self, a: String, b: String) -> Result<[Lane; 2]> {
        if !self.allowed {
            return Err(Error::Denied);
        }
        self.credits = self.credits.checked_sub(2).ok_or(Error::Limit)?;
        let group = self.completed.len() / 2;
        let mut join = Join {
            group,
            slots: [None, None],
        };
        let mut tasks = JoinSet::new();
        let (release, wait) = oneshot::channel();
        // Force lane 1 to finish first without depending on wall time.
        for (lane, (query, gate)) in [(a, Some(wait)), (b, None)].into_iter().enumerate() {
            tasks.spawn(async move {
                if let Some(gate) = gate {
                    gate.await.unwrap();
                }
                let hit = if query == "fixture_failure" {
                    Err(Error::Failed)
                } else {
                    Ok(FILE.lines().position(|s| s.contains(&query)).map(|i| i + 1))
                };
                (lane, hit)
            });
        }
        let mut release = Some(release);
        while let Some(done) = tasks.join_next().await {
            let (lane, value) = done.map_err(|_| Error::Protocol)?;
            join.accept(group, lane, value)?;
            self.completed.push((group, lane));
            if let Some(tx) = release.take() {
                join = serde_json::from_slice(&serde_json::to_vec(&join).unwrap()).unwrap();
                tx.send(()).unwrap();
            }
        }
        join.finish()
    }
}

async fn reference(kaji: &mut Host) -> Result<Output> {
    include!("../collection-guest.rs")
}

async fn execute(source: &str, kaji: &mut Host) -> Result<Output> {
    let plan = compile(source)?;
    let mut out = kaji.collector(plan.cap)?;
    for [a, b] in plan.pairs {
        let results = kaji.join2(a, b).await?;
        for result in results {
            match result? {
                Some(hit) => out.push(hit)?,
                None if plan.break_on_miss => break,
                None => continue,
            }
        }
    }
    Ok(out)
}

fn run(source: &str, host: &mut Host) -> Result<Output> {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(execute(source, host))
}

#[test]
fn matches_compiled_block_despite_reverse_completion() {
    let mut host = Host::default();
    let actual = run(SOURCE, &mut host).unwrap();
    let expected = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(reference(&mut Host::default()))
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(host.completed, [(0, 1), (0, 0), (1, 1), (1, 0)]);
    let names: Vec<_> = actual
        .lines
        .iter()
        .map(|n| FILE.lines().nth(n - 1).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "fn shows_usage_by_default() {",
            "fn reports_runtime_version() {",
            "fn rejects_extra_arguments() {"
        ]
    );
}

#[test]
fn reject_missing_duplicate_guarded_or_unsafe_arms_before_effects() {
    for bad in [
        SOURCE.replace("Ok(None) => continue,", ""),
        SOURCE.replace(
            "Ok(None) => continue,",
            "Ok(None) => continue, Ok(None) => break,",
        ),
        SOURCE.replace("Ok(None)", "Ok(None) if true"),
        SOURCE.replace("out.push(hit)?", "out.push(hit)"),
        SOURCE.replace("kaji.lookup(right)", "kaji.write(right)"),
        SOURCE.replace("in results", "in out"),
    ] {
        let mut h = Host::default();
        assert_eq!(run(&bad, &mut h), Err(Error::Invalid));
        assert!(h.completed.is_empty());
    }
}

#[test]
fn break_only_exits_inner_loop() {
    let altered = SOURCE
        .replace("shows_usage_by_default", "no_such_case")
        .replace("missing_case", "reports_runtime_version")
        .replace("continue", "break");
    let mut h = Host::default();
    assert_eq!(run(&altered, &mut h).unwrap().lines.len(), 2);
    assert_eq!(h.completed.len(), 4);
}

#[test]
fn failure_settles_sibling_and_skips_later_groups() {
    let mut h = Host::default();
    assert_eq!(
        run(
            &SOURCE.replace("shows_usage_by_default", "fixture_failure"),
            &mut h
        ),
        Err(Error::Failed)
    );
    assert_eq!(h.completed, [(0, 1), (0, 0)]);
}

#[test]
fn capacity_error_never_silently_truncates() {
    let mut h = Host::default();
    assert_eq!(
        run(&SOURCE.replace("collector(4)", "collector(1)"), &mut h),
        Err(Error::Limit)
    );
    assert_eq!(h.completed.len(), 2);
}

#[test]
fn admission_requires_both_credits_and_authority() {
    let mut h = Host {
        credits: 1,
        ..Host::default()
    };
    assert_eq!(run(SOURCE, &mut h), Err(Error::Limit));
    assert_eq!(h.credits, 1);
    h.allowed = false;
    assert_eq!(run(SOURCE, &mut h), Err(Error::Denied));
    assert!(h.completed.is_empty());
}

#[test]
fn partial_join_rejects_late_and_duplicate_receipts() {
    let mut j = Join {
        group: 3,
        slots: [None, None],
    };
    j.accept(3, 1, Ok(None)).unwrap();
    assert!(j.accept(2, 0, Ok(Some(1))).is_err());
    assert!(j.accept(3, 1, Ok(Some(1))).is_err());
    assert!(j.finish().is_err());
}

#[test]
fn later_group_cannot_partially_consume_credits() {
    let mut h = Host {
        credits: 3,
        ..Host::default()
    };
    assert_eq!(run(SOURCE, &mut h), Err(Error::Limit));
    assert_eq!(h.credits, 1);
    assert_eq!(h.completed, [(0, 1), (0, 0)]);
}

#[test]
fn all_misses_return_an_empty_success() {
    let mut h = Host::default();
    let empty = SOURCE
        .replace("shows_usage_by_default", "absent_a")
        .replace("reports_runtime_version", "absent_b")
        .replace("rejects_extra_arguments", "absent_c");
    assert!(run(&empty, &mut h).unwrap().lines.is_empty());
    assert_eq!(h.completed.len(), 4);
}
