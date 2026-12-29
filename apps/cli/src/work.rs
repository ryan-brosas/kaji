//! Operator decisions for one durable local coding session.
use kaji_runtime::fix::{author::EditMode, work};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};
use tokio::signal::unix::{Signal, SignalKind, signal};

const HELP: &str = "Investigate, edit, test and delegate a review in one session

  kaji work plan DIR TASK.json
  kaji work plan-batch DIR TASK.json
  kaji work plan-files DIR TASK.json
  kaji work plan-create DIR TASK.json
  kaji work run DIR AUTHORIZATION
  kaji work supervise DIR AUTHORIZATION
  kaji work supervise-board BOARD DIR AUTHORIZATION [DIR AUTHORIZATION ...]
  kaji work supervise-boards ABSOLUTE_LIST.json [ABSOLUTE_LIST.json ...]
  kaji work wake-board ABSOLUTE_LIST.json
  kaji work cancel DIR AUTHORIZATION
  kaji work show DIR
  kaji work usage DIR
  kaji work accept DIR REVIEW_DIGEST
  kaji work discard DIR REVIEW_DIGEST
  kaji work patch DIR

Use plan for one edit or plan-batch for up to 16 edits in one file.
Use plan-files for up to 16 edits across all 2–4 editable files.
Use plan-create for one absent path in editable and existing sources in files.
Append --team BOARD TASK to any plan command to use the current claim
and reserve its model allowance from the board when the plan runs.
Add --await-approval after TASK to pause until the lead approves the proposed fix.
For a recorded proposal, supervise waits for that approval and resumes the
same plan. Ctrl-C ends the wait. The original deadline still applies.
For multiple recorded proposals on one board, supervise-board watches
the listed tasks in the foreground and reports each result as a JSON line.
Use supervise-boards with one private wake list per board to watch up to
16 boards together. Each result names the board and the proposal index.
For a host timer, wake-board reads a private list of recorded proposals,
reports ready or blocked entries and exits without waiting for approvals.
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
        ["supervise", dir, authorization] => block_on(supervise(Path::new(dir), authorization)),
        ["supervise-board", board, items @ ..] if !items.is_empty() => {
            block_on(supervise_board(Path::new(board), items))
        }
        ["supervise-boards", lists @ ..] => block_on(supervise_boards(lists)),
        ["wake-board", path] => block_on(wake_board(Path::new(path))),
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

fn block_on<T>(task: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(task)
}

struct ApprovalPoll {
    interrupt: Signal,
    terminate: Signal,
    timer: tokio::time::Interval,
}

impl ApprovalPoll {
    fn new() -> io::Result<Self> {
        let mut timer = tokio::time::interval(Duration::from_secs(1));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
            timer,
        })
    }

    async fn wait(&mut self) -> Option<ExitCode> {
        tokio::select! {
            biased;
            _ = self.interrupt.recv() => Some(130.into()),
            _ = self.terminate.recv() => Some(143.into()),
            _ = self.timer.tick() => None,
        }
    }
}

// Observe the durable proposal without holding either writer across a wait.
// Once admitted, let the normal runner finish at a journal boundary.
async fn supervise(dir: &Path, authorization: &str) -> io::Result<ExitCode> {
    let mut poll = ApprovalPoll::new()?;
    let mut announced = false;
    loop {
        if let Some(code) = poll.wait().await {
            return Ok(code);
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

async fn supervise_board(board: &Path, items: &[&str]) -> io::Result<ExitCode> {
    let (pairs, []) = items.as_chunks::<2>() else {
        return Err(io::Error::other(HELP));
    };
    let poll = ApprovalPoll::new()?;
    let proposals: Vec<_> = pairs
        .iter()
        .map(|[dir, auth]| (Path::new(dir), *auth))
        .collect();
    let group = work::BoardSupervisor::open(board, &proposals)?;
    writeln!(
        io::stderr().lock(),
        "watching {} recorded proposals",
        proposals.len()
    )?;
    drive_boards(group.into(), poll, Mode::Board).await
}

async fn wake_board(path: &Path) -> io::Result<ExitCode> {
    let poll = ApprovalPoll::new()?;
    let list = work::WakeList::load(path)?;
    drive_boards(list.open()?.into(), poll, Mode::Once).await
}

async fn supervise_boards(paths: &[&str]) -> io::Result<ExitCode> {
    if !(1..=work::BoardSchedule::MAX_BOARDS).contains(&paths.len()) {
        return Err(io::Error::other(HELP));
    }
    let poll = ApprovalPoll::new()?;
    let lists = paths
        .iter()
        .map(|path| work::WakeList::load(Path::new(path)))
        .collect::<io::Result<Vec<_>>>()?;
    let schedule = work::BoardSchedule::open(&lists)?;
    writeln!(
        io::stderr().lock(),
        "watching {} recorded boards",
        lists.len()
    )?;
    drive_boards(schedule, poll, Mode::Boards).await
}

enum Mode {
    Once,
    Board,
    Boards,
}

async fn drive_boards(
    mut group: work::BoardSchedule<'_>,
    mut poll: ApprovalPoll,
    mode: Mode,
) -> io::Result<ExitCode> {
    let mut exit = ExitCode::SUCCESS;
    while !group.is_empty() {
        if let Some(code) = poll.wait().await {
            return Ok(code);
        }
        if let Some((board, index, result)) = group.advance().await {
            let mut line = match result {
                Ok(digest) => {
                    serde_json::json!({"index":index,"status":"reviewed","digest":digest})
                }
                Err(_) => {
                    exit = ExitCode::FAILURE;
                    serde_json::json!({"index":index,"status":"blocked"})
                }
            };
            if matches!(mode, Mode::Boards) {
                line["board"] = board.into();
            }
            writeln!(io::stdout().lock(), "{line}")?;
            // Let a queued signal stop admission after a blocking verification.
            if matches!(mode, Mode::Board) {
                poll.timer.reset();
            } else {
                poll.timer.reset_immediately();
            }
        } else if matches!(mode, Mode::Once) {
            break;
        }
    }
    Ok(exit)
}

fn command(args: &[&str]) -> io::Result<()> {
    let result = match args {
        [
            op @ ("plan" | "plan-batch" | "plan-files" | "plan-create"),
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
                        "plan-create" => work::EditScope::Create,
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
                [] if *op == "plan-create" => work::plan_create(&root, dir, task)?,
                [] if *op == "plan-files" => work::plan_files(&root, dir, task)?,
                [] if *op == "plan-batch" => {
                    work::plan_with_mode(&root, dir, task, EditMode::Batch)?
                }
                [] => work::plan(&root, dir, task)?,
                _ => return Err(io::Error::other(HELP)),
            }
        }
        ["run", dir, authorization] => block_on(work::run(Path::new(dir), authorization))?,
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
