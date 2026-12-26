//! Executable design example, independent of the Kaji build.
//! One runtime per scope. A generation owns its dependencies as a unit.
#![forbid(unsafe_code)]
use std::sync::{Arc, RwLock};

trait Workspace: Send + Sync {
    fn target(&self) -> &'static str;
}

type Handler = Box<dyn Fn() -> &'static str + Send + Sync>;

struct Action {
    name: &'static str,
    guidance: &'static str,
    invoke: Handler,
}

// A component author sees only the handle declared by this constructor.
fn inspect(workspace: Arc<dyn Workspace>) -> Action {
    Action {
        name: "workspace.target",
        guidance: "Identify the current workspace.",
        invoke: Box::new(move || workspace.target()),
    }
}

struct View {
    revision: u64,
    action: Action,
}

struct Runtime {
    current: RwLock<Arc<View>>,
}

impl Runtime {
    fn pin(&self) -> Arc<View> {
        self.current.read().unwrap().clone()
    }

    // Assembly runs outside the publication lock. The caller supplies the
    // generation it read BEFORE assembly. Failed candidates never go live.
    fn publish(
        &self,
        base: u64,
        candidate: Result<Action, &'static str>,
    ) -> Result<(), &'static str> {
        let action = candidate?;
        let mut current = self.current.write().unwrap();
        if current.revision != base {
            return Err("stale candidate");
        }
        let next = Arc::new(View {
            revision: base.checked_add(1).ok_or("overflow")?,
            action,
        });
        let old = std::mem::replace(&mut *current, next);
        drop(current);
        drop(old);
        Ok(())
    }
}

// Toy synchronous admission. Only the host constructs a policy in production.
struct Policy {
    allow_inspect: bool,
}

fn dispatch(view: &View, policy: &Policy, name: &str) -> Result<&'static str, &'static str> {
    if name != view.action.name {
        return Err("unknown action");
    }
    if !policy.allow_inspect {
        return Err("denied");
    }
    Ok((view.action.invoke)())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(&'static str);
    impl Workspace for Fake {
        fn target(&self) -> &'static str {
            self.0
        }
    }

    fn boot(workspace: Arc<dyn Workspace>) -> Runtime {
        Runtime {
            current: RwLock::new(Arc::new(View {
                revision: 1,
                action: inspect(workspace),
            })),
        }
    }

    const ALLOW: Policy = Policy {
        allow_inspect: true,
    };
    const TARGET: &str = "workspace.target";

    #[test]
    fn turn_retains_old_binding_until_last_pin_drops() {
        let local = Arc::new(Fake("local"));
        let weak = Arc::downgrade(&local);
        let runtime = boot(local);
        let turn = runtime.pin();
        runtime
            .publish(turn.revision, Ok(inspect(Arc::new(Fake("vps")))))
            .unwrap();
        assert_eq!(dispatch(&turn, &ALLOW, TARGET), Ok("local"));
        assert_eq!(dispatch(&runtime.pin(), &ALLOW, TARGET), Ok("vps"));
        assert!(weak.upgrade().is_some());
        drop(turn);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn failed_and_late_activations_cannot_replace_the_winner() {
        let runtime = boot(Arc::new(Fake("local")));
        let base = runtime.pin();
        assert_eq!(runtime.publish(1, Err("setup")), Err("setup"));
        assert!(Arc::ptr_eq(&base, &runtime.pin()));
        runtime
            .publish(1, Ok(inspect(Arc::new(Fake("winner")))))
            .unwrap();
        assert_eq!(
            runtime.publish(1, Ok(inspect(Arc::new(Fake("late"))))),
            Err("stale candidate")
        );
        assert_eq!(dispatch(&runtime.pin(), &ALLOW, TARGET), Ok("winner"));
    }

    #[test]
    fn pinning_an_action_does_not_pin_authority() {
        let runtime = boot(Arc::new(Fake("local")));
        let view = runtime.pin();
        assert_eq!(view.action.guidance, "Identify the current workspace.");
        assert_eq!(dispatch(&view, &ALLOW, TARGET), Ok("local"));
        let revoked = Policy {
            allow_inspect: false,
        };
        assert_eq!(dispatch(&view, &revoked, TARGET), Err("denied"));
        assert_eq!(dispatch(&view, &ALLOW, "shell"), Err("unknown action"));
    }
}
