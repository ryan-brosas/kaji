//! Trusted offline experiment. No dynamic Rust compilation, live I/O or process isolation.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use syn::{Expr, ExprLit, Lit, Pat, Stmt};
use tokio::sync::oneshot;

const SOURCE: &str = include_str!("../async-guest.rs");
const FILE: &str = include_str!("../../../../../apps/cli/tests/cli.rs");
type Result<T> = std::result::Result<T, &'static str>;
type Page = Vec<String>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ty {
    Line,
    Page,
}
enum Op {
    Grep(String),
    Read(usize, usize),
}
struct Plan {
    source: String,
    ops: Vec<Op>,
    output: [usize; 2],
}

fn name(expr: &Expr) -> Result<String> {
    let Expr::Path(p) = expr else {
        return Err("expected local");
    };
    if !p.attrs.is_empty() || p.qself.is_some() {
        return Err("qualified name");
    }
    p.path
        .get_ident()
        .map(ToString::to_string)
        .ok_or("expected identifier")
}

fn compile(source: &str) -> Result<Plan> {
    if source.len() > 2048 {
        return Err("source limit");
    }
    let block = syn::parse_str::<syn::Block>(source).map_err(|_| "syntax")?;
    let Some((Stmt::Expr(Expr::Call(ret), None), bindings)) = block.stmts.split_last() else {
        return Err("missing result");
    };
    if bindings.len() > 8 {
        return Err("call limit");
    }
    let mut locals = BTreeMap::<String, (usize, Ty)>::new();
    let lookup = |env: &BTreeMap<String, (usize, Ty)>, e: &Expr, want: Ty| {
        let &(reg, ty) = env.get(&name(e)?).ok_or("unbound name")?;
        if ty != want {
            return Err("wrong register type");
        }
        Ok(reg)
    };
    let mut ops = vec![];
    for stmt in bindings {
        let Stmt::Local(local) = stmt else {
            return Err("expected let");
        };
        let Pat::Ident(id) = &local.pat else {
            return Err("expected local");
        };
        let init = local.init.as_ref().ok_or("missing initializer")?;
        let Expr::Try(t) = init.expr.as_ref() else {
            return Err("expected ?");
        };
        let Expr::Await(a) = t.expr.as_ref() else {
            return Err("expected await");
        };
        let Expr::MethodCall(m) = a.base.as_ref() else {
            return Err("expected method");
        };
        let key = id.ident.to_string();
        if !local.attrs.is_empty()
            || !id.attrs.is_empty()
            || id.by_ref.is_some()
            || id.mutability.is_some()
            || id.subpat.is_some()
            || init.diverge.is_some()
            || !t.attrs.is_empty()
            || !a.attrs.is_empty()
            || !m.attrs.is_empty()
            || m.turbofish.is_some()
            || name(&m.receiver)? != "kaji"
            || matches!(key.as_str(), "kaji" | "Ok")
            || key.starts_with("r#")
            || locals.contains_key(&key)
        {
            return Err("unsupported binding");
        }
        let (op, ty) = match (m.method.to_string().as_str(), m.args.len()) {
            ("grep", 1) => {
                let Expr::Lit(ExprLit {
                    attrs,
                    lit: Lit::Str(s),
                    ..
                }) = &m.args[0]
                else {
                    return Err("expected string");
                };
                if !attrs.is_empty()
                    || !s.suffix().is_empty()
                    || !(1..=128).contains(&s.value().len())
                {
                    return Err("invalid query");
                }
                (Op::Grep(s.value()), Ty::Line)
            }
            ("read", 2) => {
                let line = lookup(&locals, &m.args[0], Ty::Line)?;
                let Expr::Lit(ExprLit {
                    attrs,
                    lit: Lit::Int(n),
                    ..
                }) = &m.args[1]
                else {
                    return Err("expected integer");
                };
                let limit = n.base10_parse::<usize>().map_err(|_| "invalid limit")?;
                if !attrs.is_empty()
                    || !matches!(n.suffix(), "" | "usize")
                    || !(1..=8).contains(&limit)
                {
                    return Err("invalid limit");
                }
                (Op::Read(line, limit), Ty::Page)
            }
            _ => return Err("unknown signature"),
        };
        locals.insert(key, (ops.len(), ty));
        ops.push(op);
    }
    if !ret.attrs.is_empty() || name(&ret.func)? != "Ok" || ret.args.len() != 1 {
        return Err("expected Ok");
    }
    let Expr::Tuple(pair) = &ret.args[0] else {
        return Err("expected pair");
    };
    if !pair.attrs.is_empty() || pair.elems.len() != 2 {
        return Err("expected pair");
    }
    let output = [
        lookup(&locals, &pair.elems[0], Ty::Page)?,
        lookup(&locals, &pair.elems[1], Ty::Page)?,
    ];
    if output[0] == output[1] {
        return Err("page already moved");
    }
    Ok(Plan {
        source: source.into(),
        ops,
        output,
    })
}

