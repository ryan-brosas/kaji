//! One read-only session behind a trusted HTTPS gateway on a private Unix socket.
use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response, Sse, sse::Event},
};
use kaji_runtime::session::{Cursor, Error, InspectorGrant, Session, SessionId};
use serde_json::json;
use std::{
    collections::VecDeque,
    ffi::OsString,
    fs,
    future::IntoFuture,
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::UnixListener,
    signal::unix::{SignalKind, signal},
    sync::Semaphore,
    time::Instant,
};
use url::{Position, Url};

const USAGE: &str = "Usage: kaji hub ID --state-dir DIR --socket-dir NEW_DIR --origin https://HOST --viewer NAME [--inspector < cursors.json]

Use the browser's HTTPS origin with a lowercase host, no :443 and no trailing slash.
Expose one read-only timeline at NEW_DIR/hub.sock. The HTTPS gateway must authenticate
each request and replace X-Kaji-Viewer with the user's identity. SIGHUP revokes
Inspector access. Ctrl-C stops the viewer and leaves the session running.";

struct Options {
    id: SessionId,
    state: PathBuf,
    socket_dir: PathBuf,
    origin: Url,
    viewer: String,
    inspector: bool,
}

fn parse(args: &[OsString]) -> Option<Options> {
    let (id, rest) = args.split_first()?;
    let mut words = rest.iter();
    let (mut state, mut socket, mut origin, mut viewer) = (None, None, None, None);
    let mut inspector = false;
    while let Some(arg) = words.next() {
        match arg.to_str()? {
            "--state-dir" if state.is_none() => state = Some(PathBuf::from(words.next()?)),
            "--socket-dir" if socket.is_none() => socket = Some(PathBuf::from(words.next()?)),
            "--origin" if origin.is_none() => {
                let raw = words.next()?.to_str()?;
                let url = Url::parse(raw).ok()?;
                // The gateway preserves the browser's serialized Host and Origin.
                if url.scheme() != "https" || url.origin().ascii_serialization() != raw {
                    return None;
                }
                origin = Some(url);
            }
            "--viewer" if viewer.is_none() => {
                let name = words.next()?.to_str()?;
                if !(1..=128).contains(&name.len())
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))
                {
                    return None;
                }
                viewer = Some(name.to_owned());
            }
            "--inspector" if !inspector => inspector = true,
            _ => return None,
        }
    }
    Some(Options {
        id: id.to_str()?.parse().ok()?,
        state: state?,
        socket_dir: socket?,
        origin: origin?,
        viewer: viewer?,
        inspector,
    })
}

pub(super) fn run(args: &[OsString]) -> ExitCode {
    if args == ["--help"] {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let Some(options) = parse(args) else {
        eprintln!("{USAGE}");
        return 2.into();
    };
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Into::into)
        .and_then(|rt| rt.block_on(start(options)));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kaji hub: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Hub {
    options: Options,
    inspector: Option<InspectorGrant>,
    reads: Semaphore,
    pages: Mutex<Pages>,
    streams: Arc<Semaphore>,
    positions: Mutex<Pages>,
}

// One process serves exactly one session and viewer. These aliases carry
// no authority and expire on eviction or restart. Never cache trace data.
#[derive(Default)]
struct Pages {
    scope: RandomState,
    recent: VecDeque<(String, Cursor)>,
}

impl Pages {
    fn remember(&mut self, cursor: Cursor) -> String {
        let tag = |part: u8| self.scope.hash_one((part, cursor.as_str()));
        let key = format!("{:016x}{:016x}", tag(0), tag(1));
        self.recent.retain(|(k, _)| *k != key);
        self.recent.push_front((key.clone(), cursor));
        self.recent.truncate(64);
        key
    }

    fn resolve(&self, key: &str) -> Result<Cursor, StatusCode> {
        self.recent
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, cursor)| cursor.clone())
            .ok_or(StatusCode::GONE)
    }
}

