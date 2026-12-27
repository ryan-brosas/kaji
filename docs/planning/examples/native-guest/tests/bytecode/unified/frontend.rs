//! Recursive source lowering for the trusted VM fixtures.
use super::*;
use std::ops::Range;
use syn::spanned::Spanned;
#[path = "diagnostics.rs"]
mod diagnostics;
use diagnostics::{Diagnostic, inspect};
use std::collections::BTreeMap;
use syn::{Block, Expr, Lit, Pat, Stmt, visit::Visit};

struct Check(bool);
impl<'a> Visit<'a> for Check {
    fn visit_attribute(&mut self, _: &syn::Attribute) {
        self.0 = false
    }
    fn visit_expr_method_call(&mut self, c: &'a syn::ExprMethodCall) {
        self.0 &= c.turbofish.is_none();
        syn::visit::visit_expr_method_call(self, c);
    }
}
fn name(e: &Expr) -> Result<String> {
    if let Expr::Path(p) = e
        && p.qself.is_none()
        && let Some(id) = p.path.get_ident()
    {
        return Ok(id.to_string());
    }
    Err("expected name")
}
fn binding(p: &Pat) -> Result<(String, bool)> {
    if let Pat::Ident(i) = p
        && i.by_ref.is_none()
        && i.subpat.is_none()
        && i.ident != "kaji"
    {
        return Ok((i.ident.to_string(), i.mutability.is_some()));
    }
    Err("expected binding")
}
fn plain(p: &Pat) -> Result<String> {
    let (id, m) = binding(p)?;
    if m {
        return Err("unexpected mut");
    }
    Ok(id)
}
fn unary<'a>(e: &'a Expr, id: &str) -> Result<&'a Expr> {
    if let Expr::Call(c) = e
        && name(&c.func)? == id
        && c.args.len() == 1
    {
        return Ok(&c.args[0]);
    }
    Err("constructor")
}
fn number(e: &Expr) -> Result<u8> {
    if let Expr::Lit(l) = e
        && let Lit::Int(i) = &l.lit
        && i.suffix().is_empty()
    {
        return i.base10_parse().map_err(|_| "integer");
    }
    Err("number")
}
fn string(e: &Expr) -> Result<String> {
    if let Expr::Lit(l) = e
        && let Lit::Str(s) = &l.lit
        && s.suffix().is_empty()
        && !s.value().is_empty()
        && s.value().len() <= 128
    {
        return Ok(s.value());
    }
    Err("query")
}

