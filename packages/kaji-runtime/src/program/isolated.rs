//! A fresh Linux worker owns only the VM. The host retains the file grants,
//! revalidation budget, ordered receipts and the absolute deadline.
use super::{Error, Image, Invocation, Op, Report, Request, open_files};
use crate::{
    actions::{self, Inspector, Page},
    guest::vm::{Intent, Step, Vm},
    supervisor::{status_number, stop},
};
use rustix::fs::{MemfdFlags, memfd_create};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::OwnedFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const SETUP: Error = Error::Runtime("guest_sandbox_unavailable");
const PROTOCOL: Error = Error::Runtime("guest_worker_protocol");
const TIMEOUT: Error = Error::Runtime("guest_deadline");
const WALL: Duration = Duration::from_secs(10);

fn command() -> Command {
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.env_clear()
        .current_dir("/")
        .process_group(0)
        .args([
            "--json-status-fd",
            "0",
            "--unshare-all",
            "--unshare-user",
            "--disable-userns",
        ])
        .args([
            "--new-session",
            "--die-with-parent",
            "--as-pid-1",
            "--cap-drop",
            "ALL",
            "--clearenv",
        ])
        .args([
            "--ro-bind",
            "/usr/lib",
            "/usr/lib",
            "--ro-bind-try",
            "/usr/lib64",
            "/usr/lib64",
        ])
        .args([
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
        ])
        .args(["--ro-bind", "/usr/bin/prlimit", "/prlimit"])
        // The Rust runtime reopens closed standard descriptors on /dev/null.
        .args(["--dev-bind", "/dev/null", "/dev/null"])
        // Pin the running binary even if its installation is upgraded.
        .args(["--perms", "0500", "--ro-bind-data", "2", "/kaji"])
        .args([
            "--remount-ro",
            "/",
            "--",
            "/prlimit",
            "--core=0",
            "--cpu=8",
            "--as=268435456",
        ])
        .args([
            "--stack=8388608",
            "--fsize=0",
            "--nproc=1",
            "--nofile=16",
            "--",
        ]);
    cmd
}

fn supervise<T: Send + 'static>(
    cmd: &mut Command,
    timeout: Duration,
    cancel: impl Fn() + Send + Sync,
    exchange: impl FnOnce(&mut UnixStream, mpsc::Receiver<()>) -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let status = File::from(memfd_create("kaji-guest", MemfdFlags::CLOEXEC).map_err(|_| SETUP)?);
    let (mut host, worker) = UnixStream::pair().map_err(|_| SETUP)?;
    let control = host.try_clone().map_err(|_| SETUP)?;
    let end = Instant::now() + timeout;
    let mut child = cmd
        .stdin(status.try_clone().map_err(|_| SETUP)?)
        .stdout(OwnedFd::from(worker))
        .stderr(File::open("/proc/self/exe").map_err(|_| SETUP)?)
        .spawn()
        .map_err(|_| SETUP)?;
    // Command retains its configured file descriptors across spawn. Drop
    // the parent copy so EOF really means the worker closed its channel.
    cmd.stdout(Stdio::null());
    // A host filesystem call may still be in the kernel after cancellation.
    // Give the broker its own per-run inspector and no way to publish once
    // the receiver closes. Never join a blocked read on the watchdog path.
    let (tx, rx) = mpsc::channel();
    let (confirm, exited) = mpsc::channel();
    let launched = thread::Builder::new().spawn(move || {
        let result = exchange(&mut host, exited);
        let _ = tx.send(result);
    });
    let remaining = || end.saturating_duration_since(Instant::now());
    let mut error = launched.err().map(|_| SETUP);
    while error.is_none() && !remaining().is_zero() {
        match child.try_wait() {
            Ok(Some(exit)) => {
                let success = exit.success() && status_number(&status, "exit-code") == Some(0);
                if success {
                    let _ = confirm.send(());
                }
                drop(confirm);
                // Evidence validation is host I/O too. Keep it on the
                // broker and under the original deadline after reaping.
                let result = match rx.recv_timeout(remaining()) {
                    Ok(Ok(_)) if !success => Err(PROTOCOL),
                    Ok(result) if !remaining().is_zero() => result,
                    Err(mpsc::RecvTimeoutError::Disconnected) => Err(PROTOCOL),
                    _ => Err(TIMEOUT),
                };
                if result.is_err() {
                    cancel();
                }
                return result;
            }
            Ok(None) => {}
            Err(_) => break,
        }
        // The broker cannot succeed until we confirm the exit.
        error = match rx.recv_timeout(Duration::from_millis(2).min(remaining())) {
            Ok(Err(e)) => Some(e),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            _ => Some(PROTOCOL),
        };
    }
    let error = error.unwrap_or(TIMEOUT);
    cancel();
    let _ = control.shutdown(Shutdown::Both);
    let grace = Instant::now() + Duration::from_millis(50);
    while Instant::now() < grace {
        if let Ok(Some(_)) = child.try_wait() {
            return Err(error);
        }
        thread::sleep(Duration::from_millis(2));
    }
    stop(&mut child, &status).map_err(|_| Error::Runtime("guest_shutdown_unconfirmed"))?;
    Err(error)
}

