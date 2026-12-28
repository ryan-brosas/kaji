//! Operator decisions for one durable local coding session.
use kaji_runtime::fix::{author::EditMode, work};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};
use tokio::signal::unix::{SignalKind, signal};

const HELP: &str = "Investigate, edit, test and delegate a review in one session

  kaji work plan DIR TASK.json
  kaji work plan-batch DIR TASK.json
  kaji work plan-files DIR TASK.json
  kaji work run DIR AUTHORIZATION
  kaji work supervise DIR AUTHORIZATION
  kaji work cancel DIR AUTHORIZATION
  kaji work show DIR
  kaji work usage DIR
  kaji work accept DIR REVIEW_DIGEST
  kaji work discard DIR REVIEW_DIGEST
  kaji work patch DIR

Use plan for one edit or plan-batch for up to 16 edits in one file.
Use plan-files for up to 16 edits across all 2–4 editable files.
Append --team BOARD TASK to any plan command to use the current claim
and reserve its model allowance from the board when the plan runs.
Add --await-approval after TASK to pause until the lead approves the proposed fix.
For a recorded proposal, supervise waits for that approval and resumes the
same plan. Ctrl-C ends the wait. The original deadline still applies.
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
    let result = match words.as_slice() {
        ["supervise", dir, authorization] => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .and_then(|rt| rt.block_on(supervise(Path::new(dir), authorization))),
        _ => command(&words).map(|()| ExitCode::SUCCESS),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("kaji work failed {e}");
            ExitCode::FAILURE
        }
    }
}

// Observe the durable proposal without holding either writer across a wait.
// Once admitted, let the normal runner finish at a journal boundary.
async fn supervise(dir: &Path, authorization: &str) -> io::Result<ExitCode> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut timer = tokio::time::interval(Duration::from_secs(1));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut announced = false;
    loop {
        tokio::select! {
            biased;
            _ = interrupt.recv() => return Ok(130.into()),
            _ = terminate.recv() => return Ok(143.into()),
            _ = timer.tick() => (),
        }
        match work::approval_status(dir, authorization)? {
            work::ApprovalStatus::Waiting { expires } => {
                if !announced {
                    writeln!(
                        io::stderr().lock(),
                        "waiting for team approval until {expires}"
                    )?;
                    announced = true;
                }
            }
            work::ApprovalStatus::Ready => break,
        }
    }
    // The observation above grants no authority. Reopen the work journal
    // and recheck all permissions, source revisions and the team plan.
    let work = work::run(dir, authorization).await?;
    report(&work)?;
    Ok(ExitCode::SUCCESS)
}

fn command(args: &[&str]) -> io::Result<()> {
    let result = match args {
        [
            op @ ("plan" | "plan-batch" | "plan-files"),
            dir,
            name,
            rest @ ..,
        ] => {
            let root = std::env::current_dir()?.canonicalize()?;
            let path = Path::new(name).canonicalize()?;
            if path.starts_with(&root) || !path.is_file() {
                return Err(io::Error::other(
                    "use a host task file outside the checkout",
                ));
            }
            let task = serde_json::from_str(&super::read(&path, 128 * 1024)?)?;
            let dir = Path::new(dir);
            match rest {
                ["--team", board, name, flags @ ..]
                    if matches!(flags, [] | ["--await-approval"]) =>
                {
                    let scope = match *op {
                        "plan-files" => work::EditScope::Files,
                        "plan-batch" => work::EditScope::Batch,
                        _ => work::EditScope::Single,
                    };
                    let plan = if flags.is_empty() {
                        work::plan_for_team
                    } else {
                        work::plan_for_team_approval
                    };
                    plan(&root, dir, task, scope, Path::new(board), name)?
                }
                [] if *op == "plan-files" => work::plan_files(&root, dir, task)?,
                [] if *op == "plan-batch" => {
                    work::plan_with_mode(&root, dir, task, EditMode::Batch)?
                }
                [] => work::plan(&root, dir, task)?,
                _ => return Err(io::Error::other(HELP)),
            }
        }
        ["run", dir, authorization] => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(work::run(Path::new(dir), authorization))?,
        ["show", dir] => work::show(Path::new(dir))?,
        ["usage", dir] => {
            let usage = tokio::runtime::Builder::new_current_thread()
                .build()?
                .block_on(work::usage(Path::new(dir)))
                .map_err(|_| io::Error::other("cannot verify work usage"))?;
            let mut out = io::stdout().lock();
            serde_json::to_writer(&mut out, &usage)?;
            return writeln!(out);
        }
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
    report(&result)
}

fn report(work: &work::Work) -> io::Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, work)?;
    writeln!(out)
}
