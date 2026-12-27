use kaji_runtime::program;
use serde_json::json;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const USAGE: &str = "Usage: kaji program check FILE
       kaji program run FILE --file RELATIVE [--file RELATIVE ...]

Check a kaji-rust/1 block or run it offline with up to 32 file grants.
Grants are relative to the working directory. Output is JSON.";

enum Command {
    Check,
    Run(Vec<String>),
}

pub(super) fn files(rest: &[OsString]) -> Option<Vec<String>> {
    let mut files = Vec::new();
    for pair in rest.chunks(2) {
        let [flag, file] = pair else { return None };
        if flag != "--file" || files.len() == 32 {
            return None;
        }
        files.push(file.to_str()?.to_owned());
    }
    program::validate_files(&files).ok()?;
    Some(files)
}

fn parse(args: &[OsString]) -> Option<(&Path, Command)> {
    let [verb, path, rest @ ..] = args else {
        return None;
    };
    let command = match verb.to_str()? {
        "check" if rest.is_empty() => Command::Check,
        "run" => Command::Run(files(rest)?),
        _ => return None,
    };
    Some((Path::new(path), command))
}

fn execute(path: &Path, command: Command) -> Result<ExitCode, Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    let (source, _) = program::source(path)?;
    #[cfg(not(target_os = "linux"))]
    let source = super::read(path, 8192)?;
    let (output, success) = match command {
        Command::Check => (
            json!({"v": 1, "language": "kaji-rust/1", "bounds": program::check(&source)?}),
            true,
        ),
        Command::Run(files) => {
            let report = program::run(Path::new("."), files, &source)?;
            let success = report.result.is_ok();
            let output = json!({
                "v": 1,
                "language": "kaji-rust/1",
                "result": report.result,
                "evidence": report.evidence,
                "calls": report.calls,
                "bytes_read": report.bytes_read,
            });
            (output, success)
        }
    };
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{output}")?;
    stdout.flush()?;
    Ok(if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub fn run(args: &[OsString]) -> ExitCode {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let Some((path, command)) = parse(args) else {
        eprintln!("{USAGE}");
        return 2.into();
    };
    execute(path, command).unwrap_or_else(|error| {
        eprintln!("kaji: {error}");
        ExitCode::FAILURE
    })
}
