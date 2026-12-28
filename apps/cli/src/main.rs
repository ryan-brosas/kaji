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
  run              Replay a read-only text program offline";

const OPTIONS: &str = "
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

fn help() {
    println!("{HELP}");
    #[cfg(feature = "inspect")]
    println!(
        "  ask              Ask a question about explicitly granted files
  doctor           Explain tool visibility before starting a session
  session          Inspect a session or branch from an answer
  resume           Continue a held session"
    );
    #[cfg(any(feature = "inspect", feature = "remote"))]
    println!("  program          Check or run a saved read-only program");
    #[cfg(all(any(feature = "inspect", feature = "remote"), target_os = "linux"))]
    println!("  review           Run a named reviewer or an approved skill");
    #[cfg(all(feature = "inspect", target_os = "linux"))]
    println!(
        "  mcp              Serve operator-selected tools over stdio
  import           Inspect or call an approved local MCP tool"
    );
    #[cfg(all(feature = "daemon", target_os = "linux"))]
    println!("  daemon           Start or find a local scripted session owner");
    #[cfg(all(feature = "hub", target_os = "linux"))]
    println!("  hub              Share a read-only session view with an HTTPS gateway");
    #[cfg(all(feature = "inspect", feature = "author", target_os = "linux"))]
    println!("  work             Investigate, edit, test and delegate a review");
    #[cfg(all(feature = "fix", target_os = "linux"))]
    println!(
        "  fix              Preview, verify and compare local patches
  team             Coordinate task claims, approvals and messages
  job              Start or collect a detached verification"
    );
    #[cfg(all(feature = "remote", target_os = "linux"))]
    println!("  remote           Request a preapproved SSH review");
    #[cfg(all(feature = "profiles", target_os = "linux"))]
    println!("  profile          Inspect client settings and manage offline sandboxes");
    #[cfg(all(feature = "profiles", target_os = "linux"))]
    println!("  skills           Inspect and select local instructions by digest");
    #[cfg(all(feature = "profiles", not(target_os = "linux")))]
    println!("  profile          Inspect client settings and preview changes offline");
    println!("{OPTIONS}");
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => help(),
        [arg] if arg == "-h" || arg == "--help" => help(),
        #[cfg(feature = "profiles")]
        [cmd, rest @ ..] if cmd == "profile" => return profile::run(rest),
        #[cfg(all(feature = "profiles", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "skills" => return skills::run(rest),
        #[cfg(feature = "inspect")]
        [cmd, ..] if cmd == "ask" || cmd == "session" || cmd == "resume" || cmd == "doctor" => {
            return inspect::run(&args);
        }
        #[cfg(any(feature = "inspect", feature = "remote"))]
        [cmd, rest @ ..] if cmd == "program" => return program::run(rest),
        #[cfg(all(any(feature = "inspect", feature = "remote"), target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "review" => return review::run(rest),
        #[cfg(all(feature = "inspect", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "mcp" => return mcp::run(rest),
        #[cfg(all(feature = "hub", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "hub" => return hub::run(rest),
        #[cfg(all(feature = "daemon", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "daemon" => return inspect::daemon::run(rest),
        #[cfg(all(feature = "inspect", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "import" => return import::run(rest),
        #[cfg(all(feature = "inspect", feature = "author", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "work" => return work::run(rest),
        #[cfg(all(feature = "fix", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "team" => return team::run(rest),
        #[cfg(all(feature = "fix", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "job" => return job::run(rest),
        #[cfg(all(feature = "fix", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "fix" => return fix::run(rest),
        #[cfg(all(feature = "remote", target_os = "linux"))]
        [cmd, rest @ ..] if cmd == "remote" => return remote::run(rest),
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

#[cfg(all(feature = "hub", target_os = "linux"))]
mod hub;

#[cfg(all(feature = "inspect", target_os = "linux"))]
mod import;

#[cfg(any(feature = "inspect", feature = "remote"))]
mod program;

#[cfg(feature = "inspect")]
mod render;

#[cfg(feature = "inspect")]
mod inspect;

#[cfg(all(feature = "terminal", target_os = "linux"))]
mod screen;

#[cfg(all(feature = "fix", target_os = "linux"))]
mod fix;

#[cfg(all(feature = "fix", target_os = "linux"))]
mod job;

#[cfg(all(feature = "fix", target_os = "linux"))]
mod team;

#[cfg(all(feature = "inspect", feature = "author", target_os = "linux"))]
mod work;

#[cfg(feature = "profiles")]
mod profile;

#[cfg(all(feature = "profiles", target_os = "linux"))]
mod skills;
