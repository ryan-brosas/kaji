//! Synchronous helpers are lowered into the caller's register image. Only
//! the compiler has a call stack. No caller names or loop targets leak in.
use super::*;
use syn::{FnArg, ItemFn, ReturnType, Type};

pub(super) struct Call {
    name: String,
    dst: Reg,
    exits: Vec<usize>,
}

impl<'a> Builder<'a> {
    // Check even unused declarations with rigid parameters. These temporary
    // entry slots exist only for the same ownership pass used on real calls.
    pub(super) fn check_helpers(&self) -> Result<bool> {
        let mut shared = false;
        for &f in &self.items.functions {
            let sig = &f.sig;
            let bad = || error("S001", sig.span().byte_range());
            if sig.constness.is_some()
                || sig.asyncness.is_some()
                || sig.unsafety.is_some()
                || sig.abi.is_some()
                || sig.variadic.is_some()
                || sig.inputs.len() > 8
            {
                return Err(bad());
            }
            let mut check = Builder {
                items: self.items.clone(),
                payloads: self.payloads.clone(),
                #[cfg(all(feature = "deepseek", target_os = "linux"))]
                catalog: self.catalog,
                origin: sig.span().byte_range(),
                ..Builder::default()
            };
            let param = items::parameter(&sig.generics)?;
            let mut args = Vec::new();
            for input in &sig.inputs {
                let FnArg::Typed(p) = input else {
                    return Err(bad());
                };
                let ty = self.items.input(&p.ty, param.as_deref(), &Ty::Param)?;
                let r = check.reg(ty);
                check.emit(Op::Unit(r));
                if matches!(*p.ty, Type::Reference(_)) {
                    shared = true;
                    check.bind_fields(r)?;
                }
                args.push(r);
            }
            let result = check.inline(f, args)?;
            check.emit(Op::Return(result));
            check.verify_moves()?;
        }
        Ok(shared)
    }

    pub(super) fn shared_name(&self, expr: &Expr) -> Result<Reg> {
        simple(expr)
            .and_then(|name| self.names.get(&name))
            .filter(|binding| binding.access == Access::Shared)
            .map(|binding| binding.reg)
            .ok_or_else(|| error("T005", expr.span().byte_range()))
    }

    fn place_owners(&self, src: Reg, regs: &mut Vec<Reg>) {
        if let Some(fields) = self.parts.get(&src) {
            for &(_, child) in fields {
                self.place_owners(child, regs);
            }
        } else {
            regs.push(src);
        }
    }

    fn shared_argument(&mut self, expr: &Expr) -> Result<Reg> {
        let bad = || error("T005", expr.span().byte_range());
        let src = match expr {
            Expr::Reference(r) if r.mutability.is_none() => match &*r.expr {
                Expr::Field(field) => self.local_field(field)?.ok_or_else(bad)?.reg,
                local => {
                    simple(local)
                        .and_then(|name| self.names.get(&name))
                        .filter(|b| b.access == Access::Owned)
                        .ok_or_else(bad)?
                        .reg
                }
            },
            _ => self.shared_name(expr)?,
        };
        if self.ty(src).may_hide_result() {
            return Err(bad());
        }
        // Even if the helper ignores its argument, the entire place must be
        // initialized on every path. An unpacked record owns only its fields.
        let mut regs = Vec::new();
        self.place_owners(src, &mut regs);
        self.loans.extend_from_slice(&regs);
        let saved = std::mem::replace(&mut self.origin, expr.span().byte_range());
        // A single record has at most 16 fields. A nested record can
        // require several full groups of leaf owners.
        for group in regs.chunks(16) {
            self.emit(Op::Require(group.to_vec()));
        }
        self.origin = saved;
        Ok(src)
    }

    pub(super) fn call(&mut self, call: &syn::ExprCall) -> Result<Reg> {
        let Expr::Path(path) = &*call.func else {
            return Err(self.err("S001"));
        };
        if path.qself.is_some() {
            return Err(self.err("S001"));
        }
        if path.path.segments.len() == 2 && call.args.len() == 1 {
            let payload = self.expr(&call.args[0])?;
            return self.variant(&path.path, Some(payload));
        }
        let name = path.path.get_ident().ok_or_else(|| self.err("S001"))?;
        let f = self
            .items
            .functions
            .iter()
            .copied()
            .find(|f| f.sig.ident == *name)
            .ok_or_else(|| self.err("N001"))?;
        if self.names.contains_key(&name.to_string()) || f.sig.inputs.len() != call.args.len() {
            return Err(self.err("T002"));
        }
        let first = self.loans.len();
        let mut args = Vec::with_capacity(call.args.len());
        for (arg, input) in call.args.iter().zip(&f.sig.inputs) {
            if matches!(input, FnArg::Typed(p) if matches!(*p.ty, Type::Reference(_))) {
                args.push(self.shared_argument(arg)?);
            } else {
                args.push(self.expr(arg)?);
            }
        }
        // The callee can now see only its own parameters. Retain any outer
        // loans until the enclosing call has finished evaluating arguments.
        self.loans.truncate(first);
        self.inline(f, args)
    }

