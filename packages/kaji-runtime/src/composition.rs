//! A trusted host selects compiled factories at startup. A profile change
//! requires a new owner. The host cancels superseded activations.
use crate::{
    actions::Workspace,
    journal::Journal,
    model::Model,
    scope::{ActivationError, Scope},
    session::SessionId,
};
use std::{pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

type Setup<T> = Pin<Box<dyn Future<Output = Result<Arc<T>, &'static str>> + Send>>;
type WriterFactory = fn(SessionId) -> Result<Journal, ActivationError>;
type ModelFactory = Box<dyn FnOnce(&dyn Workspace) -> Setup<dyn Model> + Send>;

// The model is bound to the selected workspace target before it can start.
// A workspace requiring a model therefore closes a dependency cycle.
pub(crate) struct Profile {
    pub(crate) pause_after_tool: bool,
    workspace: Option<Setup<dyn Workspace>>,
    workspace_requires_model: bool,
    model: Option<ModelFactory>,
    writer: WriterFactory,
}

/// Only a resolved profile can start a writer or acquire a service.
pub(crate) struct Resolved {
    pause_after_tool: bool,
    workspace: Setup<dyn Workspace>,
    model: ModelFactory,
    pub(crate) writer: WriterFactory,
}

// Rust drops fields in declaration order. Signal cancellation first, then
// release the consumer before the workspace it depends on.
pub(crate) struct Services {
    pub(crate) pause_after_tool: bool,
    scope: Scope,
    pub(crate) grants: crate::inspector::Grants,
    pub(crate) model: Arc<dyn Model>,
    pub(crate) workspace: Arc<dyn Workspace>,
}

impl Services {
    pub(crate) fn report(&self, persistent: bool) -> String {
        let storage = if persistent { "sqlite" } else { "memory" };
        let (workspace, tools) = if self.workspace.inspector().is_none() {
            ("memory", "none")
        } else if self.model.guest() {
            ("repository", "fabric_exec")
        } else if self.grants.inspector.is_some() {
            ("repository", "find,grep,read,duplicates")
        } else {
            ("repository", "find,grep,read")
        };
        format!(
            "writer={storage} workspace={workspace} model={} tools={tools}",
            self.model.label()
        )
    }

    pub(crate) fn check_active(&self) -> Result<(), ActivationError> {
        self.scope.check_active()
    }
}

impl Profile {
    pub(crate) fn new(workspace: Arc<dyn Workspace>, model: Arc<dyn Model>) -> Self {
        Self {
            pause_after_tool: false,
            workspace: Some(Box::pin(async move { Ok(workspace) })),
            workspace_requires_model: false,
            writer: |id| Ok(Journal::new(id)),
            model: Some(Box::new(move |workspace| {
                let has_target = !workspace.target().is_empty();
                Box::pin(async move {
                    if !has_target {
                        return Err("missing workspace target");
                    }
                    Ok(model)
                })
            })),
        }
    }

    pub(crate) fn resolve(self) -> Result<Resolved, ActivationError> {
        // Follow the consumer first so a missing model takes precedence
        // over a missing transitive requirement.
        let model = self
            .model
            .ok_or(ActivationError::Missing("driver -> model"))?;
        let workspace = self
            .workspace
            .ok_or(ActivationError::Missing("driver -> model -> workspace"))?;
        if self.workspace_requires_model {
            return Err(ActivationError::Cycle(
                "driver -> model -> workspace -> model",
            ));
        }

        Ok(Resolved {
            pause_after_tool: self.pause_after_tool,
            workspace,
            model,
            writer: self.writer,
        })
    }
}

impl Resolved {
    pub(crate) async fn activate(
        self,
        cancel: &CancellationToken,
    ) -> Result<Services, ActivationError> {
        let scope = Scope::new(cancel);
        let workspace = scope.acquire(self.workspace).await?;
        scope.check_active()?;
        let model = scope.acquire((self.model)(workspace.as_ref())).await?;
        scope.check_active()?;
        let grants = if let Some(inspector) = workspace.inspector() {
            inspector
                .try_lock()
                .map_err(|_| ActivationError::Failed("workspace busy"))?
                .grants
                .clone()
        } else {
            Default::default()
        };
        Ok(Services {
            grants,
            pause_after_tool: self.pause_after_tool,
            scope,
            model,
            workspace,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        actions::Memory,
        model::{Request, Running, Scripted},
    };
    use std::sync::Mutex;

    fn profile(workspace: Arc<dyn Workspace>) -> Profile {
        Profile::new(workspace, Arc::new(Scripted("answer".into())))
    }

    impl Profile {
        pub(crate) fn with_writer(mut self, writer: WriterFactory) -> Self {
            self.writer = writer;
            self
        }

        // Exercise the same two stages without starting a journal or a driver.
        async fn activate(self, cancel: &CancellationToken) -> Result<Services, ActivationError> {
            self.resolve()?.activate(cancel).await
        }
    }

    fn unstartable() -> Profile {
        Profile {
            pause_after_tool: false,
            workspace: Some(Box::pin(async {
                panic!("invalid profile started its workspace")
            })),
            workspace_requires_model: false,
            model: Some(Box::new(|_| panic!("invalid profile started its model"))),
            writer: |_| panic!("invalid profile started its writer"),
        }
    }

    #[tokio::test]
    async fn invalid_bindings_prevent_writer_startup() {
        let mut missing_workspace = unstartable();
        missing_workspace.workspace = None;
        let mut missing_model = unstartable();
        missing_model.model = None;
        let mut cycle = unstartable();
        cycle.workspace_requires_model = true;
        for candidate in [missing_workspace, missing_model, cycle] {
            assert!(matches!(
                crate::session::Session::start(candidate).await,
                Err(crate::session::Error::Denied)
            ));
        }
    }

    #[test]
    fn rejects_invalid_bindings_before_polling_factories() {
        let mut candidate = unstartable();
        candidate.workspace = None;
        candidate.model = None;
        assert_eq!(
            candidate.resolve().err(),
            Some(ActivationError::Missing("driver -> model"))
        );

        let mut candidate = unstartable();
        candidate.workspace = None;
        assert_eq!(
            candidate.resolve().err(),
            Some(ActivationError::Missing("driver -> model -> workspace"))
        );

        let mut candidate = unstartable();
        candidate.workspace_requires_model = true;
        assert_eq!(
            candidate.resolve().err(),
            Some(ActivationError::Cycle(
                "driver -> model -> workspace -> model"
            ))
        );
    }

    #[tokio::test]
    async fn cancellation_prevents_starting_the_next_factory() {
        let token = CancellationToken::new();
        token.cancel();
        let mut candidate = profile(Arc::new(Memory));
        candidate.workspace = Some(Box::pin(async { panic!("cancelled before setup") }));
        assert_eq!(
            candidate.activate(&token).await.err(),
            Some(ActivationError::Cancelled)
        );

        let token = CancellationToken::new();
        let stale = token.clone();
        let mut candidate = profile(Arc::new(Memory));
        candidate.workspace = Some(Box::pin(async move {
            stale.cancel();
            Ok(Arc::new(Memory) as Arc<dyn Workspace>)
        }));
        candidate.model = Some(Box::new(|_| panic!("cancelled after workspace setup")));
        assert_eq!(
            candidate.activate(&token).await.err(),
            Some(ActivationError::Cancelled)
        );
    }

    #[tokio::test]
    async fn failed_setup_releases_workspace_and_preserves_existing_pin() {
        let token = CancellationToken::new();
        let current = profile(Arc::new(Memory)).activate(&token).await.unwrap();
        let workspace = Arc::new(Memory);
        let weak = Arc::downgrade(&workspace);
        let mut candidate = profile(workspace);
        candidate.model = Some(Box::new(|_| Box::pin(async { Err("model offline") })));
        assert_eq!(
            candidate.activate(&token).await.err(),
            Some(ActivationError::Failed("model offline"))
        );
        assert_eq!(weak.strong_count(), 0);
        assert_eq!(current.check_active(), Ok(()));
        assert_eq!(current.workspace.target(), "memory");
    }

    #[tokio::test]
    async fn cancellation_unwinds_pending_setup_and_its_dependency() {
        let token = CancellationToken::new();
        let workspace = Arc::new(Memory);
        let weak = Arc::downgrade(&workspace);
        let mut candidate = profile(workspace);
        let resource = Arc::new(());
        let pending = Arc::downgrade(&resource);
        let (ready, acquired) = tokio::sync::oneshot::channel();
        candidate.model = Some(Box::new(move |_| {
            Box::pin(async move {
                let _guard = resource;
                ready.send(()).unwrap();
                std::future::pending().await
            })
        }));
        let (result, ()) = tokio::join!(candidate.activate(&token), async {
            acquired.await.unwrap();
            assert_eq!(weak.strong_count(), 1);
            assert_eq!(pending.strong_count(), 1);
            token.cancel();
        });
        assert_eq!(result.err(), Some(ActivationError::Cancelled));
        assert_eq!(pending.strong_count(), 0);
        assert_eq!(weak.strong_count(), 0);
    }

    #[tokio::test]
    async fn activation_superseded_during_final_poll_cannot_publish() {
        let token = CancellationToken::new();
        let stale = token.clone();
        let mut candidate = profile(Arc::new(Memory));
        candidate.model = Some(Box::new(move |_| {
            Box::pin(async move {
                stale.cancel();
                Ok(Arc::new(Scripted("late".into())) as Arc<dyn Model>)
            })
        }));
        assert_eq!(
            candidate.activate(&token).await.err(),
            Some(ActivationError::Cancelled)
        );
    }

    struct Tracked(&'static str, Arc<Mutex<Vec<&'static str>>>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
        }
    }
    impl Workspace for Tracked {
        fn target(&self) -> &str {
            self.0
        }
    }
    impl Model for Tracked {
        fn run(&self, _: Request) -> Running<'_> {
            panic!("activation must not call the model")
        }
    }

    #[tokio::test]
    async fn pins_retain_the_binding_but_not_authority_and_release_in_reverse() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let workspace = Arc::new(Tracked("remote", log.clone()));
        let weak = Arc::downgrade(&workspace);
        let model = Arc::new(Tracked("model", log.clone()));
        let token = CancellationToken::new();
        let owner = Arc::new(
            Profile::new(workspace, model)
                .activate(&token)
                .await
                .unwrap(),
        );
        let pin = owner.clone();
        drop(owner);
        let next = profile(Arc::new(Memory))
            .activate(&CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(next.workspace.target(), "memory");
        assert_eq!(pin.workspace.target(), "remote");
        assert_eq!(pin.check_active(), Ok(()));
        token.cancel();
        assert_eq!(pin.check_active(), Err(ActivationError::Cancelled));
        assert_eq!(next.check_active(), Ok(()));
        assert_eq!(weak.strong_count(), 1);
        drop(pin);
        assert_eq!(weak.strong_count(), 0);
        assert_eq!(*log.lock().unwrap(), ["model", "remote"]);
    }
}
