//! Synchronous helpers are lowered into the caller's register image. Only
//! the compiler has a call stack. No caller names or loop targets leak in.
use super::*;
use syn::{FnArg, ItemFn, ReturnType};

pub(super) struct Call {
    name: String,
    dst: Reg,
    exits: Vec<usize>,
}

impl<'a> Builder<'a> {
    // Check even unused declarations with rigid parameters. These temporary
    // entry slots exist only for the same ownership pass used on real calls.
    pub(super) fn check_helpers(&self) -> Result<()> {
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
                origin: sig.span().byte_range(),
                ..Builder::default()
            };
            let param = items::parameter(&sig.generics)?;
            let mut args = Vec::new();
            for input in &sig.inputs {
                let FnArg::Typed(p) = input else {
                    return Err(bad());
                };
                let ty = self.items.signature(&p.ty, param.as_deref(), &Ty::Param)?;
                let r = check.reg(ty);
                check.emit(Op::Unit(r));
                args.push(r);
            }
            let result = check.inline(f, args)?;
            check.emit(Op::Return(result));
            check.verify_moves()?;
        }
        Ok(())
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
        let args = call
            .args
            .iter()
            .map(|e| self.expr(e))
            .collect::<Result<_>>()?;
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
            let declared = self.items.signature(&p.ty, param.as_deref(), &Ty::Param)?;
            declared
                .infer(ty, &mut arg)
                .ok_or_else(|| self.err("T002"))?;
            params.push((p, src));
        }
        if param.is_some() && (!arg.concrete() || arg.may_hide_result()) {
            return Err(self.err("T001"));
        }
        for (p, src) in params {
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