    fn inline(&mut self, f: &'a ItemFn, args: Vec<Reg>) -> Result<Reg> {
        let name = f.sig.ident.to_string();
        if self.calls.iter().any(|c| c.name == name) {
            return Err(self.err("N003"));
        }
        // Check before entering each body. Even a small acyclic graph can
        // expand exponentially, including calls in statically empty loops.
        if self.calls.len() >= 8 || self.expansions >= 64 {
            return Err(self.err("T008"));
        }
        self.expansions += 1;
        let param = items::parameter(&f.sig.generics)?;
        let mut arg = Ty::Unknown;
        let saved = std::mem::take(&mut self.names);
        let loops = std::mem::take(&mut self.loops);
        let dst = self.reg(Ty::Never);
        let mut names = HashSet::new();
        // A later argument can supply the missing type of an earlier None.
        let mut params = Vec::new();
        for (input, src) in f.sig.inputs.iter().zip(args) {
            let FnArg::Typed(p) = input else {
                return Err(self.err("S001"));
            };
            let ty = self.ty(src);
            if matches!(ty, Ty::Never | Ty::Collector) {
                return Err(self.err("T002"));
            }
            let declared = self.items.input(&p.ty, param.as_deref(), &Ty::Param)?;
            declared
                .infer(ty, &mut arg)
                .ok_or_else(|| self.err("T002"))?;
            params.push((p, src));
        }
        if param.is_some() && (!arg.concrete() || arg.may_hide_result()) {
            return Err(self.err("T001"));
        }
        for (p, src) in params {
            if matches!(*p.ty, Type::Reference(_)) {
                let Pat::Ident(ident) = &*p.pat else {
                    return Err(self.err("T005"));
                };
                if ident.mutability.is_some() {
                    return Err(self.err("T005"));
                }
                // Shared inputs keep the original owner. Fill a missing
                // payload once and recheck aliases within this same call.
                let expected = self.items.input(&p.ty, param.as_deref(), &arg)?;
                let known = self.ty(src);
                let resolved = expected.unify(known).ok_or_else(|| self.err("T002"))?;
                if !known.concrete() {
                    self.types[src] = resolved;
                }
                self.bind_name(ident, src, Access::Shared, &mut names)?;
                continue;
            }
            let ty = self.ty(src);
            let resolved = if ty.concrete() {
                ty.clone()
            } else {
                self.items
                    .signature(&p.ty, param.as_deref(), &arg)?
                    .unify(ty)
                    .ok_or_else(|| self.err("T002"))?
            };
            let slot = self.reg(resolved);
            self.emit(Op::Move(slot, src));
            self.bind_part(&p.pat, slot, &mut names)?;
        }
        let ReturnType::Type(_, output) = &f.sig.output else {
            return Err(self.err("S001"));
        };
        let expected = self.items.signature(output, param.as_deref(), &arg)?;
        self.calls.push(Call {
            name,
            dst,
            exits: Vec::new(),
        });
        let tail = self.block(&f.block)?;
        if self.ty(tail) != &Ty::Never {
            self.helper_return(tail)?;
        }
        let call = self.calls.pop().ok_or_else(|| self.err("V001"))?;
        if self.ty(dst) == &Ty::Never {
            return Err(self.err("T002"));
        }
        let unified = expected
            .unify(self.ty(dst))
            .ok_or_else(|| error("T002", output.span().byte_range()))?;
        if !self.ty(dst).concrete() {
            self.types[dst] = unified;
        }
        for exit in call.exits {
            self.patch(exit);
        }
        for r in dst + 1..self.types.len() {
            self.emit(Op::Drop(r));
        }
        self.names = saved;
        self.loops = loops;
        Ok(dst)
    }

    pub(super) fn helper_return(&mut self, value: Reg) -> Result<()> {
        let mut call = self.calls.pop().ok_or_else(|| self.err("V001"))?;
        self.merge(call.dst, value, &mut call.exits)?;
        self.calls.push(call);
        Ok(())
    }

    // Route an error to this helper's return slot. The caller decides what
    // to do with the Result. Only a proven Ok reaches the ordinary Try.
    pub(super) fn propagate_local(&mut self, result: Reg) -> Result<()> {
        let success = self.emit(Op::Test(result, vec![Tag::Err], None, 0));
        let err = self.reg(Ty::Error);
        self.emit(Op::Unwrap(err, result, Tag::Err, self.code.len()));
        let wrapped = self.reg(Ty::Result(Ty::Unknown.into()));
        self.emit(Op::Wrap(wrapped, Tag::Err, Some(err)));
        self.helper_return(wrapped)?;
        self.patch(success);
        Ok(())
    }
}
