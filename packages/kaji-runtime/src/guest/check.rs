//! Closed, recursive lowering for kaji-rust/1. The parsed syntax is never
//! executed by Rust. Only a checked register image can reach the interpreter.
use super::ir::{self, Cost, Image, Op, Reg, Request, Tag};
use proc_macro2::{TokenStream, TokenTree};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};
use syn::parse::Parser;
use syn::{Block, Expr, Lit, Pat, Stmt, spanned::Spanned, visit::Visit};

mod control;
mod functions;
mod items;
mod sdk;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Diagnostic {
    pub(crate) code: &'static str,
    pub(crate) range: Range<usize>,
    pub(crate) expected: &'static str,
    pub(crate) hint: &'static str,
}
type Result<T> = std::result::Result<T, Diagnostic>;

fn error(code: &'static str, range: Range<usize>) -> Diagnostic {
    let (expected, hint) = match code {
        "P001" => (
            "Rust block",
            "Supply one complete block with balanced delimiters.",
        ),
        "L001" | "L002" | "T008" => (
            "bounded program",
            "Reduce nesting, source length or the maximum work.",
        ),
        "N001" => ("local binding", "Bind this name before using it."),
        "N002" => (
            "distinct bindings",
            "Use a different name for each part of the pattern.",
        ),
        "N003" => (
            "acyclic declarations",
            "Remove recursive types and recursive helper calls.",
        ),
        "A002" => (
            "granted trace",
            "Use only the trace supplied with Inspector.",
        ),
        "A001" => ("awaited request", "Use .await before applying ?."),
        "T001" => (
            "concrete type",
            "Supply an item that fixes the element type.",
        ),
        "T002" => (
            "matching types",
            "Check argument types and make branch results agree.",
        ),
        "T003" => ("handled result", "Use ? or match every possible outcome."),
        "T004" => (
            "available owner",
            "Use an owned value only once on each execution path.",
        ),
        "T005" => (
            "synchronous shared read",
            "Pass &local to a shared parameter or match .get(i) directly. Finish the call or match before moving, pushing or awaiting.",
        ),
        "T006" => (
            "synchronous callback",
            "Use one inline closure with map, filter or fold. Keep tools and control transfers outside it.",
        ),
        "T007" => (
            "repeatable callback",
            "Pass owned data as the item. Copy a scalar or inspect an outer local through a shared helper.",
        ),
        "T009" => (
            "exact relative path",
            "Use an exact literal or named payload without globs or traversal. Limit files to 128 bytes and directories to 125.",
        ),
        "T010" => (
            "named string payload",
            "Use kaji.payload with one literal name present in payloads.",
        ),
        "T011" => (
            "optional element",
            "Match the Option from .get(i) immediately, add .copied() for scalars or use .into_iter().nth(i) for owned items.",
        ),
        "T012" => (
            "stable collector bounds",
            "Finish pushing items before consuming the collector or preserve its element bounds across iterations.",
        ),
        "V001" => (
            "valid instruction",
            "The emitted program could not be verified.",
        ),
        _ => (
            "supported syntax",
            "Use immutable locals and the declared read-only SDK.",
        ),
    };
    Diagnostic {
        code,
        range,
        expected,
        hint,
    }
}

