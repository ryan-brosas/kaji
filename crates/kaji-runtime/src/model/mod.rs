use crate::session::{Preview, TurnId};
use std::{future::Future, pin::Pin};
use tokio::sync::broadcast;

pub(crate) struct Request {
    pub turn: TurnId,
    pub attempt: u64,
    pub prompt: String,
    pub target: String,
    pub previews: broadcast::Sender<Preview>,
}

pub(crate) type Running<'a> = Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>>;
pub(crate) trait Model: Send + Sync {
    fn run(&self, request: Request) -> Running<'_>;
}

pub(crate) struct Scripted(pub(crate) String);
impl Model for Scripted {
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
            Ok(self.0.clone())
        })
    }
}
