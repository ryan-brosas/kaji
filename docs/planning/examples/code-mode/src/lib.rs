//! Fixed, trusted programs only. No OS isolation or real MCP server.
#[cfg(test)]
mod tests {
    mod core_tools;

    use rquickjs::{Context, Function, Promise, Runtime};
    use serde::Deserialize;
    use serde_json::{Value, json};
    use std::{
        cell::RefCell,
        rc::Rc,
        time::{Duration, Instant},
    };

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Lookup {
        id: u32,
    }

    #[derive(Default)]
    struct Host {
        calls: usize,
        granted: bool,
        receipts: Vec<u32>,
    }

    impl Host {
        fn dispatch(&mut self, name: &str, raw: &str) -> Value {
            if self.calls >= 2 {
                return json!({"error":"limit"});
            }
            self.calls += 1;
            if !self.granted || name != "mcp.docs.lookup" {
                return json!({"error":"denied"});
            }
            let Ok(arg) = serde_json::from_str::<Lookup>(raw) else {
                return json!({"error":"invalid"});
            };
            self.receipts.push(arg.id);
            // Mock a normalized MCP result. Keep the large intermediate text in the guest.
            json!({"content":[{"type":"text","text":"fixture-only"}],
                "structuredContent":{"id":arg.id},"isError":false})
        }
    }

    fn run(host: Rc<RefCell<Host>>, body: &'static str) -> rquickjs::Result<String> {
        run_with(body, move |name, raw| host.borrow_mut().dispatch(name, raw))
    }

    fn run_with(
        body: &'static str,
        dispatch: impl Fn(&str, &str) -> Value + 'static,
    ) -> rquickjs::Result<String> {
        let runtime = Runtime::new()?;
        runtime.set_memory_limit(8 * 1024 * 1024);
        runtime.set_max_stack_size(512 * 1024);
        let end = Instant::now() + Duration::from_secs(2);
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= end)));
        let context = Context::full(&runtime)?;
        context.with(|ctx| {
            let bridge = Function::new(ctx.clone(), move |name: String, raw: String| {
                dispatch(&name, &raw).to_string()
            })?;
            ctx.globals().set("bridge", bridge)?;
            let source = format!(
                r#"(async () => {{
                const call=async (ref,args)=>{{
                    const r=JSON.parse(bridge(ref,JSON.stringify(args)));
                    if (r.error) throw Error(r.error);
                    return r;
                }};
                const program=async()=>{{ {body} }};
                return JSON.stringify(await program());
            }})()"#
            );
            ctx.eval::<Promise, _>(source)?.finish::<String>()
        })
    }

    fn host() -> Rc<RefCell<Host>> {
        Rc::new(RefCell::new(Host {
            granted: true,
            ..Host::default()
        }))
    }

    #[test]
    fn two_calls_one_projection() {
        let h = host();
        let result = run(
            h.clone(),
            r#"
            const rows=await Promise.all([3,7].map(id=>call("mcp.docs.lookup",{id})));
            return rows.map(r=>r.structuredContent.id);
        "#,
        )
        .unwrap();
        assert_eq!(result, "[3,7]");
        assert_eq!(h.borrow().receipts, [3, 7]);
    }

    #[test]
    fn dynamic_and_direct_calls_share_the_guard() {
        let h = host();
        assert!(
            run(
                h.clone(),
                r#"return await call(["mcp","docs","edit"].join("."),{id:1})"#
            )
            .is_err()
        );
        h.borrow_mut().granted = false;
        assert_eq!(
            h.borrow_mut().dispatch("mcp.docs.lookup", r#"{"id":1}"#),
            json!({"error":"denied"})
        );
        assert!(h.borrow().receipts.is_empty());
    }

    #[test]
    fn malformed_arguments_are_charged_but_never_dispatched() {
        let h = host();
        assert!(
            run(
                h.clone(),
                r#"return await call("mcp.docs.lookup",{id:1,extra:2})"#
            )
            .is_err()
        );
        assert_eq!(h.borrow().calls, 1);
        assert!(h.borrow().receipts.is_empty());
    }

    #[test]
    fn failure_preserves_prior_receipts() {
        let h = host();
        assert!(
            run(
                h.clone(),
                r#"for(const id of [1,2,3]) await call("mcp.docs.lookup",{id})"#
            )
            .is_err()
        );
        assert_eq!(h.borrow().receipts, [1, 2]);
    }

    #[test]
    fn each_execution_gets_a_fresh_global_object() {
        run(host(), "globalThis.remembered=1;return true").unwrap();
        assert_eq!(
            run(host(), "return typeof globalThis.remembered").unwrap(),
            r#""undefined""#
        );
    }

    #[test]
    fn interrupt_stops_bounded_computation() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let interrupted = Arc::new(AtomicBool::new(false));
        let signal = interrupted.clone();
        let rt = Runtime::new().unwrap();
        let ctx = Context::full(&rt).unwrap();
        rt.set_interrupt_handler(Some(Box::new(move || {
            signal.store(true, Ordering::SeqCst);
            true
        })));
        ctx.with(|js| {
            let result = js.eval::<i32, _>("let i=0; while(i<1000000) i++; i");
            assert!(result.is_err());
            assert!(interrupted.load(Ordering::SeqCst));
        });
    }
}