// A child cannot submit pages, saved frames, call charges or grants.
type Receipt = Result<Page, String>;
#[derive(Serialize, Deserialize)]
enum Message {
    Waiting(Vec<Intent>),
    Done(Result<serde_json::Value, String>),
}

fn send(channel: &mut UnixStream, value: &impl Serialize, limit: usize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| PROTOCOL)?;
    if bytes.len() > limit {
        return Err(PROTOCOL);
    }
    channel
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .and_then(|()| channel.write_all(&bytes))
        .map_err(|_| PROTOCOL)
}

fn receive<T: DeserializeOwned>(channel: &mut UnixStream, limit: usize) -> Result<T, Error> {
    let mut head = [0; 4];
    channel.read_exact(&mut head).map_err(|_| PROTOCOL)?;
    let size = u32::from_be_bytes(head) as usize;
    if size == 0 || size > limit {
        return Err(PROTOCOL);
    }
    let mut bytes = vec![0; size];
    channel.read_exact(&mut bytes).map_err(|_| PROTOCOL)?;
    serde_json::from_slice(&bytes).map_err(|_| PROTOCOL)
}

// One startup frame, at most 32 groups of one or two reads, one output.
// The VM already caps final JSON at 256 KiB. Allow room for its envelope.
const START: usize = 2 * 1024 * 1024;
const RESPONSE: usize = 256 * 1024 + 64;
const PAGES: usize = 512 * 1024;
const READY: &[u8] = b"kaji-vm/1\n";

/// Internal entry point for the Kaji executable. The worker gets only
/// a private socket on fd 1. Bubblewrap consumes fd 0 for status records.
#[doc(hidden)]
pub fn isolated_worker() -> Result<(), Error> {
    if std::process::id() != 1 {
        return Err(SETUP);
    }
    let mut channel = UnixStream::from(rustix::io::dup(io::stdout()).map_err(|_| SETUP)?);
    channel.peer_addr().map_err(|_| SETUP)?;
    channel.write_all(READY).map_err(|_| SETUP)?;
    let (image, scope, limit): (Image, String, u32) = receive(&mut channel, START)?;
    let mut vm = Vm::new(&image, &scope, limit).map_err(Error::Runtime)?;
    loop {
        match vm.run(&image).map_err(Error::Runtime)? {
            Step::Yield => continue,
            Step::ImportQuery => return Err(PROTOCOL),
            Step::Complete(output) => return send(&mut channel, &Message::Done(output), RESPONSE),
            Step::Waiting(intents) => {
                let count = intents.len();
                send(&mut channel, &Message::Waiting(intents), RESPONSE)?;
                let replies: Vec<(u32, Receipt)> = receive(&mut channel, PAGES)?;
                if replies.len() != count {
                    return Err(PROTOCOL);
                }
                for (ordinal, outcome) in replies {
                    vm.settle(ordinal, outcome).map_err(Error::Runtime)?;
                }
            }
        }
    }
}

impl Invocation {
    /// Run the saved file-only program under a Linux wall watchdog.
    /// The current executable must implement Kaji's private program worker.
    pub fn run_isolated(
        &self,
        root: &Path,
        files: Vec<String>,
        expected: Option<&str>,
    ) -> Result<Report, Error> {
        if expected.is_some_and(|id| id != self.image.id()) {
            return Err(Error::Runtime("image_mismatch"));
        }
        super::validate_files(&files)?;
        let root = root.to_path_buf();
        let image = self.image.clone();
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        let mut cmd = command();
        cmd.args(["/kaji", "program", "--worker"]);
        supervise(
            &mut cmd,
            WALL,
            || cancel.cancel(),
            move |socket, exited| {
                let mut greeting = [0; READY.len()];
                socket.read_exact(&mut greeting).map_err(|_| SETUP)?;
                if greeting != READY {
                    return Err(SETUP);
                }
                if token.is_cancelled() {
                    return Err(TIMEOUT);
                }
                let (mut inspector, scope) = open_files(&root, files)?;
                inspector.set_cancel(token);
                if inspector.cancelled() {
                    return Err(TIMEOUT);
                }
                send(socket, &(&image, scope, inspector.remaining_calls()), START)?;
                exchange(&image, &mut inspector, socket, || {
                    exited.recv().map_err(|_| PROTOCOL)
                })
            },
        )
    }
}

