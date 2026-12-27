//! Restricted grammar experiment. Only the reviewed example is compiled by rustc.
#[path = "collections/loop_vm.rs"]
mod loop_vm;
use serde::{Deserialize, Serialize};
use syn::{Block, Expr, Lit, Stmt};
use tokio::{sync::oneshot, task::JoinSet};

const SOURCE: &str = include_str!("../collection-guest.rs");
const FILE: &str = include_str!("../../../../../tests/cli.rs");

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

struct Plan {
    cap: usize,
    pairs: Vec<[String; 2]>,
    break_on_miss: bool,
}

// Match a closed AST skeleton after extracting the variable parts. This deliberately
// accepts only the named locals and statement shapes in the published fixture.
fn compile(source: &str) -> Result<Plan> {
    if source.len() > 2048 {
        return Err(Error::Limit);
    }
    let mut tree = syn::parse_str::<Block>(source).map_err(|_| Error::Invalid)?;
    let [Stmt::Local(out), Stmt::Expr(Expr::ForLoop(outer), None), _] = tree.stmts.as_mut_slice()
    else {
        return Err(Error::Invalid);
    };
    let Expr::Try(init) = out.init.as_mut().ok_or(Error::Invalid)?.expr.as_mut() else {
        return Err(Error::Invalid);
    };
    let Expr::MethodCall(call) = init.expr.as_mut() else {
        return Err(Error::Invalid);
    };
    let Some(Expr::Lit(size)) = call.args.first_mut() else {
        return Err(Error::Invalid);
    };
    let Lit::Int(n) = &size.lit else {
        return Err(Error::Invalid);
    };
    let cap = n.base10_parse::<usize>().map_err(|_| Error::Invalid)?;
    if !n.suffix().is_empty() || !(1..=8).contains(&cap) {
        return Err(Error::Limit);
    }
    size.lit = syn::parse_str("4").unwrap();
    let Expr::Array(array) = outer.expr.as_ref() else {
        return Err(Error::Invalid);
    };
    if !array.attrs.is_empty() || array.elems.is_empty() || array.elems.len() > 4 {
        return Err(Error::Limit);
    }
    let mut pairs = vec![];
    for pair in &array.elems {
        let Expr::Tuple(row) = pair else {
            return Err(Error::Invalid);
        };
        if !row.attrs.is_empty() || row.elems.len() != 2 {
            return Err(Error::Invalid);
        }
        let query = |e: &Expr| -> Result<String> {
            let Expr::Lit(lit) = e else {
                return Err(Error::Invalid);
            };
            let Lit::Str(s) = &lit.lit else {
                return Err(Error::Invalid);
            };
            if !lit.attrs.is_empty()
                || !s.suffix().is_empty()
                || !(1..=64).contains(&s.value().len())
            {
                return Err(Error::Invalid);
            }
            Ok(s.value())
        };
        pairs.push([query(&row.elems[0])?, query(&row.elems[1])?]);
    }
    outer.expr = syn::parse_str("[]").unwrap();
    let [_, Stmt::Expr(Expr::ForLoop(inner), None)] = outer.body.stmts.as_mut_slice() else {
        return Err(Error::Invalid);
    };
    let [Stmt::Expr(Expr::Match(branch), None)] = inner.body.stmts.as_mut_slice() else {
        return Err(Error::Invalid);
    };
    let mut seen = [false; 3];
    let mut break_on_miss = false;
    for arm in &branch.arms {
        if arm.guard.is_some() || !arm.attrs.is_empty() {
            return Err(Error::Invalid);
        }
        let tag = |p: &str| syn::parse::Parser::parse_str(syn::Pat::parse_single, p).unwrap();
        let action = |s: &str| syn::parse_str::<Expr>(s).unwrap();
        let slot = if arm.pat == tag("Ok(Some(hit))") && *arm.body == action("out.push(hit)?") {
            0
        } else if arm.pat == tag("Ok(None)")
            && (*arm.body == action("continue") || *arm.body == action("break"))
        {
            break_on_miss = *arm.body == action("break");
            1
        } else if arm.pat == tag("Err(error)") && *arm.body == action("return Err(error)") {
            2
        } else {
            return Err(Error::Invalid);
        };
        if std::mem::replace(&mut seen[slot], true) {
            return Err(Error::Invalid);
        }
    }
    if !seen.into_iter().all(|v| v) {
        return Err(Error::Invalid);
    }
    branch.arms.clear();
    let skeleton = syn::parse_str::<Block>(
        r#"{
        let mut out = kaji.collector(4)?;
        for (left,right) in [] {
            let results = kaji.join2(kaji.lookup(left), kaji.lookup(right)).await?;
            for result in results { match result {} }
        }
        Ok(out)
    }"#,
    )
    .unwrap();
    if tree != skeleton {
        return Err(Error::Invalid);
    }
    Ok(Plan {
        cap,
        pairs,
        break_on_miss,
    })
}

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