async fn start(options: Options) -> Result<(), Box<dyn std::error::Error>> {
    let inspector = if options.inspector {
        Some(crate::inspect::inspector(options.state.clone(), options.id).await?)
    } else {
        None
    };
    let hub = Arc::new(Hub {
        options,
        inspector,
        reads: Semaphore::new(4),
        pages: Mutex::default(),
        streams: Arc::new(Semaphore::new(2)),
        positions: Mutex::default(),
    });
    Session::trace_page(hub.options.state.clone(), hub.options.id, None).await?;
    let dir = std::path::absolute(&hub.options.socket_dir)?;
    if dir
        .parent()
        .ok_or("invalid socket directory")?
        .canonicalize()?
        .starts_with(hub.options.state.canonicalize()?)
    {
        return Err("place the socket outside session state".into());
    }
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let socket = dir.join("hub.sock");
    let listener = UnixListener::bind(&socket).inspect_err(|_| {
        let _ = fs::remove_dir(&dir);
    })?;
    let bound = socket.symlink_metadata()?;
    let result = listen(hub, listener).await;
    // A replacement belongs to its new owner. Leave it and its directory alone.
    if let Ok(current) = socket.symlink_metadata()
        && (bound.dev(), bound.ino()) == (current.dev(), current.ino())
    {
        fs::remove_file(socket)?;
        fs::remove_dir(dir)?;
    }
    Ok(result?)
}

async fn listen(hub: Arc<Hub>, listener: UnixListener) -> io::Result<()> {
    let mut unload = signal(SignalKind::hangup())?;
    let mut stop = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let app = Router::new().fallback(serve).with_state(hub.clone());
    let server = axum::serve(listener, app).into_future();
    tokio::pin!(server);
    writeln!(io::stdout().lock(), "ready")?;
    loop {
        tokio::select! {
            result = &mut server => break result,
            _ = stop.recv() => break Ok(()),
            _ = terminate.recv() => break Ok(()),
            _ = unload.recv() => {
                if let Some(grant) = &hub.inspector {
                    grant.revoke();
                }
            }
        }
    }
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut all = headers.get_all(name).iter();
    let value = all.next()?.to_str().ok()?;
    all.next().is_none().then_some(value)
}

