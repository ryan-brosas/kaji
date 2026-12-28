//! Only fixed, trusted guest programs. The host owns the evidence.
use kaji_native_guest::compile;

const SOURCE: &str = include_str!("../guest.rs");
const FILE: &str = include_str!("../../../../../apps/cli/tests/cli.rs");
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