// The host owns the file grant. Require the whole requested group to
// match one compiled call site, including the literal in file and ls.
// Dynamic register values still go through Inspector's handle checks.
fn permits(image: &Image, intents: &[Intent]) -> bool {
    let mut args = Vec::new();
    for item in intents {
        if !actions::CATALOG.contains(&item.name.as_str())
            || !actions::valid(&item.name, &item.arguments)
        {
            return false;
        }
        let Some(value) = super::decode_object(item.arguments.as_bytes()) else {
            return false;
        };
        if value.get("after").is_some() {
            return false;
        }
        args.push(value);
    }
    image.code.iter().any(|op| {
        let Op::Call(_, requests) = op else {
            return false;
        };
        requests.len() == intents.len()
            && requests
                .iter()
                .zip(intents)
                .zip(&args)
                .all(|((request, intent), args)| {
                    use Request::*;
                    match (request, intent.name.as_str()) {
                        (File(path), "find") => args["glob"] == *path,
                        (Ls(dir), "find") => {
                            args["glob"]
                                == if dir == "." {
                                    "**".to_owned()
                                } else {
                                    format!("{dir}/**")
                                }
                        }
                        (Find(_) | FindBounded(..), "find") => true,
                        (Grep(_) | GrepAll(_) | Lookup(_), "grep") => args.get("file").is_none(),
                        (GrepIn(..) | GrepAllIn(..) | LookupIn(..), "grep") => {
                            args["file"].is_string()
                        }
                        (Read(..) | ReadNext(..), "read") => args.get("line").is_none(),
                        (ReadAt(..), "read") => args["line"].is_u64(),
                        _ => false,
                    }
                })
    })
}

fn exchange(
    image: &Image,
    inspector: &mut Inspector,
    socket: &mut UnixStream,
    confirm_exit: impl FnOnce() -> Result<(), Error>,
) -> Result<Report, Error> {
    let mut evidence = Vec::<Page>::new();
    let mut attempted = 0;
    loop {
        let message = receive(socket, RESPONSE)?;
        if inspector.cancelled() {
            return Err(TIMEOUT);
        }
        let intents = match message {
            Message::Done(result) => {
                socket.shutdown(Shutdown::Write).map_err(|_| PROTOCOL)?;
                if socket.read(&mut [0]).map_err(|_| PROTOCOL)? != 0 {
                    return Err(PROTOCOL);
                }
                // A worker may close its socket before it terminates.
                // Validate receipts after the supervisor confirms exit.
                confirm_exit()?;
                inspector
                    .revalidate(&evidence)
                    .map_err(|_| Error::Runtime("guest_evidence_revoked"))?;
                return Ok(Report {
                    result,
                    evidence,
                    calls: inspector.calls(),
                    bytes_read: inspector.bytes_read(),
                });
            }
            Message::Waiting(intents) => intents,
        };
        if !(1..=2).contains(&intents.len())
            || intents.len() > image.cost.parallel
            || attempted + intents.len() > image.cost.children
            || intents
                .iter()
                .enumerate()
                .any(|(i, item)| item.ordinal as usize != attempted + i)
            || !permits(image, &intents)
        {
            return Err(PROTOCOL);
        }
        attempted += intents.len();
        // Match the in-process runner at both the waiting and dispatch
        // boundaries, including the physical cost of both evidence checks.
        for _ in 0..2 {
            inspector
                .revalidate(&evidence)
                .map_err(|_| Error::Runtime("guest_evidence_revoked"))?;
        }
        if inspector.cancelled() {
            return Err(TIMEOUT);
        }
        let mut replies = match intents.as_slice() {
            [one] => vec![(one.ordinal, inspector.guest_call(&one.name, &one.arguments))],
            [a, b] => inspector
                .pair([(&a.name, &a.arguments), (&b.name, &b.arguments)])
                .map_err(|_| Error::Runtime("join_denied"))?
                .into_iter()
                .map(|(i, result, _)| (intents[i].ordinal, result))
                .collect(),
            _ => return Err(PROTOCOL),
        };
        if inspector.cancelled() || replies.len() != intents.len() {
            return Err(TIMEOUT);
        }
        replies.sort_unstable_by_key(|(ordinal, _)| *ordinal);
        let replies: Vec<_> = replies
            .into_iter()
            .map(|(ordinal, result)| {
                if let Ok(page) = &result {
                    evidence.push(page.clone());
                }
                (ordinal, result.map_err(|fault| format!("{fault:?}")))
            })
            .collect();
        send(socket, &replies, PAGES)?;
    }
}

#[cfg(test)]
mod protocol_tests;
#[cfg(test)]
mod tests;