fn preflight(tokens: TokenStream, depth: usize, left: &mut usize, type_group: bool) -> Result<()> {
    let mut stream = tokens.into_iter().peekable();
    let mut run = 0;
    let mut angles = 0usize;
    let mut types = type_group;
    let mut enum_body = false;
    let mut operand = false;
    let mut previous_punct = None;
    let mut pipes = 0;
    while let Some(token) = stream.next() {
        let span = token.span();
        // Also limit a delimiter-free chain (e.g. repeated return or ?)
        // before syn recursively parses a malformed expression.
        if matches!(&token,TokenTree::Punct(p) if matches!(p.as_char(), ';' | ',')) {
            run = 0;
        } else {
            run += 1;
        }
        // In an expression, a generic argument list needs `::`. A bare
        // `<` after an operand compares values. Keep counting in declarations
        // and type positions, including grouped types and comma-separated args.
        if let TokenTree::Ident(id) = &token {
            match id.to_string().as_str() {
                "enum" => {
                    types = true;
                    enum_body = true;
                }
                "union" if matches!(stream.peek(), Some(TokenTree::Ident(_))) => types = true,
                "fn" | "struct" | "type" | "as" | "impl" | "trait" | "where" => types = true,
                _ => {}
            }
        }
        if let TokenTree::Punct(p) = &token {
            let mut joint = |ch| {
                p.spacing() == proc_macro2::Spacing::Joint
                    && matches!(stream.peek(), Some(TokenTree::Punct(next)) if next.as_char() == ch)
            };
            match p.as_char() {
                // Each adapter takes a single closure in its own group.
                // Bound recursive closure syntax before syn handles commas.
                '|' => pipes += 1,
                ';' => {
                    angles = 0;
                    types = type_group;
                }
                ':' if previous_punct != Some(':') && !joint(':') => types = true,
                '-' => types = true,
                '<' if joint('=') => {}
                '<' if types || angles != 0 || !operand => angles += 1,
                '>' if previous_punct != Some('-') => angles = angles.saturating_sub(1),
                _ => {}
            }
        }
        if pipes > 2 || run > 64 || depth + angles > 32 || *left == 0 {
            return Err(error("L001", span.byte_range()));
        }
        *left -= 1;
        previous_punct = match &token {
            TokenTree::Punct(p) => Some(p.as_char()),
            _ => None,
        };
        operand = matches!(previous_punct, None | Some('?'));
        match token {
            TokenTree::Group(g) => {
                let block = g.delimiter() == proc_macro2::Delimiter::Brace;
                preflight(
                    g.stream(),
                    depth + angles + 1,
                    left,
                    if block {
                        enum_body
                    } else {
                        types || angles > 0
                    },
                )?;
                if block {
                    types = type_group;
                    enum_body = false;
                }
            }
            // Permit the return arrow, never a recursive unary minus.
            TokenTree::Punct(p)
                if p.as_char() == '-'
                    && p.spacing() == proc_macro2::Spacing::Joint
                    && matches!(stream.peek(), Some(TokenTree::Punct(next)) if next.as_char() == '>') =>
                {}
            TokenTree::Punct(p)
                if !matches!(
                    p.as_char(),
                    '.' | ',' | ';' | '?' | '=' | '>' | '!' | ':' | '<' | '&' | '*' | '|'
                ) =>
            {
                return Err(error("S001", span.byte_range()));
            }
            TokenTree::Punct(p)
                if p.as_char() == '!'
                    && (p.spacing() != proc_macro2::Spacing::Joint
                        || !matches!(stream.peek(),Some(TokenTree::Punct(next)) if next.as_char()=='=')) =>
            {
                return Err(error("S001", span.byte_range()));
            }
            _ => {}
        }
    }
    Ok(())
}