struct Sdk;
impl Sdk {
    async fn grep(&self, query: &str) -> Result<usize> {
        tokio::task::yield_now().await;
        FILE.lines()
            .position(|s| s.contains(query))
            .map(|i| i + 1)
            .ok_or("no match")
    }
    async fn read(&self, line: usize, limit: usize) -> Result<Page> {
        tokio::task::yield_now().await;
        Ok(FILE
            .lines()
            .skip(line - 1)
            .take(limit)
            .map(str::to_owned)
            .collect())
    }
}
async fn reference(kaji: Sdk) -> Result<(Page, Page)> {
    include!("../async-guest.rs")
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
enum Value {
    Line(usize),
    Page(Page),
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
struct Ticket {
    run: u64,
    slot: usize,
}
#[derive(Serialize, Deserialize)]
struct Frame {
    run: u64,
    source: String,
    fuel: usize,
    values: Vec<Value>,
    pending: Option<Ticket>,
    stopped: bool,
    started: bool,
    failure: Option<String>,
}
impl Frame {
    fn new(plan: &Plan) -> Self {
        Self {
            run: 42,
            source: plan.source.clone(),
            fuel: 8,
            values: vec![],
            pending: None,
            stopped: false,
            started: false,
            failure: None,
        }
    }
    fn restart(&self) -> Self {
        serde_json::from_slice(&serde_json::to_vec(self).unwrap()).unwrap()
    }
    fn issue(&mut self, plan: &Plan) -> Result<Option<Ticket>> {
        if self.source != plan.source {
            return Err("plan changed");
        }
        if self.failure.is_some() {
            return Err("failed");
        }
        if self.stopped {
            return Err("stopped");
        }
        if self.pending.is_some() {
            return Err("reconcile");
        }
        let slot = self.values.len();
        if slot == plan.ops.len() {
            return Ok(None);
        }
        self.fuel = self.fuel.checked_sub(1).ok_or("fuel")?;
        let ticket = Ticket {
            run: self.run,
            slot,
        };
        self.pending = Some(ticket);
        Ok(Some(ticket))
    }
    fn settle(&mut self, plan: &Plan, ticket: Ticket, result: Result<Value>) -> Result<()> {
        if !self.started || self.source != plan.source || self.pending != Some(ticket) {
            return Err("unexpected receipt");
        }
        match result {
            Ok(value) => self.accept(plan, ticket, value),
            Err(reason) => {
                self.failure = Some(reason.into());
                self.pending = None;
                self.started = false;
                Err(reason)
            }
        }
    }
    fn accept(&mut self, plan: &Plan, ticket: Ticket, value: Value) -> Result<()> {
        if self.source != plan.source || self.pending != Some(ticket) {
            return Err("wrong receipt");
        }
        match (&plan.ops[ticket.slot], &value) {
            (Op::Grep(_), Value::Line(n)) if *n > 0 && *n <= FILE.lines().count() => (),
            (Op::Read(_, limit), Value::Page(lines)) if lines.len() <= *limit => (),
            _ => return Err("wrong result"),
        }
        self.values.push(value);
        self.pending = None;
        self.started = false;
        Ok(())
    }
}

fn dispatch(
    plan: &Plan,
    frame: &mut Frame,
    ticket: Ticket,
    allowed: bool,
) -> Result<oneshot::Receiver<Result<Value>>> {
    if !allowed
        || frame.started
        || frame.stopped
        || frame.pending != Some(ticket)
        || plan.source != frame.source
    {
        return Err("denied");
    }
    frame.started = true;
    let (tx, rx) = oneshot::channel();
    match &plan.ops[ticket.slot] {
        Op::Grep(query) => {
            let q = query.clone();
            tokio::spawn(async move {
                let _ = tx.send(Sdk.grep(&q).await.map(Value::Line));
            });
        }
        Op::Read(reg, limit) => {
            let Value::Line(line) = frame.values[*reg] else {
                return Err("corrupt frame");
            };
            let n = *limit;
            tokio::spawn(async move {
                let _ = tx.send(Sdk.read(line, n).await.map(Value::Page));
            });
        }
    }
    Ok(rx)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

#[test]
fn restart_while_each_call_is_in_flight() {
    runtime().block_on(async {
        let plan = compile(SOURCE).unwrap();
        let mut frame = Frame::new(&plan);
        let mut calls = vec![];
        while let Some(ticket) = frame.issue(&plan).unwrap() {
            let rx = dispatch(&plan, &mut frame, ticket, true).unwrap();
            calls.push(ticket.slot);
            frame = frame.restart();
            assert_eq!(frame.issue(&plan), Err("reconcile"));
            let receipt = rx.await.unwrap();
            frame.settle(&plan, ticket, receipt).unwrap();
        }
        let (a, b) = reference(Sdk).await.unwrap();
        assert_eq!(calls, [0, 1, 2, 3]);
        assert_eq!(frame.values[plan.output[0]], Value::Page(a));
        assert_eq!(frame.values[plan.output[1]], Value::Page(b));
        assert_eq!(frame.fuel, 4);
    });
}

#[test]
fn reject_bad_programs_before_dispatch() {
    for bad in [
        SOURCE.replace("read(check", "read(body"),
        SOURCE.replace("check, 1", "missing, 1"),
        SOURCE.replace(".await?", "?"),
        SOURCE.replace("await?", "await"),
        SOURCE.replace("Ok((body, assertion))", "Ok((body, body))"),
        SOURCE.replace("check, 1", "check, 0"),
        SOURCE.replace("let body", "let mut body"),
        SOURCE.replace("let body", "#[allow(unused)] let body"),
        SOURCE.replace("kaji.read", "other.read"),
        SOURCE.replace("check, 1", "check, size!()"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
}

#[test]
fn reject_stale_duplicate_and_mistyped_receipts() {
    let p = compile(SOURCE).unwrap();
    let mut f = Frame::new(&p);
    let t = f.issue(&p).unwrap().unwrap();
    assert!(
        f.accept(&p, Ticket { run: 9, ..t }, Value::Line(1))
            .is_err()
    );
    assert!(f.accept(&p, t, Value::Page(vec![])).is_err());
    f.accept(&p, t, Value::Line(1)).unwrap();
    assert!(f.accept(&p, t, Value::Line(1)).is_err());
    assert_eq!(f.values.len(), 1);
}

#[test]
fn stop_settles_prior_work_and_blocks_new_admission() {
    let p = compile(SOURCE).unwrap();
    let mut f = Frame::new(&p);
    let t = f.issue(&p).unwrap().unwrap();
    f.stopped = true;
    f.accept(&p, t, Value::Line(1)).unwrap();
    assert_eq!(f.restart().issue(&p), Err("stopped"));
}

#[test]
fn restored_frame_keeps_budget_and_plan_identity() {
    let p = compile(SOURCE).unwrap();
    let mut f = Frame::new(&p);
    f.fuel = 0;
    assert_eq!(f.restart().issue(&p), Err("fuel"));
    let changed = compile(&SOURCE.replace("start, 3", "start, 4")).unwrap();
    assert_eq!(f.restart().issue(&changed), Err("plan changed"));
}

#[test]
fn revoked_grant_blocks_dispatch() {
    let p = compile(SOURCE).unwrap();
    let mut f = Frame::new(&p);
    let t = f.issue(&p).unwrap().unwrap();
    assert!(dispatch(&p, &mut f, t, false).is_err());
}

#[test]
fn pending_ticket_cannot_dispatch_twice() {
    runtime().block_on(async {
        let p = compile(SOURCE).unwrap();
        let mut f = Frame::new(&p);
        let t = f.issue(&p).unwrap().unwrap();
        let rx = dispatch(&p, &mut f, t, true).unwrap();
        f = f.restart();
        assert!(dispatch(&p, &mut f, t, true).is_err());
        f.settle(&p, t, rx.await.unwrap()).unwrap();
    });
}

#[test]
fn question_mark_ends_program_on_failed_search() {
    runtime().block_on(async {
        let p = compile(&SOURCE.replace("fn rejects_extra_arguments", "absent fixture")).unwrap();
        let mut f = Frame::new(&p);
        let t = f.issue(&p).unwrap().unwrap();
        let rx = dispatch(&p, &mut f, t, true).unwrap();
        assert_eq!(f.settle(&p, t, rx.await.unwrap()), Err("no match"));
        assert_eq!(f.restart().issue(&p), Err("failed"));
        assert!(f.values.is_empty());
    });
}