#[derive(Clone, Copy)]
enum Local {
    Reg(R, bool),
    Field(R, usize),
}
struct Loop {
    continues: Vec<usize>,
    breaks: Vec<usize>,
}
struct Builder {
    origin: Range<usize>,
    origins: Vec<Range<usize>>,
    problem: Option<Diagnostic>,
    p: Plan,
    names: BTreeMap<String, Local>,
    loops: Vec<Option<Loop>>,
}
pub(super) fn compile(src: &str) -> Result<Verified> {
    inspect(src).map(|m| m.program).map_err(|d| d.code)
}
impl Builder {
    fn lower(&mut self, block: &Block) -> Result<()> {
        let Some((Stmt::Expr(t, None), rest)) = block.stmts.split_last() else {
            return Err("missing result");
        };
        self.stmts(rest)?;
        let r = self.value(unary(t, "Ok")?)?;
        self.p.output = self.kind(r);
        if !matches!(self.p.output, Page | Out) {
            return Err("output");
        }
        self.origin = t.span().byte_range();
        self.emit(Op::Return(r))?;
        Ok(())
    }
    fn kind(&self, r: R) -> Kind {
        self.p.types[r as usize]
    }
    fn reg(&mut self, k: Kind) -> Result<R> {
        let r = self.p.types.len();
        if r >= 32 {
            return Err("register limit");
        }
        self.p.types.push(k);
        Ok(r as R)
    }
    fn here(&self) -> u8 {
        self.p.code.len() as u8
    }
    fn emit(&mut self, op: Op) -> Result<usize> {
        let pc = self.p.code.len();
        if pc >= 128 {
            return Err("code limit");
        }
        self.origins.push(self.origin.clone());
        self.p.code.push(op);
        Ok(pc)
    }
    fn patch(&mut self, pc: usize) {
        let dst = self.here();
        match &mut self.p.code[pc] {
            Op::Choose(_, t)
            | Op::Jump(t)
            | Op::PairAt(_, t)
            | Op::Next(_, _, t)
            | Op::Match(_, _, t) => *t = dst,
            _ => unreachable!(),
        }
    }
    fn local(&self, e: &Expr) -> Result<Local> {
        self.names.get(&name(e)?).copied().ok_or("unbound")
    }
    fn lookup(&self, e: &Expr, index: usize) -> Result<R> {
        if let Expr::MethodCall(c) = e
            && name(&c.receiver)? == "kaji"
            && c.method == "lookup"
            && c.args.len() == 1
            && let Local::Field(r, i) = self.local(&c.args[0])?
            && i == index
        {
            return Ok(r);
        }
        Err("pair projection")
    }
    fn tool(&mut self, e: &Expr) -> Result<R> {
        let (call, wait) = match e {
            Expr::Await(a) => (a.base.as_ref(), true),
            _ => (e, false),
        };
        let Expr::MethodCall(c) = call else {
            return Err("tool");
        };
        if name(&c.receiver)? != "kaji" {
            return Err("receiver");
        }
        if !wait && c.args.len() == 1 && (c.method == "read" || c.method == "exists") {
            self.problem = Some(Diagnostic::missing_await(c));
            return Err("missing await");
        }
        let (k, n) = match (c.method.to_string().as_str(), wait, c.args.len()) {
            ("read", true, 1) => (Page, number(&c.args[0])?),
            ("exists", true, 1) => {
                let i = self.p.pool.len().try_into().map_err(|_| "constant limit")?;
                self.p.pool.push(string(&c.args[0])?);
                (Bool, i)
            }
            ("collector", false, 1) => (Out, number(&c.args[0])?),
            ("join2", true, 2) => {
                let pair = self.lookup(&c.args[0], 0)?;
                if pair != self.lookup(&c.args[1], 1)? {
                    return Err("different pairs");
                }
                (Lanes, pair)
            }
            _ => return Err("signature"),
        };
        let d = self.reg(k)?;
        self.emit(match k {
            Out => Op::New(d, n),
            Lanes => Op::Join(d, n),
            _ => Op::Call(d, n),
        })?;
        Ok(d)
    }
    fn value(&mut self, e: &Expr) -> Result<R> {
        let parent = std::mem::replace(&mut self.origin, e.span().byte_range());
        let result = self.value_inner(e)?;
        self.origin = parent;
        Ok(result)
    }
    fn value_inner(&mut self, e: &Expr) -> Result<R> {
        match e {
            Expr::Paren(x) => self.value(&x.expr),
            Expr::Path(_) => {
                let Local::Reg(s, _) = self.local(e)? else {
                    return Err("projection");
                };
                let d = self.reg(self.kind(s))?;
                self.emit(Op::Assign(d, s))?;
                Ok(d)
            }
            Expr::Try(x) => self.tool(&x.expr),
            Expr::Block(x) if x.label.is_none() => self.tail(&x.block),
            Expr::If(x) => {
                let c = self.value(&x.cond)?;
                let test = self.emit(Op::Choose(c, 0))?;
                let a = self.tail(&x.then_branch)?;
                let dst = self.reg(self.kind(a))?;
                self.emit(Op::Assign(dst, a))?;
                let skip = self.emit(Op::Jump(0))?;
                self.patch(test);
                let other = &x.else_branch.as_ref().ok_or("missing else")?.1;
                let b = self.value(other)?;
                if self.kind(a) != self.kind(b) {
                    self.problem = Some(Diagnostic::branches(
                        &x.then_branch,
                        other,
                        self.kind(a),
                        self.kind(b),
                    ));
                    return Err("branch mismatch");
                }
                self.emit(Op::Assign(dst, b))?;
                self.patch(skip);
                Ok(dst)
            }
            _ => Err("value"),
        }
    }
    fn tail(&mut self, b: &Block) -> Result<R> {
        let Some((Stmt::Expr(e, None), rest)) = b.stmts.split_last() else {
            return Err("block tail");
        };
        let saved = self.names.clone();
        self.stmts(rest)?;
        let r = self.value(e)?;
        self.names = saved;
        Ok(r)
    }
    fn scoped(&mut self, b: &Block) -> Result<()> {
        let saved = self.names.clone();
        self.stmts(&b.stmts)?;
        self.names = saved;
        Ok(())
    }
    fn stmts(&mut self, ss: &[Stmt]) -> Result<()> {
        for s in ss {
            match s {
                Stmt::Local(l) => {
                    let (id, m) = binding(&l.pat)?;
                    let init = l.init.as_ref().ok_or("initializer")?;
                    if init.diverge.is_some() {
                        return Err("let else");
                    }
                    let r = self.value(&init.expr)?;
                    self.names.insert(id, Local::Reg(r, m));
                }
                Stmt::Expr(e, semi)
                    if semi.is_some()
                        || matches!(
                            e,
                            Expr::If(_) | Expr::Match(_) | Expr::ForLoop(_) | Expr::Block(_)
                        ) =>
                {
                    self.effect(e)?
                }
                _ => return Err("statement"),
            }
        }
        Ok(())
    }
    fn effect(&mut self, e: &Expr) -> Result<()> {
        let parent = std::mem::replace(&mut self.origin, e.span().byte_range());
        self.effect_inner(e)?;
        self.origin = parent;
        Ok(())
    }
    fn effect_inner(&mut self, e: &Expr) -> Result<()> {
        match e {
            Expr::Block(b) if b.label.is_none() => self.scoped(&b.block),
            Expr::If(x) => {
                let c = self.value(&x.cond)?;
                let test = self.emit(Op::Choose(c, 0))?;
                self.scoped(&x.then_branch)?;
                if let Some((_, other)) = &x.else_branch {
                    let skip = self.emit(Op::Jump(0))?;
                    self.patch(test);
                    self.effect(other)?;
                    self.patch(skip)
                } else {
                    self.patch(test)
                }
                Ok(())
            }
            Expr::ForLoop(f) if f.label.is_none() => self.iterate(f),
            Expr::Match(m) => self.dispatch(m),
            Expr::Try(t) => {
                let Expr::MethodCall(c) = t.expr.as_ref() else {
                    return Err("push");
                };
                if c.method != "push" || c.args.len() != 1 {
                    return Err("push");
                }
                let Local::Reg(out, true) = self.local(&c.receiver)? else {
                    return Err("mutable collector");
                };
                let h = self.value(&c.args[0])?;
                self.emit(Op::Push(out, h))?;
                Ok(())
            }
            _ => Err("effect"),
        }
    }
    fn iterate(&mut self, f: &syn::ExprForLoop) -> Result<()> {
        let saved = self.names.clone();
        let start = self.p.types.len();
        let (head, exit, lanes) = if let Expr::Array(a) = f.expr.as_ref() {
            let Pat::Tuple(t) = f.pat.as_ref() else {
                return Err("pair");
            };
            if t.elems.len() != 2 || a.elems.is_empty() || a.elems.len() > 4 {
                return Err("pair bounds");
            }
            let r = self.reg(Pair)?;
            let first = self.p.pool.len();
            for row in &a.elems {
                let Expr::Tuple(q) = row else {
                    return Err("row");
                };
                if q.elems.len() != 2 {
                    return Err("width");
                }
                for e in &q.elems {
                    self.p.pool.push(string(e)?)
                }
            }
            self.p.ranges.insert(r, (first, self.p.pool.len()));
            let left = plain(&t.elems[0])?;
            let right = plain(&t.elems[1])?;
            if left == right {
                return Err("duplicate");
            }
            self.names.insert(left, Local::Field(r, 0));
            self.names.insert(right, Local::Field(r, 1));
            (self.here(), self.emit(Op::PairAt(r, 0))?, None)
        } else {
            let s = self.value(&f.expr)?;
            let d = self.reg(Item)?;
            self.names.insert(plain(&f.pat)?, Local::Reg(d, false));
            (self.here(), self.emit(Op::Next(d, s, 0))?, Some(s))
        };
        self.loops.push(lanes.map(|_| Loop {
            continues: vec![],
            breaks: vec![],
        }));
        self.stmts(&f.body.stmts)?;
        let ctx = self.loops.pop().unwrap();
        if let Some(ctx) = &ctx {
            for &pc in &ctx.continues {
                self.patch(pc)
            }
        }
        for i in start..self.p.types.len() {
            if self.p.types[i] == Bool {
                self.emit(Op::ClearBool(i as R))?;
            }
        }
        self.emit(Op::Jump(head))?;
        self.patch(exit);
        if let Some(ctx) = ctx {
            for pc in ctx.breaks {
                self.patch(pc)
            }
        }
        if let Some(s) = lanes {
            self.emit(Op::Drop(s))?;
        }
        self.names = saved;
        Ok(())
    }
    fn dispatch(&mut self, m: &syn::ExprMatch) -> Result<()> {
        let mut hit = None;
        let mut stop = None;
        let mut error = false;
        for arm in &m.arms {
            if arm.guard.is_some() {
                return Err("guard");
            }
            let (tag, p) = variant(&arm.pat)?;
            match tag.as_str() {
                "Err" if !error => {
                    let Expr::Return(r) = arm.body.as_ref() else {
                        return Err("propagate");
                    };
                    if name(unary(r.expr.as_deref().ok_or("error")?, "Err")?)? != plain(p)? {
                        return Err("wrong error");
                    }
                    error = true
                }
                "Ok" if matches!(p,Pat::Path(x) if x.qself.is_none()&&x.path.is_ident("None"))
                    || matches!(p,Pat::Ident(i) if i.ident=="None"&&i.by_ref.is_none()&&i.mutability.is_none()&&i.subpat.is_none()) =>
                {
                    if stop.is_some() {
                        return Err("duplicate miss");
                    }
                    stop = Some(match arm.body.as_ref() {
                        Expr::Break(b) if b.label.is_none() && b.expr.is_none() => true,
                        Expr::Continue(c) if c.label.is_none() => false,
                        _ => return Err("miss"),
                    })
                }
                "Ok" if hit.is_none() => {
                    let (tag, id) = variant(p)?;
                    if tag != "Some" {
                        return Err("hit");
                    }
                    hit = Some((plain(id)?, arm.body.as_ref()))
                }
                _ => return Err("arm"),
            }
        }
        let (Some((id, body)), Some(stop), true) = (hit, stop, error) else {
            return Err("coverage");
        };
        let s = self.value(&m.expr)?;
        let d = self.reg(Hit)?;
        let pc = self.emit(Op::Match(d, s, 0))?;
        let ctx = self
            .loops
            .last_mut()
            .and_then(Option::as_mut)
            .ok_or("lane loop")?;
        if stop {
            ctx.breaks.push(pc)
        } else {
            ctx.continues.push(pc)
        }
        let saved = self.names.clone();
        self.names.insert(id, Local::Reg(d, false));
        self.effect(body)?;
        self.names = saved;
        Ok(())
    }
}
fn variant(p: &Pat) -> Result<(String, &Pat)> {
    if let Pat::TupleStruct(t) = p
        && t.qself.is_none()
        && let Some(id) = t.path.get_ident()
        && t.elems.len() == 1
    {
        return Ok((id.to_string(), &t.elems[0]));
    }
    Err("variant")
}

