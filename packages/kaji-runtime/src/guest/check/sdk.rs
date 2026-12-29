use super::*;

// Local SDK metadata is part of the compiled image. It has no workspace,
// Inspector trace or imported tool binding, even when the host has one.
const READS: &[(&str, &str)] = &[
    ("file", "(path: literal | payload) -> File"),
    (
        "find",
        "(glob: checked text, optional literal limit: 1..=32, default 8) -> List<File>",
    ),
    ("grep", "(query: checked text) -> Hit"),
    ("grep_all", "(query: checked text) -> List<Hit>"),
    (
        "grep_all_in",
        "(file: File, query: checked text) -> List<Hit>",
    ),
    ("grep_in", "(file: File, query: checked text) -> Hit"),
    ("lookup", "(query: checked text) -> Option<Hit>"),
    (
        "lookup_in",
        "(file: File, query: checked text) -> Option<Hit>",
    ),
    ("ls", "(directory: literal | payload) -> List<String>"),
    ("read", "(source: Hit | File, count: 1..=64) -> Page"),
    (
        "read_at",
        "(file: File, line: positive, count: 1..=64) -> Page",
    ),
    ("read_next", "(page: Page, count: 1..=64) -> Page"),
];

fn literal_argument(call: &syn::ExprMethodCall) -> Result<String> {
    let bad = || error("S001", call.span().byte_range());
    if simple(&call.receiver).as_deref() != Some("kaji")
        || call.turbofish.is_some()
        || call.args.len() != 1
    {
        return Err(bad());
    }
    let Expr::Lit(lit) = &call.args[0] else {
        return Err(bad());
    };
    let Lit::Str(text) = &lit.lit else {
        return Err(bad());
    };
    if !text.suffix().is_empty() {
        return Err(bad());
    }
    Ok(text.value())
}