fn trace_error(err: Error) -> StatusCode {
    match err {
        Error::ExpiredCursor => StatusCode::GONE,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

impl Hub {
    fn authorized(&self, headers: &HeaderMap) -> bool {
        let origin = &self.options.origin;
        single(headers, "host") == Some(&origin[Position::BeforeHost..Position::BeforePath])
            && single(headers, "x-kaji-viewer") == Some(&self.options.viewer)
            && (!headers.contains_key("origin")
                || single(headers, "origin") == Some(&origin[..Position::BeforePath]))
            && (!headers.contains_key("sec-fetch-site")
                || matches!(
                    single(headers, "sec-fetch-site"),
                    Some("same-origin" | "none")
                ))
    }

    async fn timeline(&self, headers: &HeaderMap) -> Result<String, StatusCode> {
        let pinned = headers.contains_key("x-kaji-page");
        let through = if pinned {
            let key = single(headers, "x-kaji-page").ok_or(StatusCode::BAD_REQUEST)?;
            Some(
                self.pages
                    .lock()
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                    .resolve(key)?,
            )
        } else {
            None
        };
        let page = Session::trace_page(self.options.state.clone(), self.options.id, through)
            .await
            .map_err(trace_error)?;
        let trace = std::str::from_utf8(&page.json).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let navigation = if pinned || page.older.is_some() {
            let mut pages = self
                .pages
                .lock()
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let current = pages.remember(page.through);
            let older = page.older.map(|cursor| pages.remember(cursor));
            format!(r#","page":{}"#, json!({"current": current, "older": older}))
        } else {
            String::new()
        };
        let report = self
            .inspector
            .as_ref()
            .and_then(|grant| grant.report().ok());
        // Keep the runtime's JSON verbatim. Reordering fields changes the trace digest.
        Ok(format!(
            r#"{{"v":1,"trace":{trace},"report":{}{navigation}}}"#,
            json!(report)
        ))
    }

    // Each frame is a complete, independent projection. Never forward raw
    // journal events, private cursors or an Inspector grant on this channel.
    async fn frame(&self, after: Option<Cursor>) -> Result<(Event, Cursor), StatusCode> {
        let dir = self.options.state.clone();
        let id = self.options.id;
        let (kind, page) = if let Some(cursor) = after {
            let next = Session::trace_updates(dir, id, cursor.clone())
                .await
                .map_err(trace_error)?;
            let Some(page) = next else {
                return Ok((Event::default().comment("current"), cursor));
            };
            ("updates", page)
        } else {
            (
                "snapshot",
                Session::trace_page(dir, id, None)
                    .await
                    .map_err(trace_error)?,
            )
        };
        let key = self
            .positions
            .lock()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .remember(page.through.clone());
        let json = std::str::from_utf8(&page.json).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        Ok((
            Event::default().event(kind).id(key).data(json),
            page.through,
        ))
    }

    async fn events(self: &Arc<Self>, headers: &HeaderMap) -> Result<Response, StatusCode> {
        if headers.contains_key("x-kaji-page") || headers.contains_key("x-kaji-trace") {
            return Err(StatusCode::BAD_REQUEST);
        }
        let after = if headers.contains_key("last-event-id") {
            let key = single(headers, "last-event-id")
                .filter(|s| {
                    s.len() == 32
                        && s.bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
                .ok_or(StatusCode::BAD_REQUEST)?;
            Some(
                self.positions
                    .lock()
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                    .resolve(key)?,
            )
        } else {
            None
        };
        // Limit stream readers independently so a slow viewer cannot occupy
        // the ordinary timeline and Inspector slots. No background sender.
        let permit = self
            .streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let end = Instant::now() + Duration::from_secs(2);
        let (first, cursor) = self.frame(after).await?;
        if Instant::now() >= end {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        let hub = Arc::clone(self);
        let frames = futures_util::stream::unfold(
            (Some(first), cursor, permit),
            move |(pending, cursor, permit)| {
                let hub = Arc::clone(&hub);
                async move {
                    let (event, cursor) = if let Some(event) = pending {
                        (event, cursor)
                    } else {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        if Instant::now() >= end {
                            return None;
                        }
                        hub.frame(Some(cursor)).await.ok()?
                    };
                    if Instant::now() >= end {
                        return None;
                    }
                    Some((
                        Ok::<_, std::convert::Infallible>(event),
                        (None, cursor, permit),
                    ))
                }
            },
        );
        Ok(Sse::new(frames).into_response())
    }

    async fn read(
        self: &Arc<Self>,
        request: axum::http::request::Parts,
    ) -> Result<Response, StatusCode> {
        let headers = &request.headers;
        if !self.authorized(headers) {
            return Err(StatusCode::FORBIDDEN);
        }
        if request.method != Method::GET {
            return Err(StatusCode::METHOD_NOT_ALLOWED);
        }
        if request.uri.query().is_some() || request.uri.authority().is_some() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let path = request.uri.path();
        let asset = match path {
            "/" => Some((
                "text/html; charset=utf-8",
                include_str!("../../hub/index.html"),
            )),
            "/style.css" => Some((
                "text/css; charset=utf-8",
                include_str!("../../hub/style.css"),
            )),
            "/app.js" => Some((
                "text/javascript; charset=utf-8",
                include_str!("../../hub/app.js"),
            )),
            _ => None,
        };
        if let Some((mime, bytes)) = asset {
            return Ok(([(header::CONTENT_TYPE, mime)], bytes).into_response());
        }
        if single(headers, "x-kaji-view") != Some("1") {
            return Err(StatusCode::FORBIDDEN);
        }
        if path == "/api/events" {
            return self.events(headers).await;
        }
        let _permit = self
            .reads
            .try_acquire()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let view = if path == "/api/session" {
            self.timeline(headers).await?
        } else {
            let first = path
                .strip_prefix("/api/event/")
                .and_then(|p| p.parse().ok())
                .ok_or(StatusCode::NOT_FOUND)?;
            let trace = single(headers, "x-kaji-trace").ok_or(StatusCode::NOT_FOUND)?;
            let grant = self.inspector.as_ref().ok_or(StatusCode::NOT_FOUND)?;
            let event = grant
                .expand(trace, first)
                .await
                .map_err(|_| StatusCode::NOT_FOUND)?;
            json!({"v":1, "event":event}).to_string()
        };
        Ok(([(header::CONTENT_TYPE, "application/json")], view).into_response())
    }
}

async fn serve(State(hub): State<Arc<Hub>>, request: Request) -> Response {
    let mut response = hub
        .read(request.into_parts().0)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    for (key, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        ("x-content-type-options", "nosniff"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        response
            .headers_mut()
            .insert(key, HeaderValue::from_static(value));
    }
    response
}

#[test]
fn page_references_evict_the_least_recently_used_end() {
    let mut pages = Pages::default();
    let keys: Vec<_> = (0..64)
        .map(|i| pages.remember(i.to_string().parse().unwrap()))
        .collect();
    let first = pages.resolve(&keys[0]).unwrap();
    assert_eq!(pages.remember(first), keys[0]);
    assert!(pages.resolve(&keys[1]).is_ok());
    pages.remember("new".parse().unwrap());
    assert_eq!(pages.resolve(&keys[1]), Err(StatusCode::GONE));
    assert!(pages.resolve(&keys[0]).is_ok());
}