#[cfg(test)]
fn run(src: &str) -> V {
    let v = compile(src).unwrap();
    let mut db = open(Path::new(":memory:"), &v);
    finish(&mut db, &v).0
}
#[test]
fn parity() {
    for (src, p) in [
        (SOURCE, branch(SOURCE).unwrap()),
        (LOOP, collection::plan(LOOP).unwrap()),
    ] {
        let v = verify(assemble(p)).unwrap();
        let mut db = open(Path::new(":memory:"), &v);
        assert_eq!(run(src), finish(&mut db, &v).0);
    }
}
#[test]
fn nested_values_and_shadowing() {
    let src = r#"{let x=kaji.read(1).await?;
 let y=if kaji.exists("absent_xyz").await? {x} else if kaji.exists("fn ").await? {
 let x={kaji.read(2).await?}; x
 } else {x}; Ok(y)}"#;
    assert_eq!(run(src), V::Text(FILE.lines().nth(1).unwrap().into()));
}
#[test]
fn mixed_source() {
    let src = r#"{
 let mut hits=kaji.collector(4)?;
 let enabled=kaji.exists("fn ").await?;
 if enabled {
 for (a,b) in [("missing","reports_runtime_version")] {
 for row in kaji.join2(kaji.lookup(a),kaji.lookup(b)).await? {
 match row {
 Err(e)=>return Err(e),
 Ok(None)=>continue,
 Ok(Some(n))=>{let k=n; hits.push(k)?;}
 }
 }
 }
 }
 Ok(hits)
 }"#;
    let V::List(_, xs) = run(src) else { panic!() };
    assert_eq!(xs.len(), 1);
    for other in [
        src.replace("continue", "break"),
        src.replace("fn ", "never_present"),
    ] {
        assert_eq!(run(&other), V::List(4, vec![]))
    }
}
#[test]
fn reject_before_host() {
    for src in [
        SOURCE.replace("Ok(page)", "Ok(fallback)"),
        SOURCE.replace("if found", "if fallback"),
        SOURCE.replace("fallback\n", "found\n"),
        SOURCE.replace("Ok(page)", "Ok(hidden)"),
        LOOP.replace("mut out", "out"),
        LOOP.replace("lookup(right)", "lookup(left)"),
        LOOP.replace("Ok(None) => continue,", ""),
        LOOP.replace("Err(error),", "Err(other),"),
        LOOP.replace("out.push(hit)?", "{out.push(hit)?;out.push(hit)?;}"),
        LOOP.replace("let mut", "#[cfg(test)] let mut"),
        LOOP.replace("collector(4)", "collector(9)"),
    ] {
        assert!(compile(&src).is_err(), "{src}")
    }
}
#[test]
fn independent_ranges_and_iteration_locals() {
    let src = LOOP.replace(
        "match result",
        r#"let guard = kaji.exists("fn ").await?; match result"#,
    );
    assert_eq!(run(&src), run(LOOP));
    let body = LOOP
        .split_once("collector(4)?;")
        .unwrap()
        .1
        .split_once("Ok(out)")
        .unwrap()
        .0;
    let other = body
        .replace("reports_runtime_version", "absent")
        .replace("rejects_extra_arguments", "absent");
    let both = format!("{{ let mut out=kaji.collector(4)?; {body} {other} Ok(out) }}");
    let V::List(_, xs) = run(&both) else { panic!() };
    assert_eq!(xs.len(), 4);
}
