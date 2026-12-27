//! Fixed offline compiler experiment. No untrusted input or ambient guest I/O.
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, &'static str>;
const SOURCE: &str = r#"const page = await pi.read({path:"tests/cli.rs", offset:28, limit:3})
return page.lines"#;
const PREFIX: &str = "async function guest(){\n";
// The guest requests a fixed line in the recorded CLI fixture.
const FILE: &str = include_str!("../../../../../tests/fixtures/inspect/repo/tests/cli.rs");

#[derive(Clone, Debug)]
struct Read {
    path: String,
    offset: usize,
    limit: usize,
}

fn integer(value: &Expression<'_>, max: usize) -> Result<usize> {
    let Expression::NumericLiteral(n) = value else {
        return Err("expected number");
    };
    if n.value.fract() != 0.0 || !(1.0..=max as f64).contains(&n.value) {
        return Err("out of range");
    }
    Ok(n.value as usize)
}

fn check_read(expr: &Expression<'_>) -> Result<Read> {
    let Expression::AwaitExpression(wait) = expr else {
        return Err("expected await");
    };
    let Expression::CallExpression(call) = &wait.argument else {
        return Err("expected call");
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return Err("static tool required");
    };
    if !matches!(&member.object,Expression::Identifier(i) if i.name=="pi")
        || member.property.name != "read"
        || call.type_arguments.is_some()
        || call.optional
        || member.optional
    {
        return Err("unknown tool");
    }
    let [Argument::ObjectExpression(obj)] = call.arguments.as_slice() else {
        return Err("expected record");
    };
    let mut fields = BTreeMap::new();
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(field) = prop else {
            return Err("plain fields only");
        };
        let PropertyKey::StaticIdentifier(key) = &field.key else {
            return Err("static key required");
        };
        if fields.insert(key.name.as_str(), &field.value).is_some() {
            return Err("duplicate field");
        }
    }
    let Some(Expression::StringLiteral(path)) = fields.remove("path") else {
        return Err("expected path string");
    };
    let offset = integer(fields.remove("offset").ok_or("missing offset")?, 10000)?;
    let limit = integer(fields.remove("limit").ok_or("missing limit")?, 8)?;
    if !fields.is_empty() {
        return Err("extra field");
    }
    Ok(Read {
        path: path.value.as_str().ok_or("invalid unicode")?.to_owned(),
        offset,
        limit,
    })
}

struct Checked {
    reads: Vec<(usize, Read)>,
    selected: usize,
}

fn check(source: &str) -> Result<Checked> {
    if source.len() > 4096 {
        return Err("source limit");
    }
    let arena = Allocator::default();
    let wrapped = format!("{PREFIX}{source}\n}}");
    let parsed = Parser::new(&arena, &wrapped, SourceType::ts().with_module(true)).parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        return Err("syntax");
    }
    let program = &parsed.program;
    if !SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(program)
        .diagnostics
        .is_empty()
    {
        return Err("early error");
    }
    let [Statement::FunctionDeclaration(fun)] = program.body.as_slice() else {
        return Err("wrapper");
    };
    let body = fun.body.as_ref().ok_or("missing body")?;
    if !body.directives.is_empty() || body.span.end as usize != wrapped.len() {
        return Err("wrapper");
    }
    let Some((Statement::ReturnStatement(ret), decls)) = body.statements.split_last() else {
        return Err("expected return");
    };
    if decls.len() > 4 {
        return Err("call limit");
    }
    let mut locals = BTreeMap::new();
    let mut reads = vec![];
    for stmt in decls {
        let Statement::VariableDeclaration(decl) = stmt else {
            return Err("unsupported statement");
        };
        let [var] = decl.declarations.as_slice() else {
            return Err("one binding required");
        };
        if decl.kind != VariableDeclarationKind::Const
            || decl.declare
            || var.type_annotation.is_some()
            || var.definite
        {
            return Err("expected inferred const");
        }
        let BindingPattern::BindingIdentifier(id) = &var.id else {
            return Err("expected name");
        };
        if id.name == "pi" || locals.insert(id.name.as_str(), reads.len()).is_some() {
            return Err("invalid binding");
        }
        let read = check_read(var.init.as_ref().ok_or("missing initializer")?)?;
        reads.push((var.span.start as usize - PREFIX.len(), read));
    }
    let Some(Expression::StaticMemberExpression(field)) = &ret.argument else {
        return Err("expected projection");
    };
    let Expression::Identifier(id) = &field.object else {
        return Err("expected local");
    };
    let selected = *locals.get(id.name.as_str()).ok_or("unbound local")?;
    if field.property.name != "lines" || field.optional {
        return Err("unknown page field");
    }
    Ok(Checked { reads, selected })
}

#[derive(Debug)]
enum Op {
    Read { at: usize, args: Read },
    Lines(usize),
    Return,
}

