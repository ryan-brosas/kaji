//! Operator decisions for one durable local coding session.
use kaji_runtime::fix::{author::EditMode, work};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Investigate, edit, test and delegate a review in one session

  kaji work plan DIR TASK.json
  kaji work plan-batch DIR TASK.json
  kaji work plan-files DIR TASK.json
  kaji work run DIR AUTHORIZATION
  kaji work cancel DIR AUTHORIZATION
  kaji work show DIR
  kaji work accept DIR REVIEW_DIGEST
  kaji work discard DIR REVIEW_DIGEST
  kaji work patch DIR

Use plan for one edit or plan-batch for up to 16 edits in one file.
Use plan-files for up to 16 edits across all 2–4 editable files.
Use a new DIR and a host task file outside the checkout. Review the plan
before authorizing model requests and the isolated tests. Repeat run with
the same authorization to resume. Review the verdict and patch before
accepting. The original checkout stays unchanged.";

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() || matches!(args, [a] if a == "--help" || a == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let Some(words) = args.iter().map(|s| s.to_str()).collect::<Option<Vec<_>>>() else {
        eprintln!("Expected UTF-8 arguments");
        return ExitCode::from(2);
    };
    match command(&words) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kaji work failed {e}");
            ExitCode::FAILURE
        }
    }
}

fn command(args: &[&str]) -> io::Result<()> {
    let result = match args {
        [op @ ("plan" | "plan-batch" | "plan-files"), dir, name] => {
            let root = std::env::current_dir()?.canonicalize()?;
            let path = Path::new(name).canonicalize()?;
            if path.starts_with(&root) || !path.is_file() {
                return Err(io::Error::other(
                    "use a host task file outside the checkout",
                ));
            }
            let task = serde_json::from_str(&super::read(&path, 128 * 1024)?)?;
            match *op {
                "plan-files" => work::plan_files(&root, Path::new(dir), task)?,
                "plan-batch" => work::plan_with_mode(&root, Path::new(dir), task, EditMode::Batch)?,
                _ => work::plan(&root, Path::new(dir), task)?,
            }
        }
        ["run", dir, authorization] => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(work::run(Path::new(dir), authorization))?,
        ["show", dir] => work::show(Path::new(dir))?,
        ["cancel", dir, authorization] => work::cancel(Path::new(dir), authorization)?,
        ["accept", dir, digest] => work::accept(Path::new(dir), digest)?,
        ["discard", dir, digest] => work::discard(Path::new(dir), digest)?,
        ["patch", dir] => {
            let report = work::show(Path::new(dir))?;
            return io::stdout()
                .lock()
                .write_all(report.accepted_patch()?.as_bytes());
        }
        _ => return Err(io::Error::other(HELP)),
    };
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &result)?;
    writeln!(out)
}
