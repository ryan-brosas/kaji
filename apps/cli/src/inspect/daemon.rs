//! Linux launcher for one local scripted session. A second launcher probes the
//! existing owner. It never submits a command on behalf of the client.
mod endpoint;
mod server;

use super::{OPENING, Result, scripted};
use endpoint::Endpoint;
use kaji_runtime::session::{OpenOptions, Session, Target};
use serde_json::Value;
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, Write},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, ExitCode, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};

const USAGE: &str = "Usage: kaji daemon start (--new | --session ID) --profile scripted
       --mode direct|guest --state-dir DIR --socket-dir DIR
       [--pause-after-tool] [--idle-seconds N]

Start or find one resident session in this checkout. No command is submitted.
Use a dedicated private socket directory outside the checkout and session.
Only a new owner accepts --pause-after-tool. Idle timeout defaults to 300s.";

struct Options {
    state: PathBuf,
    socket: PathBuf,
    target: Target,
    guest: bool,
    pause: bool,
    idle: Duration,
}

impl Options {
    fn parse(args: &[OsString]) -> Option<Self> {
        let (mut state, mut socket, mut target, mut mode, mut idle) =
            (None, None, None, None, None);
        let (mut scripted, mut pause) = (false, false);
        let mut words = args.iter();
        while let Some(word) = words.next() {
            match word.to_str()? {
                "--state-dir" if state.is_none() => {
                    state = Some(std::path::absolute(words.next()?).ok()?)
                }
                "--socket-dir" if socket.is_none() => {
                    socket = Some(std::path::absolute(words.next()?).ok()?)
                }
                "--new" if target.is_none() => target = Some(Target::New),
                "--session" if target.is_none() => {
                    target = Some(Target::Existing(words.next()?.to_str()?.parse().ok()?))
                }
                "--mode" if mode.is_none() => {
                    mode = Some(match words.next()?.to_str()? {
                        "direct" => false,
                        "guest" => true,
                        _ => return None,
                    })
                }
                "--profile" if !scripted && words.next()? == "scripted" => scripted = true,
                "--pause-after-tool" if !pause => pause = true,
                "--idle-seconds" if idle.is_none() => {
                    let seconds = words.next()?.to_str()?.parse().ok()?;
                    if !(1..=86400).contains(&seconds) {
                        return None;
                    }
                    idle = Some(Duration::from_secs(seconds));
                }
                _ => return None,
            }
        }
        let target = target?;
        if !scripted || (pause && !matches!(target, Target::New)) {
            return None;
        }
        Some(Self {
            state: state?,
            socket: socket?,
            target,
            guest: mode?,
            pause,
            idle: idle.unwrap_or(Duration::from_secs(300)),
        })
    }

    fn session(&self, target: Target) -> Result<OpenOptions> {
        Ok(OpenOptions {
            root: env::current_dir()?,
            allowed: vec!["src/main.rs".into(), "tests/cli.rs".into()],
            allow_directories: false,
            state_dir: self.state.clone(),
            target,
            profile: scripted::recording(OPENING, self.guest).ok_or("missing recording")?,
            pause_after_tool: self.pause && matches!(target, Target::New),
        })
    }
}

pub(crate) fn run(args: &[OsString]) -> ExitCode {
    if args == ["--help"] {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let Some((command, args)) = args
        .split_first()
        .filter(|(cmd, _)| *cmd == "start" || *cmd == "--owner")
    else {
        eprintln!("{USAGE}");
        return 2.into();
    };
    let Some(options) = Options::parse(args) else {
        eprintln!("{USAGE}");
        return 2.into();
    };
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Into::into)
        .and_then(|rt| {
            tokio::task::LocalSet::new().block_on(&rt, async {
                let endpoint = Endpoint::open(&options)?;
                if command == "--owner" {
                    endpoint.require_lock()?;
                    return server::serve(options, endpoint).await;
                }
                let ready = timeout(Duration::from_secs(10), launch(&options, &endpoint, args))
                    .await
                    .map_err(|_| "owner readiness timed out")??;
                writeln!(io::stdout().lock(), "{ready}")?;
                Ok(())
            })
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kaji daemon: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn launch(options: &Options, endpoint: &Endpoint, args: &[OsString]) -> Result<Value> {
    let mut child: Option<std::process::Child> = None;
    loop {
        if let Some(ready) = endpoint.probe(options, None).await? {
            return Ok(ready);
        }
        if let Some(process) = child.as_mut() {
            if process.try_wait()?.is_some() {
                return Err("could not start the selected session owner".into());
            }
        } else if let Some(lock) = endpoint.try_lock()? {
            if let Some(ready) = endpoint.probe(options, Some(&lock)).await? {
                return Ok(ready);
            }
            child = Some(spawn(lock, args)?);
        }
        sleep(Duration::from_millis(25)).await;
    }
}

fn spawn(lock: File, args: &[OsString]) -> io::Result<std::process::Child> {
    // Hand the locked open file description to the child. It keeps the
    // launch lock even if the caller disconnects before the first probe.
    Command::new("/proc/self/exe")
        .args(["daemon", "--owner"])
        .args(args)
        .process_group(0)
        .env_clear()
        .stdin(lock)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}
