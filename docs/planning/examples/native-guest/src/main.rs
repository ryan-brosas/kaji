//! Only fixed, trusted guest programs. The host owns the evidence.
use syn::{Expr, ExprLit, Lit, Pat, Stmt};

const SOURCE: &str = include_str!("../guest.rs");
const FILE: &str = include_str!("../../../../../tests/cli.rs");
const QUERY: &str = "fn rejects_extra_arguments";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
struct Host {
    revoked: bool,
    calls: Vec<&'static str>,
    page: Vec<&'static str>,
}

impl Host {
    fn grep(&mut self, query: &str) -> Result<u32> {
        if self.revoked || query != QUERY || !self.calls.is_empty() {
            return Err("grep denied");
        }
        self.calls.push("grep");
        FILE.lines()
            .position(|line| line.contains(query))
            .map(|n| n as u32 + 1)
            .ok_or("missing")
    }

    fn read(&mut self, line: u32, limit: u32) -> Result<u32> {
        if self.revoked || self.calls != ["grep"] || line == 0 || !(1..=8).contains(&limit) {
            return Err("read denied");
        }
        self.calls.push("read");
        self.page = FILE
            .lines()
            .skip(line as usize - 1)
            .take(limit as usize)
            .collect();
        Ok(1) // A single per-run page handle.
    }

    fn check(&self, handle: u32) {
        assert_eq!(handle, 1);
        assert_eq!(self.calls, ["grep", "read"]);
        assert_eq!(self.page.len(), 3);
        assert!(self.page[0].contains(QUERY));
        assert!(self.page[1].contains("Some(2)"));
    }
}

fn named(expr: &Expr, name: &str) -> bool {
    matches!(expr,Expr::Path(p) if p.attrs.is_empty() && p.qself.is_none() && p.path.is_ident(name))
}

fn binding<'a>(stmt: &'a Stmt, method: &str) -> Result<(String, &'a syn::ExprMethodCall)> {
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
    let Expr::MethodCall(call) = tried.expr.as_ref() else {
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
struct Plan {
    query: String,
    limit: u32,
}
fn compile(source: &str) -> Result<Plan> {
    if source.len() > 1024 {
        return Err("source limit");
    }
    let block = syn::parse_str::<syn::Block>(source).map_err(|_| "syntax")?;
    let [first, second, Stmt::Expr(Expr::Call(ret), None)] = block.stmts.as_slice() else {
        return Err("unsupported block");
    };
    let (line, grep) = binding(first, "grep")?;
    let (page, read) = binding(second, "read")?;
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

fn run(source: &str, host: &mut Host) -> Result<u32> {
    let plan = compile(source)?;
    let line = host.grep(&plan.query)?;
    host.read(line, plan.limit)
}

fn main() -> Result<()> {
    let mut host = Host::default();
    let handle = run(SOURCE, &mut host)?;
    host.check(handle);
    println!("{}", host.page.join("\n"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_block() {
        let mut host = Host::default();
        let handle = run(SOURCE, &mut host).unwrap();
        host.check(handle);
    }

    #[test]
    fn check_whole_block_before_first_call() {
        for source in [
            SOURCE.replace("line, 3", "other, 3"),
            SOURCE.replace("3", "0"),
            SOURCE.replace("3", "3usize"),
            SOURCE.replace("3", "limit!()"),
            SOURCE.replace("Ok(page)", "Ok(line)"),
            SOURCE.replace("kaji.read", "other.read"),
            SOURCE.replace("let page", "#[allow(dead_code)] let page"),
            SOURCE.replace("grep", "write"),
        ] {
            let mut host = Host::default();
            assert!(run(&source, &mut host).is_err(), "{source}");
            assert!(host.calls.is_empty());
        }
    }

    #[test]
    fn recheck_at_second_effect() {
        let plan = compile(SOURCE).unwrap();
        let mut host = Host::default();
        let line = host.grep(&plan.query).unwrap();
        host.revoked = true;
        assert!(host.read(line, plan.limit).is_err());
        assert_eq!(host.calls, ["grep"]);
    }

    #[cfg(feature = "wasmi")]
    #[test]
    fn wasm_block() {
        use wasmi::{Caller, Config, Engine, Linker, Module, Store};
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let bytes = include_bytes!(env!("KAJI_TEST_WASM"));
        let module = Module::new(&engine, &bytes[..]).unwrap();
        let mut store = Store::new(&engine, Host::default());
        store.set_fuel(10000).unwrap();
        let mut linker = Linker::<Host>::new(&engine);
        linker
            .func_wrap("kaji", "grep", |mut c: Caller<'_, Host>, id: u32| -> u32 {
                if id != 1 {
                    return 0;
                }
                c.data_mut().grep(QUERY).unwrap_or(0)
            })
            .unwrap();
        linker
            .func_wrap(
                "kaji",
                "read",
                |mut c: Caller<'_, Host>, line: u32, limit: u32| {
                    c.data_mut().read(line, limit).unwrap_or(0)
                },
            )
            .unwrap();
        let instance = linker.instantiate_and_start(&mut store, &module).unwrap();
        let handle = instance
            .get_typed_func::<(), u32>(&store, "run")
            .unwrap()
            .call(&mut store, ())
            .unwrap();
        store.data().check(handle);
    }

    #[cfg(feature = "rune")]
    #[test]
    fn rune_script() {
        use rune::{Context, Module, Source, Sources, Vm};
        use std::sync::{Arc, Mutex};
        let host = Arc::new(Mutex::new(Host::default()));
        let g = host.clone();
        let r = host.clone();
        let mut module = Module::default();
        module
            .function("grep", move |query: &str| {
                g.lock().unwrap().grep(query).unwrap_or(0)
            })
            .build()
            .unwrap();
        module
            .function("read", move |line: u32, limit: u32| {
                r.lock().unwrap().read(line, limit).unwrap_or(0)
            })
            .build()
            .unwrap();
        let mut context = Context::new();
        context.install(module).unwrap();
        let mut sources = Sources::new();
        sources
            .insert(Source::memory(include_str!("../guest.rn")).unwrap())
            .unwrap();
        let unit = rune::prepare(&mut sources)
            .with_context(&context)
            .build()
            .unwrap();
        let mut vm = Vm::new(Arc::new(context.runtime().unwrap()), Arc::new(unit));
        let output = rune::runtime::budget::with(10000, || vm.call(["main"], ()))
            .call()
            .unwrap();
        host.lock()
            .unwrap()
            .check(rune::from_value(output).unwrap());
    }
}