impl Builder<'_> {
    pub(super) fn sdk_search(&mut self, call: &syn::ExprMethodCall) -> Result<Reg> {
        let fragment = literal_argument(call)?;
        let matches = READS
            .iter()
            .filter(|(name, _)| name.contains(fragment.as_str()))
            .map(|(name, args)| format!("kaji.{name}{args}"));
        self.search_results(&fragment, matches)
    }

    fn search_results(
        &mut self,
        fragment: &str,
        matches: impl Iterator<Item = String>,
    ) -> Result<Reg> {
        if fragment.len() > 129
            || !fragment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(self.err("S001"));
        }
        let mut item = Ty::Unknown;
        let mut regs = Vec::new();
        for value in matches {
            let ty = Ty::text(&value);
            item = item.unify(&ty).ok_or_else(|| self.err("S001"))?;
            let reg = self.reg(ty);
            self.emit(Op::Text(reg, value));
            regs.push(reg);
        }
        if regs.is_empty() {
            item = Ty::Text {
                find: false,
                grep: false,
            };
        }
        let list_ty = Ty::List(item.into(), regs.len());
        let list = if regs.is_empty() {
            None
        } else {
            let list = self.reg(list_ty.clone());
            self.emit(Op::Array(list, regs));
            Some(list)
        };
        let dst = self.reg(Ty::Option(list_ty.into()));
        self.emit(Op::Wrap(
            dst,
            if list.is_some() { Tag::Some } else { Tag::None },
            list,
        ));
        Ok(dst)
    }

    #[cfg(all(feature = "deepseek", target_os = "linux"))]
    pub(super) fn catalog_expression(&mut self, call: &syn::ExprMethodCall) -> Result<Reg> {
        let bad = || error("S001", call.span().byte_range());
        let argument = literal_argument(call)?;
        let tools = self.catalog.ok_or_else(bad)?;
        let result = if call.method == "tool_search" {
            let matches = tools
                .iter()
                .filter(|tool| tool.alias.contains(argument.as_str()))
                .map(|tool| tool.alias.clone());
            self.search_results(&argument, matches)?
        } else {
            let tool = tools
                .iter()
                .find(|tool| tool.alias == argument)
                .ok_or_else(bad)?;
            let value = if call.method == "tool_input" {
                tool.input.as_deref().unwrap_or("")
            } else if call.method == "tool_output" {
                tool.output.as_deref().unwrap_or("")
            } else {
                tool.digest.as_str()
            };
            let dst = self.reg(Ty::text(value));
            self.emit(Op::Text(dst, value.to_owned()));
            dst
        };
        self.used_catalog = true;
        Ok(result)
    }

    pub(super) fn propagate(&mut self, expr: &Expr) -> Result<Reg> {
        if let Expr::MethodCall(call) = expr {
            if call.method == "get" || call.method == "copied" || call.method == "nth" {
                return Err(error("T011", call.method.span().byte_range()));
            }
            if !self.calls.is_empty() {
                return Err(self.err("S001"));
            }
            let name = simple(&call.receiver).ok_or_else(|| self.err("S001"))?;
            if call.turbofish.is_some() || call.args.len() != 1 {
                return Err(self.err("S001"));
            }
            if name == "kaji" && call.method == "collector" {
                let cap = self.list_bound(&call.args[0])?;
                if self.collector.is_some() || !self.loops.is_empty() {
                    return Err(self.err("T008"));
                }
                self.collector = Some((cap, Ty::Unknown));
                let dst = self.reg(Ty::Collector);
                self.emit(Op::Collector(dst, cap));
                return Ok(dst);
            }
            if call.method == "push" {
                let b = *self.names.get(&name).ok_or_else(|| self.err("N001"))?;
                if b.access != Access::Mutable || self.ty(b.reg) != &Ty::Collector {
                    return Err(self.err("T002"));
                }
                if self.loans.contains(&b.reg) {
                    return Err(error("T005", call.receiver.span().byte_range()));
                }
                let item = self.expr(&call.args[0])?;
                let Some((cap, old)) = &self.collector else {
                    return Err(self.err("T001"));
                };
                if self.ty(item) == &Ty::Collector {
                    return Err(self.err("T002"));
                }
                let ty = old.unify(self.ty(item)).ok_or_else(|| self.err("T002"))?;
                if ty != *old && self.loops.first().is_some_and(|l| l.consumed_collector) {
                    return Err(error("T012", call.args[0].span().byte_range()));
                }
                self.collector = Some((*cap, ty));
                self.cost.pushes = self
                    .cost
                    .pushes
                    .checked_add(1)
                    .ok_or_else(|| self.err("T008"))?;
                self.emit(Op::Push(b.reg, item));
                return Ok(self.unit());
            }
            return Err(error("A001", expr.span().byte_range()));
        }
        let result = self.expr(expr)?;
        let Ty::Result(item) = self.ty(result).clone() else {
            return Err(self.err("T003"));
        };
        if !self.calls.is_empty() {
            self.propagate_local(result)?;
        }
        let dst = self.reg(*item);
        self.emit(Op::Try(dst, result));
        Ok(dst)
    }

    pub(super) fn awaited(&mut self, expr: &Expr) -> Result<Reg> {
        if let Expr::MethodCall(call) = expr
            && (call.method == "import_query"
                || call.method == "import_field"
                || call.method == "import_list")
        {
            let bad = || error("S001", call.span().byte_range());
            let literal = |arg: Option<&Expr>| {
                if let Some(Expr::Lit(lit)) = arg
                    && let Lit::Str(text) = &lit.lit
                    && text.suffix().is_empty()
                {
                    return Ok(text.value());
                }
                Err(bad())
            };
            let mut args = call.args.iter();
            let alias = literal(args.next())?;
            let list = call.method == "import_list";
            if call.method == "import_field" || list {
                self.query_field = Some(literal(args.next())?);
            }
            if simple(&call.receiver).as_deref() != Some("kaji")
                || call.turbofish.is_some()
                || args.next().is_some()
                || !self.loops.is_empty()
                || self.callback_first.is_some()
                || self.query_alias.take() != Some(alias.as_str())
            {
                return Err(bad());
            }
            self.cost = self
                .cost
                .add(Cost {
                    children: 1,
                    parallel: 1,
                    ..Cost::default()
                })
                .ok_or_else(|| self.err("T008"))?;
            let query = Ty::Text {
                find: false,
                grep: true,
            };
            let result = if list {
                Ty::List(query.into(), ir::IMPORT_LIST_LIMIT)
            } else {
                query
            };
            let dst = self.reg(Ty::Result(result.into()));
            self.emit(if list {
                Op::ImportList(dst)
            } else {
                Op::ImportQuery(dst)
            });
            return Ok(dst);
        }
        let (requests, ty) = if let Expr::MethodCall(join) = expr
            && join.method == "join2"
        {
            if join.turbofish.is_some()
                || simple(&join.receiver).as_deref() != Some("kaji")
                || join.args.len() != 2
            {
                return Err(self.err("S001"));
            }
            let start = self.code.len();
            let (a, ta) = self.request(&join.args[0])?;
            let (b, tb) = self.request(&join.args[1])?;
            if matches!(&a, Request::Duplicates(_))
                || matches!(&b, Request::Duplicates(_))
                || self.code[start..].iter().any(|op| {
                    matches!(
                        op,
                        Op::Call(..)
                            | Op::ImportQuery(_)
                            | Op::ImportList(_)
                            | Op::Push(..)
                            | Op::Collector(..)
                    )
                })
            {
                return Err(self.err("S001"));
            }
            let item = ta
                .unify(&tb)
                .ok_or_else(|| error("T002", join.args[1].span().byte_range()))?;
            (vec![a, b], Ty::List(Ty::Result(item.into()).into(), 2))
        } else {
            let (request, ty) = self.request(expr)?;
            (vec![request], ty)
        };
        let count = requests.len();
        let pages = requests
            .iter()
            .filter(|r| {
                matches!(
                    r,
                    Request::Read(..) | Request::ReadAt(..) | Request::ReadNext(..)
                )
            })
            .count();
        self.cost = self
            .cost
            .add(Cost {
                children: count,
                parallel: count,
                page_bytes: pages * 8192,
                ..Cost::default()
            })
            .ok_or_else(|| self.err("T008"))?;
        let dst = self.reg(Ty::Result(ty.into()));
        self.emit(Op::Call(dst, requests));
        Ok(dst)
    }

    fn request(&mut self, expr: &Expr) -> Result<(Request, Ty)> {
        let Expr::MethodCall(call) = expr else {
            return Err(self.err("S001"));
        };
        if call.turbofish.is_some() || simple(&call.receiver).as_deref() != Some("kaji") {
            return Err(self.err("S001"));
        }
        let name = call.method.to_string();
        let args = &call.args;
        let out = || {
            if matches!(name.as_str(), "grep_all" | "grep_all_in") {
                Ty::List(Ty::Hit.into(), ir::HANDLE_LIST_LIMIT)
            } else if name.starts_with("lookup") {
                Ty::Option(Ty::Hit.into())
            } else {
                Ty::Hit
            }
        };
        match (name.as_str(), args.len()) {
            ("duplicates", 1) => {
                let invalid = || error("S001", args[0].span().byte_range());
                let Expr::Lit(lit) = &args[0] else {
                    return Err(invalid());
                };
                let Lit::Str(handle) = &lit.lit else {
                    return Err(invalid());
                };
                if !handle.suffix().is_empty() {
                    return Err(invalid());
                }
                let handle = handle.value();
                if self.inspector_trace != Some(handle.as_str())
                    || !crate::inspector::valid_handle(&handle)
                {
                    return Err(error("A002", args[0].span().byte_range()));
                }
                Ok((Request::Duplicates(handle), Ty::Duplicates))
            }
            ("file" | "ls", 1) => {
                let invalid = || error("T009", args[0].span().byte_range());
                let path = match &args[0] {
                    Expr::Lit(lit) => match &lit.lit {
                        Lit::Str(path) if path.suffix().is_empty() => path.value(),
                        _ => return Err(invalid()),
                    },
                    Expr::MethodCall(c) if c.method == "payload" => {
                        let (_, path) = self.payload(c)?;
                        path.to_owned()
                    }
                    _ => return Err(invalid()),
                };
                if name == "ls" {
                    if !ir::directory(&path) {
                        return Err(invalid());
                    }
                    // Project names only. They are neither handles nor
                    // validated inputs for an additional dispatch.
                    let entry = Ty::Text {
                        find: false,
                        grep: false,
                    };
                    return Ok((Request::Ls(path), Ty::List(entry.into(), 32)));
                }
                if !ir::exact_path(&path) {
                    return Err(invalid());
                }
                Ok((Request::File(path), Ty::File))
            }
            ("find", 1 | 2) => {
                let glob = self.query(&args[0], true)?;
                let (request, limit) = if let Some(arg) = args.get(1) {
                    self.origin = arg.span().byte_range();
                    let limit = self.list_bound(arg)?;
                    (Request::FindBounded(glob, limit), limit)
                } else {
                    (Request::Find(glob), ir::HANDLE_LIST_LIMIT)
                };
                Ok((request, Ty::List(Ty::File.into(), limit)))
            }
            ("grep" | "grep_all" | "lookup", 1) => {
                let r = self.query(&args[0], false)?;
                Ok(match name.as_str() {
                    "grep" => (Request::Grep(r), out()),
                    "grep_all" => (Request::GrepAll(r), out()),
                    _ => (Request::Lookup(r), out()),
                })
            }
            ("grep_in" | "grep_all_in" | "lookup_in", 2) => {
                let file = self.expr(&args[0])?;
                if self.ty(file) != &Ty::File {
                    return Err(error("T002", args[0].span().byte_range()));
                }
                let q = self.query(&args[1], false)?;
                Ok((
                    match name.as_str() {
                        "grep_in" => Request::GrepIn(file, q),
                        "grep_all_in" => Request::GrepAllIn(file, q),
                        _ => Request::LookupIn(file, q),
                    },
                    out(),
                ))
            }
            ("read", 2) => {
                let hit = self.expr(&args[0])?;
                if !matches!(self.ty(hit), Ty::Hit | Ty::File) {
                    return Err(error("T002", args[0].span().byte_range()));
                }
                let lines = self.read_count(&args[1])?;
                Ok((Request::Read(hit, lines), Ty::Page))
            }
            ("read_next", 2) => {
                let page = self.expr(&args[0])?;
                if self.ty(page) != &Ty::Page {
                    return Err(error("T002", args[0].span().byte_range()));
                }
                let count = self.read_count(&args[1])?;
                Ok((Request::ReadNext(page, count), Ty::Page))
            }
            ("read_at", 3) => {
                let file = self.expr(&args[0])?;
                if self.ty(file) != &Ty::File {
                    return Err(error("T002", args[0].span().byte_range()));
                }
                let line = self.expr(&args[1])?;
                if !matches!(self.ty(line), Ty::Int(1..)) {
                    return Err(error("T002", args[1].span().byte_range()));
                }
                let count = self.read_count(&args[2])?;
                Ok((Request::ReadAt(file, line, count), Ty::Page))
            }
            _ => Err(error("S001", call.method.span().byte_range())),
        }
    }

    pub(super) fn list_bound(&self, expr: &Expr) -> Result<usize> {
        let Expr::Lit(syn::ExprLit {
            lit: Lit::Int(n), ..
        }) = expr
        else {
            return Err(self.err("T002"));
        };
        let count = n.base10_parse().map_err(|_| self.err("T008"))?;
        if !n.suffix().is_empty() || !(1..=32).contains(&count) {
            return Err(self.err("T008"));
        }
        Ok(count)
    }

    fn read_count(&mut self, expr: &Expr) -> Result<Reg> {
        let r = self.expr(expr)?;
        let max = crate::actions::MAX_READ_LINES as u64;
        match self.ty(r) {
            Ty::Int(n) if (1..=max).contains(n) => Ok(r),
            _ => Err(error("T002", expr.span().byte_range())),
        }
    }

    fn query(&mut self, expr: &Expr, glob: bool) -> Result<Reg> {
        let r = self.expr(expr)?;
        match self.ty(r) {
            Ty::Text { find, grep } if if glob { *find } else { *grep } => Ok(r),
            _ => Err(error("T002", expr.span().byte_range())),
        }
    }
}
