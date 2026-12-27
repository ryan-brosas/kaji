use super::*;
use ir::Literal;

impl Builder {
    fn patch(&mut self, pc: usize) {
        let target = self.code.len();
        match &mut self.code[pc] {
            Op::Jump(t) | Op::Unless(_, t) | Op::Next(_, _, t) | Op::Test(_, _, _, t) => {
                *t = target
            }
            _ => unreachable!("only branch fixups are recorded"),
        }
    }

    // The merge register is an explicit edge argument. A diverging arm
    // never initializes it and contributes no incoming edge.
    fn merge(&mut self, dst: Reg, value: Reg, ends: &mut Vec<usize>) -> Result<()> {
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

    pub(super) fn conditional(&mut self, i: &syn::ExprIf) -> Result<Reg> {
        let flag = self.expr(&i.cond)?;
        if self.ty(flag) != &Ty::Bool {
            return Err(self.err("T002"));
        }
        let dst = self.reg(Ty::Never);
        let mut ends = Vec::new();
        let skip = self.emit(Op::Unless(flag, 0));
        let base = self.cost;
        let yes = self.block(&i.then_branch)?;
        self.merge(dst, yes, &mut ends)?;
        let a = self.cost;
        self.patch(skip);
        self.cost = base;
        let no = match &i.else_branch {
            Some((_, other)) => self.expr(other)?,
            None => self.unit(),
        };
        self.merge(dst, no, &mut ends)?;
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
        self.clean(first);
        let jump = self.emit(Op::Jump(header));
        if exit {
            let index = self.loops.len() - 1;
            self.loops[index].breaks.push(jump);
        }
        Ok(self.reg(Ty::Never))
    }

    pub(super) fn iterate(&mut self, f: &syn::ExprForLoop) -> Result<Reg> {
        let list = self.expr(&f.expr)?;
        let Ty::List(item, n) = self.ty(list).clone() else {
            return Err(self.err("T002"));
        };
        let outer = std::mem::take(&mut self.cost);
        let first = self.reg(*item);
        let header = self.emit(Op::Next(first, list, 0));
        self.loops.push(Loop {
            header,
            first,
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
        Ok(self.unit())
    }

    pub(super) fn dispatch(&mut self, m: &syn::ExprMatch) -> Result<Reg> {
        let src = self.expr(&m.expr)?;
        let mut left = cases(self.ty(src));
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
                    _ => return Err(self.err("T002")),
                };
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
            let literal = if let Pat::Lit(l) = pat {
                Some(match (&l.lit, &ty) {
                    (Lit::Bool(v), Ty::Bool) => Literal::Bool(v.value),
                    (Lit::Str(v), Ty::Text { .. }) if v.suffix().is_empty() => {
                        Literal::Text(v.value())
                    }
                    (Lit::Int(v), Ty::Int(_)) if v.suffix().is_empty() => {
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
            for tag in tags {
                if tag == Tag::None {
                    break;
                }
                let payload = match (tag, self.ty(value)) {
                    (Tag::Some, Ty::Option(t)) | (Tag::Ok, Ty::Result(t)) => *t.clone(),
                    (Tag::Err, Ty::Result(_)) => Ty::Error,
                    _ => return Err(self.err("T002")),
                };
                let next = self.reg(payload);
                // The whole tag path has already been proven, either by
                // Test or by exhaustiveness of the remaining alternatives.
                self.emit(Op::Unwrap(next, value, tag, self.code.len()));
                value = next;
            }
            if none || is_literal {
                self.emit(Op::Drop(value));
            } else {
                self.bind(pat, value)?;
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
        Ok(dst)
    }
}

fn cases(ty: &Ty) -> Vec<(Vec<Tag>, Option<bool>)> {
    let (prefix, last, inner) = match ty {
        Ty::Option(t) => (Tag::Some, Tag::None, t),
        Ty::Result(t) => (Tag::Ok, Tag::Err, t),
        Ty::Bool => return vec![(vec![], Some(false)), (vec![], Some(true))],
        _ => return vec![(vec![], None)],
    };
    let mut paths = cases(inner);
    for (path, _) in &mut paths {
        path.insert(0, prefix);
    }
    paths.push((vec![last], None));
    paths
}
