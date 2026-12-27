//! One trusted local operator mediates the board. Actor labels are attribution.
use kaji_runtime::fix::team;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const USAGE: &str = "Usage: kaji team create DIR REQUEST.json
       kaji team send DIR REQUEST.json
       kaji team show DIR

Create a local team, submit a revision-bound request or inspect the board.
Use a private directory outside the project. Output is JSON.";

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() || matches!(args, [a] if a=="-h" || a=="--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match command(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kaji team failed {error:?}");
            ExitCode::FAILURE
        }
    }
}

fn command(args: &[OsString]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    match args {
        [op, dir] if op == "show" => serde_json::to_writer(&mut out, &team::show(Path::new(dir))?)?,
        [op, dir, file] if op == "create" || op == "send" => {
            let json = super::read(Path::new(file), team::MAX_REQUEST)?;
            let dir = Path::new(dir);
            if op == "create" {
                serde_json::to_writer(&mut out, &team::create(dir, serde_json::from_str(&json)?)?)?;
            } else {
                serde_json::to_writer(&mut out, &team::send(dir, serde_json::from_str(&json)?)?)?;
            }
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    }
    writeln!(out)
}