#[derive(Default)]
struct Shape {
    depth: usize,
    problem: Option<Diagnostic>,
}
impl<'ast> Visit<'ast> for Shape {
    fn visit_attribute(&mut self, node: &'ast syn::Attribute) {
        self.problem = Some(error("S001", node.span().byte_range()));
    }
    fn visit_expr(&mut self, node: &'ast Expr) {
        if self.problem.is_some() {
            return;
        }
        if self.depth >= 32 {
            self.problem = Some(error("L001", node.span().byte_range()));
            return;
        }
        self.depth += 1;
        syn::visit::visit_expr(self, node);
        self.depth -= 1;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ty {
    Never,
    Unknown,
    Param,
    Named(String, Vec<Ty>),
    Unit,
    Bool,
    Int(u64),
    // A length can be zero, unlike the positive integers accepted by read.
    Length,
    Text { find: bool, grep: bool },
    Error,
    File,
    Hit,
    Page,
    Duplicates,
    Pair(Box<Ty>, Box<Ty>),
    List(Box<Ty>, usize),
    Option(Box<Ty>),
    Result(Box<Ty>),
    Collector,
}

impl Ty {
    fn text(value: &str) -> Self {
        let find = crate::actions::valid("find", &serde_json::json!({"glob":value}).to_string());
        let grep = crate::actions::valid("grep", &serde_json::json!({"query":value}).to_string());
        Self::Text { find, grep }
    }

    fn unify(&self, rhs: &Self) -> Option<Self> {
        use Ty::*;
        if self == rhs {
            return Some(self.clone());
        }
        Some(match (self, rhs) {
            (Never | Unknown, t) | (t, Never | Unknown) => t.clone(),
            (Int(a), Int(b)) => Int(*a.max(b)),
            (Length, Int(_)) | (Int(_), Length) => Length,
            (Text { find: a, grep: b }, Text { find: c, grep: d }) => Text {
                find: *a && *c,
                grep: *b && *d,
            },
            (Named(name, a), Named(other, b)) if name == other && a.len() == b.len() => Named(
                name.clone(),
                a.iter()
                    .zip(b)
                    .map(|(x, y)| x.unify(y))
                    .collect::<std::option::Option<_>>()?,
            ),
            (List(a, n), List(b, m)) => List(a.unify(b)?.into(), *n.max(m)),
            (Pair(a, b), Pair(c, d)) => Pair(a.unify(c)?.into(), b.unify(d)?.into()),
            (Option(a), Option(b)) => Option(a.unify(b)?.into()),
            (Result(a), Result(b)) => Result(a.unify(b)?.into()),
            _ => return None,
        })
    }

    // Alias expansion must remain bounded even in a program that will
    // subsequently fail ownership verification.
    fn bounded(&self, depth: usize, left: &mut usize) -> bool {
        if depth > 32 || *left == 0 {
            return false;
        }
        *left -= 1;
        match self {
            Self::Option(t) | Self::List(t, _) | Self::Result(t) => t.bounded(depth + 1, left),
            Self::Named(_, fields) => fields.iter().all(|t| t.bounded(depth + 1, left)),
            Self::Pair(a, b) => a.bounded(depth + 1, left) && b.bounded(depth + 1, left),
            _ => true,
        }
    }

    // A collector nested inside another value can also own pending results.
    fn may_hide_result(&self) -> bool {
        self.contains_result(true)
    }

    fn contains_result(&self, collector_results: bool) -> bool {
        let pending = |ty: &Self| ty.contains_result(collector_results);
        match self {
            Self::Result(_) => true,
            Self::Collector => collector_results,
            Self::Option(t) | Self::List(t, _) => pending(t),
            Self::Named(_, fields) => fields.iter().any(pending),
            Self::Pair(a, b) => pending(a) || pending(b),
            _ => false,
        }
    }

    fn concrete(&self) -> bool {
        match self {
            Self::Unknown | Self::Never => false,
            Self::Option(t) | Self::List(t, _) | Self::Result(t) => t.concrete(),
            Self::Named(_, fields) => fields.iter().all(Self::concrete),
            Self::Pair(a, b) => a.concrete() && b.concrete(),
            _ => true,
        }
    }

    fn copyable(&self) -> bool {
        matches!(self, Self::Bool | Self::Int(_) | Self::Length)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Owned,
    Mutable,
    Shared,
}

#[derive(Clone, Copy)]
struct Binding {
    reg: Reg,
    access: Access,
}

struct Loop {
    header: usize,
    first: Reg,
    pending_results: bool,
    consumed_collector: bool,
    breaks: Vec<usize>,
}

#[derive(Default)]
struct Builder<'a> {
    items: items::Items<'a>,
    payloads: super::Payloads,
    used_payload: bool,
    // Only a saved program with an explicit host binding may consume this.
    query_alias: Option<&'a str>,
    // The host validates this literal against the pinned output schema.
    query_field: Option<String>,
    // Only an Inspector invocation may use its active trace handle.
    inspector_trace: Option<&'a str>,
    #[cfg(all(feature = "deepseek", target_os = "linux"))]
    catalog: Option<&'a [crate::program::import::ToolSummary]>,
    #[cfg(all(feature = "deepseek", target_os = "linux"))]
    used_catalog: bool,
    calls: Vec<functions::Call>,
    expansions: usize,
    expr_depth: usize,
    // Earlier registers are captures. The item and all later slots belong
    // to just this invocation and may be consumed.
    callback_first: Option<Reg>,
    profile: ir::Profile,
    code: Vec<Op>,
    origins: Vec<Range<usize>>,
    origin: Range<usize>,
    types: Vec<Ty>,
    names: HashMap<String, Binding>,
    parts: HashMap<Reg, Vec<(String, Reg)>>,
    // Shared arguments already evaluated while lowering later arguments.
    loans: Vec<Reg>,
    loops: Vec<Loop>,
    cost: Cost,
    collector: Option<(usize, Ty)>,
}

// A session can pair metadata with a separately authorized Inspector.
// Neither catalog path carries an imported invocation callback.
enum Context<'a> {
    Plain,
    #[cfg(any(test, all(feature = "deepseek", target_os = "linux")))]
    Query(&'a str),
    Inspector(&'a str),
    #[cfg(all(feature = "deepseek", target_os = "linux"))]
    Catalog(&'a [crate::program::import::ToolSummary]),
    #[cfg(all(feature = "deepseek", target_os = "linux"))]
    SessionCatalog(&'a [crate::program::import::ToolSummary], Option<&'a str>),
}

#[cfg(test)]
pub(crate) fn compile(source: &str) -> Result<Image> {
    compile_with_payloads(source, super::Payloads::new())
}

pub(crate) fn compile_with_payloads(source: &str, payloads: super::Payloads) -> Result<Image> {
    compile_with_payload_usage(source, payloads).map(|(image, _)| image)
}

pub(crate) fn compile_with_payload_usage(
    source: &str,
    payloads: super::Payloads,
) -> Result<(Image, bool)> {
    compile_context(source, payloads, Context::Plain).map(|(image, used, _)| (image, used))
}

#[cfg(any(test, all(feature = "deepseek", target_os = "linux")))]
pub(crate) fn compile_bound(
    source: &str,
    payloads: super::Payloads,
    query_alias: Option<&str>,
) -> Result<(Image, Option<String>)> {
    compile_context(
        source,
        payloads,
        query_alias.map_or(Context::Plain, Context::Query),
    )
    .map(|(image, _, field)| (image, field))
}

#[cfg(all(feature = "deepseek", target_os = "linux"))]
pub(crate) fn compile_catalog(
    source: &str,
    tools: &[crate::program::import::ToolSummary],
) -> Result<Image> {
    compile_context(source, super::Payloads::new(), Context::Catalog(tools))
        .map(|(image, _, _)| image)
}

#[cfg(all(feature = "deepseek", target_os = "linux"))]
pub(crate) fn compile_session_catalog(
    source: &str,
    payloads: super::Payloads,
    trace: Option<&str>,
    catalog: &crate::program::import::Catalog,
) -> Result<Image> {
    compile_context(
        source,
        payloads,
        Context::SessionCatalog(&catalog.tools, trace),
    )
    .map(|(image, _, _)| image)
}

pub(crate) fn compile_inspector(
    source: &str,
    payloads: super::Payloads,
    trace: &str,
) -> Result<Image> {
    compile_context(source, payloads, Context::Inspector(trace)).map(|(image, _, _)| image)
}

fn compile_context(
    source: &str,
    payloads: super::Payloads,
    context: Context<'_>,
) -> Result<(Image, bool, Option<String>)> {
    if source.len() > 8192 {
        return Err(error("L001", 0..source.len()));
    }
    let tokens = source
        .parse::<TokenStream>()
        .map_err(|e| error("P001", e.span().byte_range()))?;
    preflight(tokens.clone(), 1, &mut 1024, false)?;
    // Accept a Rust block body as well as an explicitly braced block.
    // Parsing the original token stream keeps source bytes and spans intact.
    let braced = matches!(tokens.clone().into_iter().next(), Some(TokenTree::Group(g))
        if g.delimiter() == proc_macro2::Delimiter::Brace);
    let mut block = if braced {
        syn::parse2::<Block>(tokens)
    } else {
        Block::parse_within.parse2(tokens).map(|stmts| Block {
            brace_token: Default::default(),
            stmts,
        })
    }
    .map_err(|e| {
        // A bare body has no closing brace. At EOF syn uses the synthetic
        // call site (0..0). Lexing errors above can genuinely point at zero.
        let range = e.span().byte_range();
        if !braced && range == (0..0) {
            error("P001", source.len()..source.len())
        } else {
            error("P001", range)
        }
    })?;
    let mut shape = Shape::default();
    shape.visit_block(&block);
    if let Some(e) = shape.problem {
        return Err(e);
    }
    let count = block
        .stmts
        .iter()
        .take_while(|s| matches!(s, Stmt::Item(_)))
        .count();
    let declarations: Vec<_> = block.stmts.drain(..count).collect();
    let mut b = Builder {
        items: items::Items::parse(&declarations)?,
        payloads,
        origin: block.span().byte_range(),
        ..Builder::default()
    };
    match context {
        Context::Plain => {}
        Context::Inspector(trace) => b.inspector_trace = Some(trace),
        #[cfg(any(test, all(feature = "deepseek", target_os = "linux")))]
        Context::Query(alias) => b.query_alias = Some(alias),
        #[cfg(all(feature = "deepseek", target_os = "linux"))]
        Context::Catalog(tools) => b.catalog = Some(tools),
        #[cfg(all(feature = "deepseek", target_os = "linux"))]
        Context::SessionCatalog(tools, trace) => {
            b.catalog = Some(tools);
            b.inspector_trace = trace;
        }
    }
    let query_alias = b.query_alias;
    let shared = b.check_helpers()?;
    let result = b.block(&block)?;
    #[cfg(all(feature = "deepseek", target_os = "linux"))]
    if matches!(context, Context::Catalog(_)) && !b.used_catalog {
        return Err(b.err("S001"));
    }
    let page_info = b.code.iter().any(Op::reads_page_info);
    let bounded_find = b.code.iter().any(Op::uses_bounded_find);
    if query_alias.is_some() {
        if b.query_alias.is_some() {
            return Err(b.err("S001"));
        }
        b.profile = if b.code.iter().any(|op| matches!(op, Op::ImportList(_))) {
            ir::Profile::ImportListV1
        } else if bounded_find {
            ir::Profile::ImportQueryV3
        } else if page_info {
            ir::Profile::ImportQueryV2
        } else {
            ir::Profile::ImportQueryV1
        };
    } else if b.code.iter().any(|op| op.inspector_handle().is_some()) {
        b.profile = if bounded_find {
            ir::Profile::InspectorV3
        } else if page_info {
            ir::Profile::InspectorV2
        } else {
            ir::Profile::InspectorV1
        };
    } else if bounded_find {
        b.profile = ir::Profile::BoundedFindV1;
    } else if page_info {
        b.profile = ir::Profile::PageInfoV1;
    } else if b.code.iter().any(|op| matches!(op, Op::Compare(..))) {
        b.profile = ir::Profile::OrderedV1;
    } else if b.code.iter().any(|op| matches!(op, Op::Peek { .. })) {
        b.profile = ir::Profile::BorrowedV1;
    } else if b.code.iter().any(|op| matches!(op, Op::Index { .. })) {
        b.profile = ir::Profile::IndexedV1;
    } else if b.code.iter().any(Op::continues_read) {
        b.profile = ir::Profile::ContinuationsV1;
    } else if b.code.iter().any(|op| matches!(op, Op::FoldNext { .. })) {
        b.profile = ir::Profile::FoldsV1;
    } else if b.code.iter().any(Op::lists_directory) {
        b.profile = ir::Profile::ListingV1;
    } else if b.code.iter().any(Op::lists_hits) {
        b.profile = ir::Profile::MatchesV1;
    } else if b.code.iter().any(|op| matches!(op, Op::Measure { .. })) {
        b.profile = ir::Profile::LengthsV1;
    } else if !b.payloads.is_empty() {
        b.profile = ir::Profile::InputsV1;
    } else if b.code.iter().any(|op| match op {
        Op::Call(_, requests) => requests
            .iter()
            .any(|r| matches!(r, Request::File(_) | Request::ReadAt(..))),
        _ => false,
    }) {
        b.profile = ir::Profile::ExactV1;
    } else if b.code.iter().any(|op| matches!(op, Op::Append(..))) {
        b.profile = ir::Profile::ClosuresV1;
    } else if shared {
        b.profile = ir::Profile::SharedV1;
    } else if count > 0 {
        b.profile = ir::Profile::NamedV1;
    }
    let Ty::Result(output) = b.ty(result) else {
        return Err(b.err("T003"));
    };
    if !explicit_result(&block) || output.contains_result(b.collector_results()) {
        return Err(b.err("T003"));
    }
    if !output.concrete() {
        return Err(b.err("T001"));
    }
    if let Some((capacity, ty)) = &b.collector {
        if !ty.concrete() {
            return Err(b.err("T001"));
        }
        if b.cost.pushes > *capacity {
            return Err(b.err("T008"));
        }
    }
    b.emit(Op::Return(result));
    if !b.profile.closures() {
        b.cost.constant_bytes = 0;
    } else if b.cost.constant_bytes > ir::MAX_OWNED {
        return Err(b.err("T008"));
    }
    let must_handle = b.verify_moves()?;
    let image = Image::seal(
        source,
        b.payloads,
        b.profile,
        must_handle,
        b.code,
        b.origins,
        b.cost,
    )
    .ok_or_else(|| error("V001", 0..source.len()))?;
    Ok((image, b.used_payload, b.query_field))
}

// A naked awaited request is a Result too, but returning it directly would
// bypass the profile's explicit handling requirement.
fn explicit_result(block: &Block) -> bool {
    fn tail(expr: &Expr) -> bool {
        match expr {
            Expr::Call(call) => matches!(simple(&call.func).as_deref(), Some("Ok" | "Err")),
            Expr::Return(_) => true,
            Expr::Paren(p) => tail(&p.expr),
            Expr::Block(b) => explicit_result(&b.block),
            Expr::If(i) => {
                explicit_result(&i.then_branch)
                    && i.else_branch.as_ref().is_some_and(|(_, no)| tail(no))
            }
            Expr::Match(m) => m.arms.iter().all(|arm| tail(&arm.body)),
            _ => false,
        }
    }
    matches!(block.stmts.last(),Some(Stmt::Expr(e,None)) if tail(e))
}

fn simple(expr: &Expr) -> Option<String> {
    if let Expr::Path(p) = expr
        && p.qself.is_none()
    {
        return p.path.get_ident().map(ToString::to_string);
    }
    None
}

impl Builder<'_> {
    fn collector_results(&self) -> bool {
        self.collector
            .as_ref()
            .is_some_and(|(_, ty)| ty.may_hide_result())
    }

    fn verify_moves(&self) -> Result<Vec<bool>> {
        if self.code.len() > 4096
            || self.types.len() > ir::MAX_REGISTERS
            || self.cost.children > 32
            || self.cost.fuel > 100_000
        {
            return Err(self.err("T008"));
        }
        let collector_results = self.collector_results();
        let mut must_handle = self
            .types
            .iter()
            .map(|ty| ty.contains_result(collector_results))
            .collect::<Vec<_>>();
        // A for-loop owns a private cursor. Each Next transfers the
        // obligation to the item. Break and helper returns are checked
        // separately so an explicit Err can still leave the loop.
        for op in &self.code {
            if let Op::Next(_, list, _) = *op {
                must_handle[list] = false;
            }
        }
        ir::ownership(&self.code, &must_handle)
            .map_err(|(pc, code)| error(code, self.origins[pc].clone()))?;
        Ok(must_handle)
    }
    fn err(&self, code: &'static str) -> Diagnostic {
        error(code, self.origin.clone())
    }
    fn ty(&self, r: Reg) -> &Ty {
        &self.types[r]
    }
    fn reg(&mut self, ty: Ty) -> Reg {
        let r = self.types.len();
        self.types.push(ty);
        r
    }
    fn emit(&mut self, op: Op) -> usize {
        let pc = self.code.len();
        self.cost.constant_bytes = self
            .cost
            .constant_bytes
            .saturating_add(op.constant_bytes(&self.payloads));
        self.code.push(op);
        self.origins.push(self.origin.clone());
        self.cost.fuel = self.cost.fuel.saturating_add(1);
        pc
    }
    fn unit(&mut self) -> Reg {
        let r = self.reg(Ty::Unit);
        self.emit(Op::Unit(r));
        r
    }
    fn block(&mut self, block: &Block) -> Result<Reg> {
        let saved = self.names.clone();
        let mut tail = None;
        for (index, stmt) in block.stmts.iter().enumerate() {
            self.origin = stmt.span().byte_range();
            if tail.is_some() {
                return Err(self.err("S001"));
            }
            match stmt {
                Stmt::Local(local) => {
                    let init = local.init.as_ref().ok_or_else(|| self.err("S001"))?;
                    let value = self.expr(&init.expr)?;
                    if self.ty(value) == &Ty::Never {
                        return Err(self.err("S001"));
                    }
                    if let Some((_, otherwise)) = &init.diverge {
                        self.let_else(&local.pat, value, otherwise)?;
                    } else {
                        self.bind(&local.pat, value)?;
                    }
                }
                Stmt::Expr(expr, semi) => {
                    let value = self.expr(expr)?;
                    if self.ty(value) == &Ty::Never
                        || (semi.is_none() && index + 1 == block.stmts.len())
                    {
                        tail = Some(value);
                    } else {
                        self.emit(Op::Drop(value));
                    }
                }
                _ => return Err(self.err("S001")),
            }
        }
        self.names = saved;
        Ok(tail.unwrap_or_else(|| self.unit()))
    }

    fn bind(&mut self, pat: &Pat, r: Reg) -> Result<()> {
        self.bind_part(pat, r, &mut HashSet::new())
    }

    fn bind_name(
        &mut self,
        p: &syn::PatIdent,
        reg: Reg,
        access: Access,
        names: &mut HashSet<String>,
    ) -> Result<()> {
        if p.by_ref.is_some() || p.subpat.is_some() || p.ident == "kaji" || p.ident == "None" {
            return Err(error("S001", p.span().byte_range()));
        }
        let name = p.ident.to_string();
        if !names.insert(name.clone()) {
            return Err(error("N002", p.ident.span().byte_range()));
        }
        if access != Access::Shared {
            self.bind_fields(reg)?;
        }
        self.names.insert(name, Binding { reg, access });
        Ok(())
    }

    fn bind_part(&mut self, pat: &Pat, r: Reg, names: &mut HashSet<String>) -> Result<()> {
        match pat {
            Pat::Ident(p) => {
                let access = match p.mutability {
                    None => Access::Owned,
                    Some(_) if self.ty(r) == &Ty::Collector => Access::Mutable,
                    Some(_) => return Err(self.err("S001")),
                };
                self.bind_name(p, r, access, names)?;
            }
            Pat::Wild(_) => {
                if self.ty(r).contains_result(self.collector_results()) {
                    return Err(error("T003", pat.span().byte_range()));
                }
                self.emit(Op::Drop(r));
            }
            Pat::Struct(p) => self.bind_record(p, r, names)?,
            Pat::Tuple(p) if p.elems.len() == 2 => {
                let Ty::Pair(a, b) = self.ty(r).clone() else {
                    return Err(self.err("T002"));
                };
                let (a, b) = (self.reg(*a), self.reg(*b));
                self.emit(Op::Split(a, b, r));
                self.bind_part(&p.elems[0], a, names)?;
                self.bind_part(&p.elems[1], b, names)?;
            }
            _ => return Err(error("S001", pat.span().byte_range())),
        }
        Ok(())
    }

    // Resolve only a literal key from this program's pinned input map.
    fn payload(&mut self, call: &syn::ExprMethodCall) -> Result<(String, &str)> {
        if simple(&call.receiver).as_deref() == Some("kaji")
            && call.turbofish.is_none()
            && call.args.len() == 1
            && let Expr::Lit(lit) = &call.args[0]
            && let Lit::Str(key) = &lit.lit
            && key.suffix().is_empty()
        {
            let name = key.value();
            if let Some(value) = self.payloads.get(&name) {
                self.used_payload = true;
                return Ok((name, value));
            }
        }
        Err(error("T010", call.span().byte_range()))
    }

    fn comparison_operand(&mut self, expr: &Expr) -> Result<Option<Reg>> {
        if matches!(expr, Expr::Lit(syn::ExprLit { lit: Lit::Int(i), .. }) if i.suffix().is_empty() && i.base10_digits() == "0")
        {
            return Ok(None);
        }
        let reg = self.expr(expr)?;
        if !matches!(self.ty(reg), Ty::Int(_) | Ty::Length) {
            return Err(error("T002", expr.span().byte_range()));
        }
        Ok(Some(reg))
    }

    fn expr(&mut self, expr: &Expr) -> Result<Reg> {
        if self.expr_depth >= 32 || self.types.len() >= ir::MAX_REGISTERS || self.code.len() >= 4096
        {
            return Err(error("T008", expr.span().byte_range()));
        }
        self.expr_depth += 1;
        let saved = std::mem::replace(&mut self.origin, expr.span().byte_range());
        let result = self.lower(expr).and_then(|r| {
            if self.ty(r).bounded(0, &mut 256) {
                Ok(r)
            } else {
                Err(self.err("T008"))
            }
        });
        self.expr_depth -= 1;
        self.origin = saved;
        result
    }
    fn read_local(&mut self, src: Reg) -> Result<Reg> {
        if self.callback_first.is_some_and(|first| src < first) && !self.ty(src).copyable() {
            return Err(self.err("T007"));
        }
        let dst = self.reg(self.ty(src).clone());
        let op = if let Some(mut fields) = self.parts.get(&src).cloned() {
            for (_, child) in &mut fields {
                if self.loans.contains(child) {
                    return Err(self.err("T005"));
                }
                if self.parts.contains_key(child) {
                    *child = self.read_local(*child)?;
                }
            }
            Op::Record(dst, fields)
        } else if self.ty(src).copyable() {
            Op::Copy(dst, src)
        } else if self.loans.contains(&src) {
            return Err(self.err("T005"));
        } else {
            Op::Move(dst, src)
        };
        self.emit(op);
        Ok(dst)
    }

    fn lower(&mut self, expr: &Expr) -> Result<Reg> {
        // An inlined named helper retains its own return target and its
        // existing effect checks. A callback has no exit into its caller.
        if self.callback_first.is_some()
            && self.calls.is_empty()
            && matches!(
                expr,
                Expr::Await(_)
                    | Expr::Try(_)
                    | Expr::Break(_)
                    | Expr::Continue(_)
                    | Expr::Return(_)
                    | Expr::ForLoop(_)
            )
        {
            return Err(self.err("T006"));
        }
        match expr {
            Expr::Closure(_) => Err(self.err("T006")),
            Expr::Paren(p) => self.expr(&p.expr),
            Expr::Block(b) if b.label.is_none() => self.block(&b.block),
            Expr::Lit(l) => match &l.lit {
                Lit::Bool(v) => {
                    let r = self.reg(Ty::Bool);
                    self.emit(Op::Bool(r, v.value));
                    Ok(r)
                }
                Lit::Int(v) if v.suffix().is_empty() => {
                    let n = v.base10_parse::<u64>().map_err(|_| self.err("T008"))?;
                    if !(1..=65535).contains(&n) {
                        return Err(self.err("T008"));
                    }
                    let r = self.reg(Ty::Int(n));
                    self.emit(Op::Int(r, n));
                    Ok(r)
                }
                Lit::Str(v) if v.suffix().is_empty() => {
                    let s = v.value();
                    let r = self.reg(Ty::text(&s));
                    self.emit(Op::Text(r, s));
                    Ok(r)
                }
                _ => Err(self.err("S001")),
            },
            Expr::Struct(s) => self.record(s),
            Expr::Field(f) => self.field(f),
            Expr::Reference(_) => Err(self.err("T005")),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => {
                let src = self.shared_name(&u.expr)?;
                if !self.ty(src).copyable() {
                    return Err(self.err("T005"));
                }
                self.read_local(src)
            }
            Expr::Path(p) if p.qself.is_none() && p.path.segments.len() == 2 => {
                self.variant(&p.path, None)
            }
            Expr::Path(_) => {
                let name = simple(expr).ok_or_else(|| self.err("S001"))?;
                if name == "None" {
                    let r = self.reg(Ty::Option(Ty::Unknown.into()));
                    self.emit(Op::Wrap(r, Tag::None, None));
                    return Ok(r);
                }
                let binding = self.names.get(&name).ok_or_else(|| self.err("N001"))?;
                if binding.access == Access::Shared {
                    return Err(self.err("T005"));
                }
                self.read_local(binding.reg)
            }
            Expr::Tuple(t) if t.elems.is_empty() => Ok(self.unit()),
            Expr::Tuple(t) if t.elems.len() == 2 => {
                let a = self.expr(&t.elems[0])?;
                let b = self.expr(&t.elems[1])?;
                let r = self.reg(Ty::Pair(
                    self.ty(a).clone().into(),
                    self.ty(b).clone().into(),
                ));
                self.emit(Op::Pair(r, a, b));
                Ok(r)
            }
            Expr::Array(a) if (1..=32).contains(&a.elems.len()) => {
                let mut item = Ty::Unknown;
                let mut regs = Vec::new();
                for e in &a.elems {
                    let r = self.expr(e)?;
                    item = item.unify(self.ty(r)).ok_or_else(|| self.err("T002"))?;
                    regs.push(r);
                }
                let r = self.reg(Ty::List(item.into(), regs.len()));
                self.emit(Op::Array(r, regs));
                Ok(r)
            }
            Expr::Call(c) if !matches!(simple(&c.func).as_deref(), Some("Ok" | "Err" | "Some")) => {
                self.call(c)
            }
            Expr::Call(c) if c.args.len() == 1 => {
                let src = self.expr(&c.args[0])?;
                let ty = self.ty(src).clone();
                let (tag, wrapped) = match simple(&c.func).as_deref() {
                    Some("Ok") => (Tag::Ok, Ty::Result(ty.into())),
                    Some("Err") if matches!(ty, Ty::Error | Ty::Text { .. }) => {
                        (Tag::Err, Ty::Result(Ty::Unknown.into()))
                    }
                    Some("Some") => (Tag::Some, Ty::Option(ty.into())),
                    _ => return Err(self.err("S001")),
                };
                let r = self.reg(wrapped);
                self.emit(Op::Wrap(r, tag, Some(src)));
                Ok(r)
            }
            Expr::Binary(b) if matches!(b.op, syn::BinOp::Eq(_) | syn::BinOp::Ne(_)) => {
                let left = self.expr(&b.left)?;
                let right = self.expr(&b.right)?;
                if !matches!(
                    self.ty(left),
                    Ty::Bool | Ty::Int(_) | Ty::Length | Ty::Text { .. }
                ) || self.ty(left).unify(self.ty(right)).is_none()
                {
                    return Err(self.err("T002"));
                }
                let dst = self.reg(Ty::Bool);
                self.emit(Op::Equal(
                    dst,
                    left,
                    right,
                    matches!(b.op, syn::BinOp::Ne(_)),
                ));
                Ok(dst)
            }
            Expr::Binary(b) => {
                let relation = match b.op {
                    syn::BinOp::Lt(_) => ir::Relation::Lt,
                    syn::BinOp::Le(_) => ir::Relation::Le,
                    syn::BinOp::Gt(_) => ir::Relation::Gt,
                    syn::BinOp::Ge(_) => ir::Relation::Ge,
                    _ => return Err(self.err("S001")),
                };
                let left = self.comparison_operand(&b.left)?;
                let right = self.comparison_operand(&b.right)?;
                let dst = self.reg(Ty::Bool);
                self.emit(Op::Compare(dst, left, relation, right));
                Ok(dst)
            }
            Expr::Await(_) if !self.calls.is_empty() => Err(self.err("S001")),
            Expr::Await(_) if !self.loans.is_empty() => Err(self.err("T005")),
            Expr::Await(a) => self.awaited(&a.base),
            Expr::Try(t) => self.propagate(&t.expr),
            Expr::MethodCall(c) if c.method == "sdk_search" => self.sdk_search(c),
            #[cfg(all(feature = "deepseek", target_os = "linux"))]
            Expr::MethodCall(c)
                if c.method == "tool_search"
                    || c.method == "tool_input"
                    || c.method == "tool_output"
                    || c.method == "tool_digest" =>
            {
                self.catalog_expression(c)
            }
            Expr::MethodCall(c) if c.method == "payload" => {
                let (name, value) = self.payload(c)?;
                let ty = Ty::text(value);
                let dst = self.reg(ty);
                self.emit(Op::Payload(dst, name));
                Ok(dst)
            }
            Expr::MethodCall(c)
                if (c.method == "is_empty" || c.method == "len")
                    && c.args.is_empty()
                    && c.turbofish.is_none() =>
            {
                let binding = self
                    .local_place(&c.receiver)?
                    .ok_or_else(|| error("T005", c.receiver.span().byte_range()))?;
                let src = binding.reg;
                if !matches!(self.ty(src), Ty::Text { .. } | Ty::List(..) | Ty::Collector) {
                    return Err(self.err("T002"));
                }
                let empty = c.method == "is_empty";
                let dst = self.reg(if empty { Ty::Bool } else { Ty::Length });
                if empty && binding.access == Access::Shared {
                    self.emit(Op::IsEmpty(dst, src));
                } else {
                    self.emit(Op::Measure { dst, src, empty });
                }
                Ok(dst)
            }
            Expr::MethodCall(c) if c.method == "fold" => self.fold(c),
            Expr::MethodCall(c) if c.method == "nth" => self.index(c, control::Selection::Take),
            Expr::MethodCall(c)
                if c.method == "copied"
                    && c.args.is_empty()
                    && c.turbofish.is_none()
                    && let Expr::MethodCall(get) = &*c.receiver
                    && get.method == "get" =>
            {
                self.index(get, control::Selection::Copy)
            }
            Expr::MethodCall(c) if c.method == "get" || c.method == "copied" => {
                Err(error("T011", c.method.span().byte_range()))
            }
            Expr::MethodCall(_) => Err(self.err("A001")),
            Expr::If(i) => self.conditional(i),
            Expr::ForLoop(f) if f.label.is_none() => self.iterate(f),
            Expr::Match(m) => self.dispatch(m),
            Expr::Break(b) if b.label.is_none() && b.expr.is_none() => self.transfer(true),
            Expr::Continue(c) if c.label.is_none() => self.transfer(false),
            Expr::Return(r) => {
                let expr = r.expr.as_ref().ok_or_else(|| self.err("T003"))?;
                let error_exit =
                    matches!(&**expr, Expr::Call(c) if simple(&c.func).as_deref()==Some("Err"));
                if !error_exit
                    && (self.calls.is_empty() || self.loops.iter().any(|l| l.pending_results))
                {
                    return Err(self.err("T003"));
                }
                let value = self.expr(expr)?;
                if self.calls.is_empty() {
                    self.emit(Op::Return(value));
                } else {
                    self.helper_return(value)?;
                }
                Ok(self.reg(Ty::Never))
            }
            _ => Err(self.err("S001")),
        }
    }
}
