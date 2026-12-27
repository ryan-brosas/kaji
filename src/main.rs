use kaji_runtime::agent::{self, Action, Message, Provider};
use kaji_runtime::fabric::{MAX_INPUT, Program};
use std::{
    env,
    fs::File,
    io::{Error, Read, Result},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Kaji — a Rust agent runtime inspired by Pi and Fabric

Usage: kaji [OPTIONS]
       kaji run <program.json> <input.txt>

Commands:
  run              Replay a read-only text program offline

Options:
  -h, --help       Show this help
  -V, --version    Show CLI and runtime versions";

struct Replay(Option<Program>);

impl Provider for Replay {
    fn next(&mut self, history: &[Message]) -> Result<Action> {
        if let Some(program) = self.0.take() {
            return Ok(Action::Execute(program));
        }
        match history.last() {
            Some(Message::Result(output)) => Ok(Action::Finish(output.clone())),
            _ => Err(Error::other("missing program result")),
        }
    }
}

fn read(path: &Path, limit: usize) -> Result<String> {
    let mut text = String::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_string(&mut text)?;
    if text.len() > limit {
        return Err(Error::other(format!(
            "{} exceeds {limit} bytes",
            path.display()
        )));
    }
    Ok(text)
}

fn replay(path: &Path, input: &Path) -> Result<()> {
    let program = serde_json::from_str(&read(path, 65536)?)?;
    let input = read(input, MAX_INPUT)?;
    let history = agent::run(
        &mut Replay(Some(program)),
        "Run the supplied program".into(),
        &input,
        2,
    )?;
    if let Some(Message::Assistant(answer)) = history.last() {
        println!("{answer}");
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(all(feature = "fix", target_os = "linux"))]
    match args.first().and_then(|s| s.to_str()) {
        Some("team") => return team::run(&args[1..]),
        Some("job") => return job::run(&args[1..]),
        Some("fix") => return fix::run(&args[1..]),
        _ => (),
    }
    #[cfg(feature = "inspect")]
    if args
        .first()
        .is_some_and(|s| s == "ask" || s == "session" || s == "resume")
    {
        return inspect::run(&args);
    }
    #[cfg(all(any(feature = "inspect", feature = "remote"), target_os = "linux"))]
    if args.first().is_some_and(|s| s == "review") {
        return review::run(&args[1..]);
    }
    #[cfg(all(feature = "inspect", target_os = "linux"))]
    if args.first().is_some_and(|s| s == "mcp") {
        return mcp::run(&args[1..]);
    }
    #[cfg(any(feature = "inspect", feature = "remote"))]
    if args.first().is_some_and(|s| s == "program") {
        return program::run(&args[1..]);
    }
    #[cfg(all(feature = "remote", target_os = "linux"))]
    if args.first().is_some_and(|s| s == "remote") {
        return remote::run(&args[1..]);
    }
    match args.as_slice() {
        [] => println!("{HELP}"),
        [arg] if arg == "-h" || arg == "--help" => println!("{HELP}"),
        [arg] if arg == "-V" || arg == "--version" => {
            println!(
                "kaji {} (runtime {})",
                env!("CARGO_PKG_VERSION"),
                kaji_runtime::VERSION
            );
        }
        [cmd, path, input] if cmd == "run" => {
            if let Err(error) = replay(Path::new(path), Path::new(input)) {
                eprintln!("kaji: {error}");
                return ExitCode::FAILURE;
            }
        }
        _ => {
            eprintln!("Invalid arguments. Run 'kaji --help' for usage.");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

#[cfg(all(any(feature = "inspect", feature = "remote"), target_os = "linux"))]
mod review;

#[cfg(all(feature = "remote", target_os = "linux"))]
mod remote;

#[cfg(all(feature = "inspect", target_os = "linux"))]
mod mcp;

#[cfg(any(feature = "inspect", feature = "remote"))]
mod program;

#[cfg(feature = "inspect")]
mod render;

#[cfg(feature = "inspect")]
mod inspect;

#[cfg(all(feature = "fix", target_os = "linux"))]
mod fix;

#[cfg(all(feature = "fix", target_os = "linux"))]
mod job;

#[cfg(all(feature = "fix", target_os = "linux"))]
mod team;
