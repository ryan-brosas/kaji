//! Checked grep → read subset shared by the native guest and harness experiments.
use syn::{Expr, ExprLit, Lit, Pat, Stmt};

type Result<T> = std::result::Result<T, &'static str>;

fn named(expr: &Expr, name: &str) -> bool {
    matches!(expr,Expr::Path(p) if p.attrs.is_empty() && p.qself.is_none() && p.path.is_ident(name))
}

#[derive(Clone, Copy)]
enum Profile {
    Comparison,
    Interactive,
}

fn binding<'a>(
    stmt: &'a Stmt,
    method: &str,
    profile: Profile,
) -> Result<(String, &'a syn::ExprMethodCall)> {
    let Stmt::Local(local) = stmt else {
        return Err("expected let");
    };
    let Pat::Ident(id) = &local.pat else {
        return Err("expected binding");
    };
    let init = local.init.as_ref().ok_or("missing initializer")?;
    let Expr::Try(tried) = init.expr.as_ref() else {
        return Err("expected ?");
    };
    let expr = match (profile, tried.expr.as_ref()) {
        (Profile::Comparison, expr) => expr,
        (Profile::Interactive, Expr::Await(wait)) if wait.attrs.is_empty() => &wait.base,
        (Profile::Interactive, _) => return Err("expected .await"),
    };
    let Expr::MethodCall(call) = expr else {
        return Err("expected tool");
    };
    if !local.attrs.is_empty()
        || !id.attrs.is_empty()
        || id.by_ref.is_some()
        || id.mutability.is_some()
        || id.subpat.is_some()
        || id.ident == "kaji"
        || init.diverge.is_some()
        || !tried.attrs.is_empty()
        || !call.attrs.is_empty()
        || call.turbofish.is_some()
        || !named(&call.receiver, "kaji")
        || call.method != method
    {
        return Err("unsupported binding");
    }
    Ok((id.ident.to_string(), call))
}

// Typed two-operation plan. No guest code generation, macros or host Rust evaluation.
pub struct Plan {
    pub query: String,
    pub limit: u32,
}

/// The original backend comparison uses synchronous syntax.
pub fn compile(source: &str) -> Result<Plan> {
    check(source, Profile::Comparison)
}

/// The harness fixture requires an explicit suspension on both actions.
pub fn compile_interactive(source: &str) -> Result<Plan> {
    check(source, Profile::Interactive)
}

fn check(source: &str, profile: Profile) -> Result<Plan> {
    if source.len() > 1024 {
        return Err("source limit");
    }
    let block = syn::parse_str::<syn::Block>(source).map_err(|_| "syntax")?;
    let [first, second, Stmt::Expr(Expr::Call(ret), None)] = block.stmts.as_slice() else {
        return Err("unsupported block");
    };
    let (line, grep) = binding(first, "grep", profile)?;
    let (page, read) = binding(second, "read", profile)?;
    if grep.args.len() != 1
        || read.args.len() != 2
        || !ret.attrs.is_empty()
        || !named(&ret.func, "Ok")
        || ret.args.len() != 1
        || !named(&ret.args[0], &page)
        || !named(&read.args[0], &line)
        || line == page
    {
        return Err("invalid data flow");
    }
    let Expr::Lit(ExprLit {
        attrs,
        lit: Lit::Str(query),
        ..
    }) = &grep.args[0]
    else {
        return Err("expected string");
    };
    if !attrs.is_empty() || !query.suffix().is_empty() {
        return Err("invalid string");
    }
    let Expr::Lit(ExprLit {
        attrs,
        lit: Lit::Int(n),
        ..
    }) = &read.args[1]
    else {
        return Err("expected limit");
    };
    let limit = n.base10_parse::<u32>().map_err(|_| "integer")?;
    if !attrs.is_empty() || !matches!(n.suffix(), "" | "u32") || !(1..=8).contains(&limit) {
        return Err("invalid limit");
    }
    Ok(Plan {
        query: query.value(),
        limit,
    })
}
