use kaji_runtime::review::{self, Action};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Usage: kaji review start DIR CATALOG NAME --file RELATIVE [--file RELATIVE ...]
       kaji review start-checked DIR CATALOG CHECK NAME --file RELATIVE [--file RELATIVE ...]
       kaji review skill SKILL_DIR
       kaji review start-skill DIR SKILL_DIR SKILL_DIGEST --file RELATIVE [--file RELATIVE ...]
       kaji review show DIR
       kaji review history DIR
       kaji review steer DIR DIGEST --file RELATIVE [--file RELATIVE ...]
       kaji review check DIR QUEUED_DIGEST
       kaji review run DIR DIGEST
       kaji review watch DIR ASSIGNMENT_DIGEST --until UNIX_SECONDS
       kaji review watch-all DIR ASSIGNMENT_DIGEST [DIR ASSIGNMENT_DIGEST ...] --until UNIX_SECONDS
       kaji review cancel DIR DIGEST

Select NAME.kaji from a trusted external catalog or inspect a skill before selecting it.
The skill digest pins both files. Use the session digest for steering, running or cancelling.
Run commits a single read-only report. Show retrieves its recorded contents.
Start-checked requires a queue request. Check must return true before run.
Watch authorizes one queued review until the deadline, at most one hour away.
Watch-all accepts up to 16 assignments and prints one private report per line.";

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() || matches!(args,[a] if a=="--help" || a=="-h") {
        println!("{HELP}");
        #[cfg(feature = "fix")]
        println!(
            "       kaji review start-message DIR CATALOG NAME BOARD_DIR BOARD_ID MESSAGE_REVISION --file RELATIVE ...
       kaji review start-next DIR CATALOG NAME BOARD_DIR BOARD_ID BOARD_REVISION --file RELATIVE ...
       kaji review start-inbox DIR CATALOG NAME BOARD_DIR BOARD_ID BOARD_REVISION FROM --file RELATIVE ...
       kaji review watch-inbox DIR DIGEST --until EPOCH_SECONDS

Start-inbox pins a sender and the current board revision without running anything.
Watch-inbox authorizes one later matching review until the given Unix timestamp."
        );
        return ExitCode::SUCCESS;
    }
    match command(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kaji review failed {e:?}");
            ExitCode::FAILURE
        }
    }
}

fn command(args: &[OsString]) -> io::Result<()> {
    let usage = || io::Error::new(io::ErrorKind::InvalidInput, HELP);
    let [op, dir, rest @ ..] = args else {
        return Err(usage());
    };
    let dir = Path::new(dir);
    if op == "watch-all" {
        let [pairs @ .., flag, until] = &args[1..] else {
            return Err(usage());
        };
        let (pairs, trailing) = pairs.as_chunks::<2>();
        if flag != "--until" || !trailing.is_empty() || !(1..=16).contains(&pairs.len()) {
            return Err(usage());
        }
        let until = until
            .to_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(usage)?;
        let mut assignments = Vec::new();
        for [path, digest] in pairs {
            assignments.push((Path::new(path), digest.to_str().ok_or_else(usage)?));
        }
        return review::watch_all(&assignments, until, print_review);
    }
    if op == "skill" && rest.is_empty() {
        let preview = review::skill(dir)?;
        let mut out = io::stdout().lock();
        serde_json::to_writer(&mut out, &preview)?;
        return writeln!(out);
    }
    if op == "history" && rest.is_empty() {
        let entries = review::history(dir)?;
        let mut out = io::stdout().lock();
        serde_json::to_writer(&mut out, &entries)?;
        return writeln!(out);
    }
    let review = match (op.to_str(), rest) {
        #[cfg(feature = "fix")]
        (
            Some("start-message" | "start-next"),
            [catalog, name, board, id, revision, files @ ..],
        ) => {
            let root = std::env::current_dir()?;
            let name = name.to_str().ok_or_else(usage)?;
            let id = id.to_str().ok_or_else(usage)?;
            let revision = revision
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(usage)?;
            let files = super::program::files(files).ok_or_else(usage)?;
            let message = if op == "start-next" {
                review::Message::next(&root, name, Path::new(board), id, revision)?
            } else {
                review::Message {
                    dir: board.into(),
                    board: id.into(),
                    revision,
                }
            };
            review::start_message(dir, &root, Path::new(catalog), name, message, files)?
        }
        #[cfg(feature = "fix")]
        (Some("start-inbox"), [catalog, name, board, id, revision, from, files @ ..]) => {
            let root = std::env::current_dir()?;
            let watch = review::InboxWatch {
                dir: board.into(),
                board: id.to_str().ok_or_else(usage)?.into(),
                after: revision
                    .to_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(usage)?,
                sender: from.to_str().ok_or_else(usage)?.into(),
            };
            review::start_inbox(
                dir,
                &root,
                Path::new(catalog),
                name.to_str().ok_or_else(usage)?,
                watch,
                super::program::files(files).ok_or_else(usage)?,
            )?
        }
        (Some("start"), [catalog, name, files @ ..]) => review::start(
            dir,
            &std::env::current_dir()?,
            Path::new(catalog),
            name.to_str().ok_or_else(usage)?,
            super::program::files(files).ok_or_else(usage)?,
        )?,
        (Some("start-checked"), [catalog, check, name, files @ ..]) => review::start_checked(
            dir,
            &std::env::current_dir()?,
            Path::new(catalog),
            check.to_str().ok_or_else(usage)?,
            name.to_str().ok_or_else(usage)?,
            super::program::files(files).ok_or_else(usage)?,
        )?,
        (Some("start-skill"), [skill, digest, files @ ..]) => review::start_skill(
            dir,
            &std::env::current_dir()?,
            Path::new(skill),
            digest.to_str().ok_or_else(usage)?,
            super::program::files(files).ok_or_else(usage)?,
        )?,
        (Some("show"), []) => review::show(dir)?,
        (Some("watch"), [digest, flag, until]) if flag == "--until" => review::watch(
            dir,
            digest.to_str().ok_or_else(usage)?,
            until
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(usage)?,
        )?,
        #[cfg(feature = "fix")]
        (Some("watch-inbox"), [digest, flag, until]) if flag == "--until" => review::watch_inbox(
            dir,
            digest.to_str().ok_or_else(usage)?,
            until
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(usage)?,
        )?,
        (Some(verb), [digest, files @ ..]) => {
            let action = match verb {
                "check" if files.is_empty() => Action::Check,
                "run" if files.is_empty() => Action::Run,
                "cancel" if files.is_empty() => Action::Cancel,
                "steer" => Action::Narrow(super::program::files(files).ok_or_else(usage)?),
                _ => return Err(usage()),
            };
            review::decide(dir, digest.to_str().ok_or_else(usage)?, action)?
        }
        _ => return Err(usage()),
    };
    print_review(review)
}

fn print_review(review: review::Review) -> io::Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &review)?;
    writeln!(out)?;
    out.flush()
}
