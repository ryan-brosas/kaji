use crate::session::{Preview, TurnId};
use std::{future::Future, pin::Pin};
use tokio::sync::broadcast;

/// A validated report can precede stream completion and survive task cancellation.
pub(crate) type ObservedUsage = std::sync::Arc<std::sync::OnceLock<stream::TokenUsage>>;

/// One observation per in-flight inspection request. Only the owner may
/// acknowledge the first response after committing its identity.
pub(crate) struct ResponseStart {
    pub turn: TurnId,
    pub attempt: u64,
    pub digest: [u8; 32],
    pub saved: tokio::sync::oneshot::Sender<()>,
}

pub(crate) struct Request {
    pub turn: TurnId,
    pub attempt: u64,
    pub prompt: String,
    pub input: Vec<u8>,
    pub exchange: usize,
    pub target: String,
    pub previews: broadcast::Sender<Preview>,
    pub observed_usage: ObservedUsage,
    #[cfg(feature = "deepseek")]
    pub response_start: Option<tokio::sync::oneshot::Sender<ResponseStart>>,
}

#[cfg(feature = "deepseek")]
impl Request {
    pub(crate) async fn bind_response(&mut self, digest: [u8; 32]) -> Result<(), Failure> {
        let Some(sender) = self.response_start.take() else {
            return Ok(());
        };
        let (saved, ack) = tokio::sync::oneshot::channel();
        sender
            .send(ResponseStart {
                turn: self.turn,
                attempt: self.attempt,
                digest,
                saved,
            })
            .map_err(|_| "interrupted")?;
        ack.await.map_err(|_| "interrupted".into())
    }
}

/// Keep response text and credentials out of the failure record.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) code: &'static str,
    pub(crate) usage: Option<stream::TokenUsage>,
    pub(crate) http_429: Option<crate::session::Http429>,
}

impl From<&'static str> for Failure {
    fn from(code: &'static str) -> Self {
        Self {
            code,
            usage: None,
            http_429: None,
        }
    }
}

pub(crate) type Running<'a> =
    Pin<Box<dyn Future<Output = Result<stream::Terminal, Failure>> + Send + 'a>>;
pub(crate) trait Model: Send + Sync {
    fn label(&self) -> &'static str {
        "injected"
    }

    /// Single request bound and unreserved budget in millionths of a dollar.
    /// Recordings are free. A missing result indicates an exceeded ceiling.
    fn budget_after(&self, _reservations: u64) -> Option<(u64, u64)> {
        Some((0, 0))
    }

    /// Freeze the exact body locally before the owner records a reservation.
    /// Only `run` may submit it. Shutdown can still certify no dispatch here.
    fn prepare(&self, _attempt: u64, projection: Vec<u8>) -> Result<Vec<u8>, &'static str> {
        Ok(projection)
    }

    #[cfg(feature = "deepseek")]
    fn rust_outline(&self) -> bool {
        false
    }
    /// Whether this provider can continue after a confirmed, schema-valid
    /// batch failed admission. Normal request limits still apply.
    fn allows_correction(&self, _next: usize) -> bool {
        false
    }
    fn guest(&self) -> bool {
        false
    }
    fn run(&self, request: Request) -> Running<'_>;
}

pub(crate) struct Scripted(pub(crate) String);
impl Model for Scripted {
    fn label(&self) -> &'static str {
        "scripted"
    }
    fn run(&self, request: Request) -> Running<'_> {
        Box::pin(async move {
            if request.target.is_empty()
                || request.prompt.trim().is_empty()
                || self.0.trim().is_empty()
            {
                return Err("empty_script_exchange".into());
            }
            let _ = request.previews.send(Preview {
                turn: request.turn,
                attempt: request.attempt,
                text: self.0.clone(),
            });
            Ok(stream::Terminal {
                text: self.0.clone(),
                calls: Vec::new(),
                usage: None,
            })
        })
    }
}
#[cfg(feature = "deepseek")]
pub(crate) mod deepseek;
pub(crate) mod messages;
pub(crate) mod recorded;
pub(crate) mod responses;
pub(crate) mod stream;
