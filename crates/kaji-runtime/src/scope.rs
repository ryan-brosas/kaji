//! Startup owns only cancellation-safe acquisitions. Each future must keep
//! partially opened resources in local guards and never detach child tasks.
use tokio_util::sync::CancellationToken;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ActivationError {
    Missing(&'static str),
    Cycle(&'static str),
    Failed(&'static str),
    Cancelled,
}

pub(crate) struct Scope(CancellationToken);

impl Scope {
    pub(crate) fn new(parent: &CancellationToken) -> Self {
        Self(parent.child_token())
    }

    pub(crate) fn check_active(&self) -> Result<(), ActivationError> {
        if self.0.is_cancelled() {
            Err(ActivationError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(crate) async fn acquire<T>(
        &self,
        setup: impl Future<Output = Result<T, &'static str>>,
    ) -> Result<T, ActivationError> {
        tokio::select! {
            biased;
            _ = self.0.cancelled() => Err(ActivationError::Cancelled),
            result = setup => result.map_err(ActivationError::Failed),
        }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
