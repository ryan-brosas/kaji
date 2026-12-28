use super::*;
use ir::{Literal, Transform};

#[derive(PartialEq)]
pub(super) enum Selection {
    Take,
    Copy,
    Borrow,
}

enum Adapter<'a> {
    Window(Transform),
    Callback {
        filter: bool,
        closure: &'a syn::ExprClosure,
    },
}

impl Builder<'_> {
    pub(super) fn patch(&mut self, pc: usize) {
        let target = self.code.len();
        match &mut self.code[pc] {
            Op::Jump(t)
            | Op::Unless(_, t)
            | Op::Next(_, _, t)
            | Op::FoldNext { exit: t, .. }
            | Op::Test(_, _, _, t) => *t = target,
            _ => unreachable!("only branch fixups are recorded"),
        }
    }

    // The merge register is an explicit edge argument. A diverging arm
    // never initializes it and contributes no incoming edge.
    pub(super) fn merge(&mut self, dst: Reg, value: Reg, ends: &mut Vec<usize>) -> Result<()> {
        if self.ty(value) != &Ty::Never {
            self.types[dst] = self
                .ty(dst)
                .unify(self.ty(value))
                .ok_or_else(|| self.err("T002"))?;
            self.emit(Op::Move(dst, value));
            ends.push(self.emit(Op::Jump(0)));
        }
        Ok(())
    }

    // Only these two control-flow forms can observe a borrowed Option.
    // Keep its owner on the loan stack until both branches are checked.
    fn scrutinee(&mut self, expr: &Expr) -> Result<(Reg, bool)> {
        if let Expr::MethodCall(get) = expr
            && get.method == "get"
        {
            return Ok((self.index(get, Selection::Borrow)?, true));
        }
        Ok((self.expr(expr)?, false))
    }

    fn bind_payload(&mut self, pat: &Pat, value: Reg, shared: bool) -> Result<()> {
        if !shared {
            return self.bind(pat, value);
        }
        let Pat::Ident(p) = pat else {
            return Err(self.err("S001"));
        };
        if p.mutability.is_some() {
            return Err(self.err("S001"));
        }
        self.bind_name(p, value, Access::Shared, &mut HashSet::new())
    }

    // Success consumes the scrutinee and binds its payload. The unmatched
    // edge still owns the scrutinee and must drop it in the original scope.
    fn bind_option(&mut self, pat: &Pat, src: Reg, shared: bool) -> Result<(usize, Cost)> {
        self.profile = ir::Profile::CollectionsV1;
        self.origin = pat.span().byte_range();
        let Ty::Option(item) = self.ty(src).clone() else {
            return Err(self.err("T002"));
        };
        if item.may_hide_result() {
            return Err(self.err("T003"));
        }
        let payload = match pat {
            Pat::TupleStruct(p)
                if p.qself.is_none() && p.path.is_ident("Some") && p.elems.len() == 1 =>
            {
                Some(&p.elems[0])
            }
            Pat::Ident(p)
                if p.ident == "None"
                    && p.by_ref.is_none()
                    && p.mutability.is_none()
                    && p.subpat.is_none() =>
            {
                None
            }
            _ => return Err(self.err("S001")),
        };
        let tag = if payload.is_some() {
            Tag::Some
        } else {
            Tag::None
        };
        let skip = self.emit(Op::Test(src, vec![tag], None, 0));
        let base = self.cost;
        if let Some(binding) = payload {
            let value = self.reg(*item);
            self.emit(Op::Unwrap(value, src, Tag::Some, self.code.len()));
            self.bind_payload(binding, value, shared)?;
        } else {
            self.emit(Op::Drop(src));
        }
        Ok((skip, base))
    }

    pub(super) fn let_else(&mut self, pat: &Pat, src: Reg, otherwise: &Expr) -> Result<()> {
        let saved = self.names.clone();
        let (skip, base) = self.bind_option(pat, src, false)?;
        let done = self.emit(Op::Jump(0));
        let success = self.cost;
        self.patch(skip);
        self.cost = base;
        let bound = std::mem::replace(&mut self.names, saved);
        self.emit(Op::Drop(src));
        let exit = self.expr(otherwise)?;
        if self.ty(exit) != &Ty::Never {
            return Err(error("T002", otherwise.span().byte_range()));
        }
        self.names = bound;
        self.cost = self.cost.choice(success);
        self.patch(done);
        Ok(())
    }

    pub(super) fn conditional(&mut self, i: &syn::ExprIf) -> Result<Reg> {
        let first = self.loans.len();
        let (skip, base, unmatched) = if let Expr::Let(condition) = &*i.cond {
            let (src, shared) = self.scrutinee(&condition.expr)?;
            let saved = self.names.clone();
            let (skip, base) = self.bind_option(&condition.pat, src, shared)?;
            (skip, base, Some((src, saved)))
        } else {
            let flag = self.expr(&i.cond)?;
            if self.ty(flag) != &Ty::Bool {
                return Err(self.err("T002"));
            }
            let skip = self.emit(Op::Unless(flag, 0));
            (skip, self.cost, None)
        };
        let dst = self.reg(Ty::Never);
        let mut ends = Vec::new();
        let yes = self.block(&i.then_branch)?;
        self.merge(dst, yes, &mut ends)?;
        let a = self.cost;
        self.patch(skip);
        self.cost = base;
        if let Some((src, saved)) = unmatched {
            self.names = saved;
            self.emit(Op::Drop(src));
        }
        let no = match &i.else_branch {
            Some((_, other)) => self.expr(other)?,
            None => self.unit(),
        };
        self.merge(dst, no, &mut ends)?;
        self.loans.truncate(first);
        self.cost = self.cost.choice(a);
        for end in ends {
            self.patch(end);
        }
        Ok(dst)
    }

    // Every local and temporary allocated after the loop header is private
    // to one iteration. Drop also clears conditionally initialized owners.
    fn clean(&mut self, first: Reg) {
        for r in first..self.types.len() {
            self.emit(Op::Drop(r));
        }
    }

    pub(super) fn transfer(&mut self, exit: bool) -> Result<Reg> {
        let Some(context) = self.loops.last() else {
            return Err(self.err("S001"));
        };
        let (first, header) = (context.first, context.header);
        if exit && context.pending_results {
            return Err(self.err("T003"));
        }
        self.clean(first);
        let jump = self.emit(Op::Jump(header));
        if exit {
            let index = self.loops.len() - 1;
            self.loops[index].breaks.push(jump);
        }
        Ok(self.reg(Ty::Never))
    }

    // The iterator yields an owned item. Non-consuming lookups leave
    // only scalars or metadata in the interpreter.
    pub(super) fn index(&mut self, call: &syn::ExprMethodCall, mode: Selection) -> Result<Reg> {
        if call.args.len() != 1 || call.turbofish.is_some() {
            return Err(self.err("S001"));
        }
        let (src, item) = if mode != Selection::Take {
            let src = self
                .local_place(&call.receiver)?
                .ok_or_else(|| error("T005", call.receiver.span().byte_range()))?
                .reg;
            let (mut item, _) = self.sequence(src)?;
            if mode == Selection::Borrow {
                if item.may_hide_result() {
                    return Err(self.err("T003"));
                }
                // The index expression itself may try to move or mutate the owner.
                self.loans.push(src);
            }
            let metadata = mode == Selection::Borrow && matches!(item, Ty::Hit | Ty::Text { .. });
            if !(item.copyable() || metadata) {
                return Err(error("T011", call.method.span().byte_range()));
            }
            // Later iterations may see larger values or zero in the collector.
            if self.ty(src) == &Ty::Collector && matches!(item, Ty::Int(_)) {
                item = Ty::Length;
            }
            (src, item)
        } else {
            if !matches!(*call.receiver, Expr::MethodCall(_)) {
                return Err(self.err("S001"));
            }
            let (src, item, bound) = self.iterable(&call.receiver)?;
            if item.may_hide_result() {
                return Err(self.err("T003"));
            }
            self.cost.fuel = self
                .cost
                .fuel
                .checked_add(bound)
                .ok_or_else(|| self.err("T008"))?;
            (src, item)
        };
        let arg = &call.args[0];
        let index = if let Expr::Lit(syn::ExprLit {
            lit: Lit::Int(i), ..
        }) = arg
            && i.suffix().is_empty()
            && i.base10_digits() == "0"
        {
            // Ordinary integer literals still prove a positive request bound.
            let zero = self.reg(Ty::Length);
            self.emit(Op::Int(zero, 0));
            zero
        } else {
            self.expr(arg)?
        };
        if !matches!(self.ty(index), Ty::Int(_) | Ty::Length) {
            return Err(error("T002", arg.span().byte_range()));
        }
        let dst = self.reg(Ty::Option(item.into()));
        self.emit(match mode {
            Selection::Borrow => Op::Peek { dst, src, index },
            _ => Op::Index {
                dst,
                src,
                index,
                copy: mode == Selection::Copy,
            },
        });
        Ok(dst)
    }

    fn sequence(&self, src: Reg) -> Result<(Ty, usize)> {
        match self.ty(src) {
            Ty::List(item, n) => Ok(((**item).clone(), *n)),
            Ty::Collector => {
                let (cap, item) = self.collector.as_ref().ok_or_else(|| self.err("T001"))?;
                if !item.concrete() {
                    return Err(self.err("T001"));
                }
                Ok((item.clone(), *cap))
            }
            _ => Err(self.err("T002")),
        }
    }

    // Evaluate the collection once and lower the chain in source order.
    fn iterable(&mut self, expr: &Expr) -> Result<(Reg, Ty, usize)> {
        let mut steps = Vec::new();
        let mut source = expr;
        if matches!(source, Expr::MethodCall(_)) {
            self.profile = ir::Profile::CollectionsV1;
            loop {
                let Expr::MethodCall(call) = source else {
                    return Err(error("S001", source.span().byte_range()));
                };
                self.origin = call.method.span().byte_range();
                if call.turbofish.is_some() {
                    return Err(self.err("S001"));
                }
                source = &call.receiver;
                let step = match call.method.to_string().as_str() {
                    "into_iter" if call.args.is_empty() => break,
                    "rev" if call.args.is_empty() => Adapter::Window(Transform::Reverse),
                    name @ ("map" | "filter") if call.args.len() == 1 => {
                        let Expr::Closure(closure) = &call.args[0] else {
                            return Err(self.err("T006"));
                        };
                        Adapter::Callback {
                            filter: name == "filter",
                            closure,
                        }
                    }
                    name @ ("skip" | "take") if call.args.len() == 1 => {
                        self.origin = call.args[0].span().byte_range();
                        let Expr::Lit(syn::ExprLit {
                            lit: Lit::Int(n), ..
                        }) = &call.args[0]
                        else {
                            return Err(self.err("T002"));
                        };
                        let count = n.base10_parse().map_err(|_| self.err("T008"))?;
                        if !n.suffix().is_empty() || !(1..=32).contains(&count) {
                            return Err(self.err("T008"));
                        }
                        Adapter::Window(if name == "skip" {
                            Transform::Skip(count)
                        } else {
                            Transform::Take(count)
                        })
                    }
                    _ => return Err(self.err("S001")),
                };
                steps.push((step, call.method.span().byte_range()));
            }
        }
        let mut list = self.expr(source)?;
        if self.ty(list) == &Ty::Collector {
            self.profile = ir::Profile::CollectionsV1;
            // A later push can reach this use through any enclosing loop.
            // Its type must still satisfy the bounds used to lower this body.
            if let Some(outer) = self.loops.first_mut() {
                outer.consumed_collector = true;
            }
        }
        let (mut item, mut n) = self.sequence(list)?;
        for (step, span) in steps.into_iter().rev() {
            self.origin = span;
            if !matches!(step, Adapter::Window(Transform::Reverse)) && item.may_hide_result() {
                return Err(self.err("T003"));
            }
            let step = match step {
                Adapter::Callback { filter, closure } => {
                    (list, item) = self.callback(list, item, n, filter, closure)?;
                    continue;
                }
                Adapter::Window(step) => step,
            };
            self.cost.fuel = self
                .cost
                .fuel
                .checked_add(n)
                .ok_or_else(|| self.err("T008"))?;
            n = match step {
                Transform::Skip(k) => n.saturating_sub(k),
                Transform::Take(k) => n.min(k),
                Transform::Reverse => n,
            };
            let next = self.reg(Ty::List(Box::new(item.clone()), n));
            self.emit(Op::Transform(next, list, step));
            list = next;
        }
        Ok((list, item, n))
    }

    fn check_callback(
        &mut self,
        closure: &syn::ExprClosure,
        arity: usize,
        item: &Ty,
    ) -> Result<()> {
        self.origin = closure.span().byte_range();
        if !self.calls.is_empty()
            || self.callback_first.is_some()
            || closure.inputs.len() != arity
            || closure.lifetimes.is_some()
            || closure.constness.is_some()
            || closure.movability.is_some()
            || closure.asyncness.is_some()
            || closure.capture.is_some()
            || !matches!(closure.output, syn::ReturnType::Default)
        {
            return Err(self.err("T006"));
        }
        if !item.concrete() {
            return Err(self.err("T001"));
        }
        if self.expansions >= 64 {
            return Err(self.err("T008"));
        }
        self.expansions += 1;
        Ok(())
    }

    pub(super) fn fold(&mut self, call: &syn::ExprMethodCall) -> Result<Reg> {
        if self.callback_first.is_some()
            || !self.calls.is_empty()
            || call.turbofish.is_some()
            || call.args.len() != 2
            || !matches!(*call.receiver, Expr::MethodCall(_))
        {
            return Err(self.err("T006"));
        }
        let Expr::Closure(closure) = &call.args[1] else {
            return Err(self.err("T006"));
        };
        let (list, item, n) = self.iterable(&call.receiver)?;
        let accumulator = self.expr(&call.args[0])?;
        self.check_callback(closure, 2, &item)?;
        // A literal seed cannot prove that later values satisfy a request
        // bound. Keep one invariant type for the entire loop.
        let ty = match self.ty(accumulator) {
            Ty::Int(_) => Ty::Length,
            Ty::Text { .. } => Ty::Text {
                find: false,
                grep: false,
            },
            ty if ty.concrete() => ty.clone(),
            _ => return Err(self.err("T001")),
        };
        if ty.may_hide_result() || item.may_hide_result() {
            return Err(self.err("T003"));
        }
        self.types[accumulator] = ty.clone();
        let outer = std::mem::take(&mut self.cost);
        let first = self.reg(item);
        let current = self.reg(ty.clone());
        let header = self.emit(Op::FoldNext {
            item: first,
            list,
            accumulator,
            current,
            exit: 0,
        });
        let names = self.names.clone();
        let mut bound = HashSet::new();
        self.bind_part(&closure.inputs[0], current, &mut bound)?;
        self.bind_part(&closure.inputs[1], first, &mut bound)?;
        self.callback_first = Some(first);
        let result = self.expr(&closure.body)?;
        self.callback_first = None;
        self.names = names;
        if self.ty(result).may_hide_result() {
            return Err(self.err("T003"));
        }
        if ty.unify(self.ty(result)).as_ref() != Some(&ty) {
            return Err(error("T002", closure.body.span().byte_range()));
        }
        self.emit(Op::Move(accumulator, result));
        self.clean(first);
        self.emit(Op::Jump(header));
        self.patch(header);
        self.finish_loop(list, n, outer)?;
        Ok(accumulator)
    }

    // Eagerly fill an internal queue. The closure never exists at runtime,
    // and neither its registers nor its queue alias the caller's collector.
    fn callback(
        &mut self,
        list: Reg,
        item: Ty,
        n: usize,
        filter: bool,
        closure: &syn::ExprClosure,
    ) -> Result<(Reg, Ty)> {
        self.check_callback(closure, 1, &item)?;
        let dst = self.reg(Ty::Unknown);
        self.emit(Op::Collector(dst, n.max(1)));
        let outer = std::mem::take(&mut self.cost);
        let first = self.reg(item.clone());
        let header = self.emit(Op::Next(first, list, 0));
        let names = self.names.clone();
        let pat = &closure.inputs[0];
        if filter {
            match pat {
                Pat::Ident(p) if p.mutability.is_none() => {
                    self.bind_fields(first)?;
                    self.bind_name(p, first, Access::Shared, &mut HashSet::new())?;
                }
                Pat::Wild(_) => (),
                _ => return Err(self.err("T006")),
            }
        } else {
            self.bind(pat, first)?;
        }
        self.callback_first = Some(first);
        let result = self.expr(&closure.body)?;
        self.callback_first = None;
        self.names = names;
        let output = if filter {
            if self.ty(result) != &Ty::Bool {
                return Err(self.err("T002"));
            }
            // A record predicate inspected individual field registers.
            // Reassemble them only after all shared reads have ended.
            let src = if self.parts.contains_key(&first) {
                self.read_local(first)?
            } else {
                first
            };
            self.emit(Op::Append(dst, src, Some(result)));
            item
        } else {
            let ty = self.ty(result).clone();
            if ty.may_hide_result() {
                return Err(self.err("T003"));
            }
            if !ty.concrete() {
                return Err(self.err("T001"));
            }
            self.emit(Op::Append(dst, result, None));
            ty
        };
        self.types[dst] = Ty::List(Box::new(output.clone()), n);
        if !self.ty(dst).bounded(0, &mut 256) {
            return Err(self.err("T008"));
        }
        self.clean(first);
        self.emit(Op::Jump(header));
        self.patch(header);
        self.finish_loop(list, n, outer)?;
        Ok((dst, output))
    }

    pub(super) fn iterate(&mut self, f: &syn::ExprForLoop) -> Result<Reg> {
        let (list, item, n) = self.iterable(&f.expr)?;
        let outer = std::mem::take(&mut self.cost);
        let first = self.reg(item);
        let header = self.emit(Op::Next(first, list, 0));
        self.loops.push(Loop {
            header,
            first,
            pending_results: self.ty(first).contains_result(self.collector_results()),
            consumed_collector: false,
            breaks: vec![],
        });
        let names = self.names.clone();
        self.bind(&f.pat, first)?;
        let body = self.block(&f.body)?;
        if !matches!(self.ty(body), Ty::Unit | Ty::Never) {
            return Err(self.err("T002"));
        }
        self.names = names;
        if self.ty(body) != &Ty::Never {
            self.clean(first);
            self.emit(Op::Jump(header));
        }
        let context = self.loops.pop().ok_or_else(|| self.err("V001"))?;
        self.patch(header);
        for jump in context.breaks {
            self.patch(jump);
        }
        self.finish_loop(list, n, outer)?;
        Ok(self.unit())
    }

    fn finish_loop(&mut self, list: Reg, n: usize, outer: Cost) -> Result<()> {
        self.cost = self
            .cost
            .repeat(n)
            .and_then(|cost| outer.add(cost))
            .ok_or_else(|| self.err("T008"))?;
        // Include the final failed Next before leaving the loop.
        self.cost.fuel = self
            .cost
            .fuel
            .checked_add(1)
            .ok_or_else(|| self.err("T008"))?;
        self.emit(Op::Drop(list));
        Ok(())
    }

    pub(super) fn dispatch(&mut self, m: &syn::ExprMatch) -> Result<Reg> {
        let first = self.loans.len();
        let (src, shared) = self.scrutinee(&m.expr)?;
        let mut left = cases(&self.items, self.ty(src));
        let mut literals = Vec::new();
        let dst = self.reg(Ty::Never);
        let mut ends = Vec::new();
        let mut max = self.cost;
        let mut base = self.cost;
        for arm in &m.arms {
            self.origin = arm.pat.span().byte_range();
            if arm.guard.is_some() || left.is_empty() {
                return Err(self.err("S001"));
            }
            self.cost = base;
            let saved = self.names.clone();
            let mut tags = Vec::new();
            let mut payloads = Vec::new();
            let mut ty = self.ty(src).clone();
            let mut pat = &arm.pat;
            while let Pat::TupleStruct(p) = pat {
                if p.qself.is_some() || p.elems.len() != 1 {
                    return Err(self.err("S001"));
                }
                let (tag, next) = match (p.path.get_ident().map(ToString::to_string).as_deref(), ty)
                {
                    (Some("Ok"), Ty::Result(t)) => (Tag::Ok, *t),
                    (Some("Err"), Ty::Result(_)) => (Tag::Err, Ty::Error),
                    (Some("Some"), Ty::Option(t)) => (Tag::Some, *t),
                    (_, named @ Ty::Named(..)) => self.variant_pattern(&p.path, &named, false)?,
                    _ => return Err(self.err("T002")),
                };
                payloads.push(next.clone());
                tags.push(tag);
                ty = next;
                pat = &p.elems[0];
            }
            let none = matches!(pat,Pat::Ident(i) if i.ident=="None" && i.by_ref.is_none() && i.mutability.is_none() && i.subpat.is_none());
            if none {
                if !matches!(ty, Ty::Option(_)) {
                    return Err(self.err("T002"));
                }
                tags.push(Tag::None);
            }
            if shared && !none && (tags != [Tag::Some] || !matches!(pat, Pat::Ident(_))) {
                return Err(self.err("S001"));
            }
            let unit_variant = matches!(pat, Pat::Path(_));
            if let Pat::Path(p) = pat {
                if p.qself.is_some() {
                    return Err(self.err("S001"));
                }
                tags.push(self.variant_pattern(&p.path, &ty, true)?.0);
            }
            let literal = if let Pat::Lit(l) = pat {
                Some(match (&l.lit, &ty) {
                    (Lit::Bool(v), Ty::Bool) => Literal::Bool(v.value),
                    (Lit::Str(v), Ty::Text { .. }) if v.suffix().is_empty() => {
                        Literal::Text(v.value())
                    }
                    (Lit::Int(v), Ty::Int(_) | Ty::Length) if v.suffix().is_empty() => {
                        let n = v.base10_parse().map_err(|_| self.err("T008"))?;
                        if !(1..=65535).contains(&n) {
                            return Err(self.err("T008"));
                        }
                        Literal::Int(n)
                    }
                    _ => return Err(self.err("T002")),
                })
            } else {
                None
            };
            // An integer or text literal covers one value, never the entire
            // domain. Its constructor still needs a catch-all payload.
            let previous = left.len();
            if let Some(lit @ (Literal::Int(_) | Literal::Text(_))) = &literal {
                let key = (tags.clone(), lit.clone());
                if !left.iter().any(|(path, _)| path.starts_with(&tags)) || literals.contains(&key)
                {
                    return Err(self.err("T003"));
                }
                literals.push(key);
            } else {
                left.retain(|(case, flag)| {
                    !case.starts_with(&tags)
                        || matches!(literal,Some(Literal::Bool(v)) if Some(v)!=*flag)
                });
                if previous == left.len() {
                    return Err(self.err("T003"));
                }
            }
            let is_literal = literal.is_some();
            let skip = if left.is_empty() {
                None
            } else {
                Some(self.emit(Op::Test(src, tags.clone(), literal, 0)))
            };
            base = self.cost;
            let mut value = src;
            for (tag, payload) in tags.into_iter().zip(payloads) {
                let next = self.reg(payload);
                // The whole tag path has already been proven, either by
                // Test or by exhaustiveness of the remaining alternatives.
                self.emit(Op::Unwrap(next, value, tag, self.code.len()));
                value = next;
            }
            if none && ty.may_hide_result() {
                // The selected arm proves that this Option owns no payload.
                let empty = self.reg(Ty::Option(Ty::Unknown.into()));
                self.emit(Op::Move(empty, value));
                value = empty;
            }
            if none || unit_variant || is_literal {
                self.emit(Op::Drop(value));
            } else {
                self.bind_payload(pat, value, shared)?;
            }
            let result = self.expr(&arm.body)?;
            self.merge(dst, result, &mut ends)?;
            self.names = saved;
            max = max.choice(self.cost);
            if let Some(pc) = skip {
                self.patch(pc);
            }
        }
        if !left.is_empty() {
            return Err(self.err("T003"));
        }
        for end in ends {
            self.patch(end);
        }
        self.cost = max;
        self.loans.truncate(first);
        Ok(dst)
    }
}

fn cases(items: &items::Items<'_>, ty: &Ty) -> Vec<(Vec<Tag>, Option<bool>)> {
    let (prefix, last, inner) = match ty {
        Ty::Option(t) => (Tag::Some, Tag::None, t),
        Ty::Result(t) => (Tag::Ok, Tag::Err, t),
        Ty::Named(name, fields) => {
            if let Some(tags) = items.variants(name) {
                return tags
                    .zip(fields)
                    .flat_map(|(tag, field)| {
                        let mut paths = cases(items, field);
                        for (path, _) in &mut paths {
                            path.insert(0, tag.clone());
                        }
                        paths
                    })
                    .collect();
            }
            return vec![(vec![], None)];
        }
        Ty::Bool => return vec![(vec![], Some(false)), (vec![], Some(true))],
        _ => return vec![(vec![], None)],
    };
    let mut paths = cases(items, inner);
    for (path, _) in &mut paths {
        path.insert(0, prefix.clone());
    }
    paths.push((vec![last], None));
    paths
}