fn compile(checked: Checked) -> Vec<Op> {
    let mut ops: Vec<_> = checked
        .reads
        .into_iter()
        .map(|(at, args)| Op::Read { at, args })
        .collect();
    ops.extend([Op::Lines(checked.selected), Op::Return]);
    ops
}

struct Verified(Vec<Op>);
fn verify(ops: Vec<Op>) -> Result<Verified> {
    let [reads @ .., Op::Lines(index), Op::Return] = ops.as_slice() else {
        return Err("invalid tail");
    };
    if *index >= reads.len()
        || reads.len() > 4
        || !reads.iter().all(|op| {
            matches!(op,Op::Read{args,..}
        if (1..=8).contains(&args.limit) && (1..=10000).contains(&args.offset))
        })
    {
        return Err("invalid program");
    }
    Ok(Verified(ops))
}

#[derive(Default)]
struct Host {
    allowed: bool,
    receipts: Vec<usize>,
}

impl Host {
    fn read(&mut self, at: usize, args: &Read) -> Result<Vec<String>> {
        if !self.allowed || args.path != "tests/cli.rs" {
            return Err("denied");
        }
        let page = FILE
            .lines()
            .skip(args.offset - 1)
            .take(args.limit)
            .map(str::to_owned)
            .collect();
        self.receipts.push(at);
        Ok(page)
    }
}

fn execute(code: Verified, host: &mut Host, mut fuel: usize) -> Result<Vec<String>> {
    let mut pages = vec![];
    let mut output = None;
    for op in code.0 {
        fuel = fuel.checked_sub(1).ok_or("fuel")?;
        match op {
            Op::Read { at, args } => pages.push(host.read(at, &args)?),
            Op::Lines(index) => output = Some(std::mem::take(&mut pages[index])),
            Op::Return => return output.ok_or("missing result"),
        }
    }
    Err("missing return")
}

fn run(source: &str, host: &mut Host, fuel: usize) -> Result<Vec<String>> {
    execute(verify(compile(check(source)?))?, host, fuel)
}

fn main() -> Result<()> {
    let mut host = Host {
        allowed: true,
        ..Host::default()
    };
    for line in run(SOURCE, &mut host, 8)? {
        println!("{line}")
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn host() -> Host {
        Host {
            allowed: true,
            ..Host::default()
        }
    }

    #[test]
    fn project_selected_page_in_source_order() {
        let mut h = host();
        let src = format!(
            "const other = await pi.read({{path:'tests/cli.rs',offset:1,limit:1}})\n{SOURCE}"
        );
        let lines = run(&src, &mut h, 4).unwrap();
        assert!(lines[0].contains("rejects_extra_arguments"));
        assert_eq!(h.receipts, [6, src.find("page").unwrap()]);
    }

    #[test]
    fn later_type_error_prevents_earlier_effect() {
        let mut h = host();
        let src = SOURCE.replace(
            "return",
            "const b = await pi.read({path:'tests/cli.rs',offset:1,limit:'3'})\nreturn",
        );
        assert_eq!(run(&src, &mut h, 10), Err("expected number"));
        assert!(h.receipts.is_empty());
    }

    #[test]
    fn reject_invalid_source_and_unsupported_features() {
        let mut h = host();
        for src in [
            SOURCE.replace("limit:3", "limit:"),
            SOURCE.replace("limit:3", "limit:3,limit:2"),
            SOURCE.replace("limit:3", "limit:3,extra:true"),
            SOURCE.replace("limit:3", "limit:0"),
            SOURCE.replace("page.lines", "wrong.lines"),
            SOURCE.replace("page.lines", "page.text"),
            SOURCE.replace("pi.read", "pi.write"),
            SOURCE.replace("pi.read", "pi['read']"),
            SOURCE.replace("await ", ""),
            SOURCE.replace("page =", "pi ="),
            format!("{SOURCE}\n}}\nfunction f(){{"),
            format!("{SOURCE}\nwhile(true){{}}"),
        ] {
            assert!(run(&src, &mut h, 16).is_err(), "{src}");
        }
        assert!(h.receipts.is_empty());
    }

    #[test]
    fn recheck_grant_at_execution() {
        let program = verify(compile(check(SOURCE).unwrap())).unwrap();
        let mut h = Host::default();
        assert_eq!(execute(program, &mut h, 3), Err("denied"));
        assert!(h.receipts.is_empty());
    }

    #[test]
    fn verifier_rejects_corrupt_register_and_tail() {
        let mut ops = compile(check(SOURCE).unwrap());
        ops[1] = Op::Lines(9);
        assert!(verify(ops).is_err());
        assert!(verify(vec![Op::Return]).is_err());
    }

    #[test]
    fn exhausted_fuel_keeps_prior_receipt() {
        let mut h = host();
        assert_eq!(run(SOURCE, &mut h, 0), Err("fuel"));
        assert!(h.receipts.is_empty());
        assert_eq!(run(SOURCE, &mut h, 1), Err("fuel"));
        assert_eq!(h.receipts, [6]);
    }
}
