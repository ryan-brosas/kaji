use agent::{Action, Message, Provider};
use fabric::{MAX_INPUT, Program};
use std::{
    env,
    fs::File,
    io::{Error, Read, Result},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Usage: kaji run <program.json> <input.txt>";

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

fn execute() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => println!("{HELP}"),
        [command, path, input] if command == "run" => {
            let program = serde_json::from_str(&read(Path::new(path), 65536)?)?;
            let input = read(Path::new(input), MAX_INPUT)?;
            let history = agent::run(
                &mut Replay(Some(program)),
                "Run the supplied program".into(),
                &input,
                2,
            )?;
            if let Some(Message::Assistant(answer)) = history.last() {
                println!("{answer}");
            }
        }
        _ => return Err(Error::other(HELP)),
    }
    Ok(())
}

fn main() -> ExitCode {
    match execute() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kaji: {error}");
            ExitCode::FAILURE
        }
    }
}
