use kaji_runtime::program;
use serde_json::json;
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

const USAGE: &str = "Usage: kaji program check FILE [--payloads-stdin]
       kaji program run FILE [--payloads-stdin] [--isolated] [--expect-image ID] --file RELATIVE [--file RELATIVE ...]

Check a kaji-rust/1 block or run it offline with up to 32 file grants.
Use --payloads-stdin to supply one JSON object of named strings.
Use --isolated on Linux to run the VM in a restricted worker with a 10-second deadline.
Use the image ID from check to require the same compiled program.
Grants are relative to the working directory. Output is JSON.";

enum Command {
    Check,
    Run(Vec<String>, Option<String>, bool),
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

fn parse(args: &[OsString]) -> Option<(&Path, bool, Command)> {
    let [verb, path, rest @ ..] = args else {
        return None;
    };
    let (payloads, rest) = match rest {
        [flag, rest @ ..] if flag == "--payloads-stdin" => (true, rest),
        _ => (false, rest),
    };
    let command = match verb.to_str()? {
        "check" if rest.is_empty() => Command::Check,
        "run" => {
            let (isolated, rest) = match rest {
                [flag, rest @ ..] if flag == "--isolated" && cfg!(target_os = "linux") => {
                    (true, rest)
                }
                _ => (false, rest),
            };
            let (expected, rest) = match rest {
                [flag, value, rest @ ..] if flag == "--expect-image" => {
                    let id = value.to_str()?;
                    if id.len() != 64
                        || !id
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    {
                        return None;
                    }
                    (Some(id.to_owned()), rest)
                }
                _ => (None, rest),
            };
            Command::Run(files(rest)?, expected, isolated)
        }
        _ => return None,
    };
    Some((Path::new(path), payloads, command))
}

fn execute(
    path: &Path,
    payloads: bool,
    command: Command,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    let (source, _) = program::source(path)?;
    #[cfg(not(target_os = "linux"))]
    let source = super::read(path, 8192)?;
    let inputs = if payloads {
        let mut bytes = Vec::new();
        io::stdin().take(65537).read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err("invalid_payloads".into());
        }
        program::decode_object(&bytes)
            .and_then(|object| serde_json::from_value(object).ok())
            .ok_or("invalid_payloads")?
    } else {
        Default::default()
    };
    let invocation = program::Invocation::bind(&source, inputs)?;
    let (output, success) = match command {
        Command::Check => {
            let mut output = serde_json::to_value(invocation.requirements())?;
            output["v"] = json!(1);
            output["language"] = json!("kaji-rust/1");
            (output, true)
        }
        Command::Run(files, expected, isolated) => {
            let report = if isolated {
                #[cfg(target_os = "linux")]
                {
                    invocation.run_isolated(Path::new("."), files, expected.as_deref())?
                }
                #[cfg(not(target_os = "linux"))]
                {
                    return Err("guest_sandbox_unavailable".into());
                }
            } else {
                invocation.run(Path::new("."), files, expected.as_deref())?
            };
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
    #[cfg(target_os = "linux")]
    if matches!(args,[flag] if flag=="--worker") {
        return if program::isolated_worker().is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let Some((path, payloads, command)) = parse(args) else {
        eprintln!("{USAGE}");
        return 2.into();
    };
    execute(path, payloads, command).unwrap_or_else(|error| {
        eprintln!("kaji: {error}");
        ExitCode::FAILURE
    })
}
