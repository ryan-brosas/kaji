use super::{Endpoint, Options, Result, Session, endpoint::peer};
use kaji_runtime::{
    protocol::{Connection, MAX_BYTES, read_frame},
    session::{SessionHandle, Status},
};
use std::{
    hash::{BuildHasher, RandomState},
    io,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    signal::unix::{SignalKind, signal},
    sync::watch,
    task::JoinSet,
    time::{sleep, timeout},
};

const CLIENTS: usize = 32;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) async fn serve(options: Options, endpoint: Endpoint) -> Result<()> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let owner = Arc::new(Session::open(options.session(options.target)?).await?);
    let listener = UnixListener::bind(&endpoint.path)?;
    let bound = endpoint.bound()?;
    let instance = format!("{:016x}", RandomState::new().hash_one(std::process::id()));
    let mut clients = JoinSet::new();
    let (drain, closing) = watch::channel(());
    let result: Result<()> = loop {
        tokio::select! {
            biased;
            _ = interrupt.recv() => break Ok(()),
            _ = terminate.recv() => break Ok(()),
            Some(result) = clients.join_next() => if result.is_err() {
                break Err("client task failed".into());
            },
            incoming = listener.accept(), if clients.len() < CLIENTS => {
                let stream = match incoming {
                    Ok((stream, _)) => stream,
                    Err(e) => break Err(e.into()),
                };
                if peer(&stream).is_err() {
                    continue;
                }
                let session = owner.clone();
                let state = options.state.clone();
                let instance = instance.clone();
                let closing = closing.clone();
                clients.spawn_local(async move {
                    // Disconnection affects only this client. The receipt may
                    // already be committed when a write fails.
                    let _ = handle(stream, session, state, instance, closing).await;
                });
            },
            _ = sleep(options.idle), if clients.is_empty() => {
                let status = match owner.handle().snapshot().await {
                    Ok(snapshot) => snapshot.status,
                    Err(error) => break Err(error.into()),
                };
                let queued = owner.queued();
                if queued.steering.is_empty() && queued.follow_ups.is_empty()
                    && !matches!(status, Status::Running(_))
                {
                    break Ok(());
                }
            }
        }
    };
    // Refuse accepts and new requests. Let an admitted request finish its
    // bounded reply before joining the owner and releasing the state lock.
    drop(listener);
    drop(drain);
    while clients.join_next().await.is_some() {}
    let result = Arc::try_unwrap(owner)
        .map_err(|_| "owner still shared")?
        .shutdown()
        .await
        .map_err(Into::into)
        .and(result);
    endpoint.cleanup(&bound)?;
    result
}

async fn handle(
    stream: UnixStream,
    owner: Arc<Session>,
    state: PathBuf,
    instance: String,
    mut closing: watch::Receiver<()>,
) -> Result<()> {
    let connection = Connection::for_owner(state, owner, instance).await?;
    let mut input = BufReader::new(stream);
    let mut line = Vec::new();
    let mut reply = Vec::new();
    loop {
        line.clear();
        let mut read = (&mut input).take(MAX_BYTES as u64);
        let count = tokio::select! {
            biased;
            _ = closing.changed() => return Ok(()),
            n = timeout(IO_TIMEOUT, read.read_until(b'\n', &mut line)) => n??,
        };
        if count == 0 {
            return Ok(());
        }
        let frame = read_frame(&mut line.as_slice())?
            .ok_or(io::Error::from(io::ErrorKind::UnexpectedEof))?;
        reply.clear();
        connection.respond(frame, &mut reply).await?;
        timeout(IO_TIMEOUT, input.get_mut().write_all(&reply)).await??;
    }
}
