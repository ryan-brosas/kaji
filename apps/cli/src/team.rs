//! Local commands are operator-only. The one-shot helper uses a fixed binding.
#[cfg(feature = "terminal")]
mod view;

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
       kaji team trace DIR MEMBER BOARD_ID [--through CURSOR]
       kaji team evidence DIR FIX_DIR BOARD_ID TASK EPOCH PLAN REVIEWER DIGEST
       kaji team integrate DIR BOARD_ID LEFT_TASK RIGHT_TASK NEW_DIR [--resolve PATCH]
       kaji team context DIR MEMBER BOARD_ID [--search TEXT]
       kaji team inbox DIR MEMBER BOARD_ID AFTER_REVISION
       kaji team deliveries DIR MEMBER BOARD_ID

Create a local team, submit a revision-bound request or inspect the board.
Use a private directory outside the project. Use team show for JSON.";

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() || matches!(args, [a] if a=="-h" || a=="--help") {
        println!("{USAGE}");
        #[cfg(feature = "terminal")]
        println!("       kaji team view DIR BOARD_ID    Browse a board in a terminal (read-only)");
        #[cfg(feature = "remote")]
        println!("       kaji team peer-helper /private/BINDING.json (forced SSH command)");
        return ExitCode::SUCCESS;
    }
    #[cfg(feature = "remote")]
    if let [op, path] = args
        && op == "peer-helper"
    {
        use crate::remote::ssh::Helper;
        use kaji_runtime::fix::team::peer;
        let path = path.clone();
        if Helper::Team
            .serve_raw(move |bytes| {
                let request: peer::Envelope = serde_json::from_slice(bytes).ok()?;
                let result = peer::dispatch(Path::new(&path), &request).ok()?;
                Some(serde_json::json!({"request":request,"result":result}))
            })
            .is_some()
        {
            return ExitCode::SUCCESS;
        }
        eprintln!("Team request unconfirmed");
        return ExitCode::FAILURE;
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
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, USAGE);
    #[cfg(feature = "terminal")]
    if let [op, dir, board] = args
        && op == "view"
    {
        return view::show(Path::new(dir), board.to_str().ok_or_else(invalid)?);
    }
    let mut out = io::stdout().lock();
    match args {
        [op, dir, board, left, right, child, rest @ ..] if op == "integrate" => {
            let resolution = match rest {
                [] => None,
                [flag, file] if flag == "--resolve" => {
                    Some(super::read(Path::new(file), kaji_runtime::fix::MAX_PATCH)?)
                }
                _ => return Err(invalid()),
            };
            let tasks = [
                left.to_str().ok_or_else(invalid)?,
                right.to_str().ok_or_else(invalid)?,
            ];
            let proposal = team::integrate(
                Path::new(dir),
                board.to_str().ok_or_else(invalid)?,
                tasks,
                Path::new(child),
                resolution,
            )?;
            serde_json::to_writer(&mut out, &proposal)?;
        }
        [op, dir, fix, board, task, epoch, plan, reviewer, digest] if op == "evidence" => {
            let request = team::ReviewKey {
                board: board.to_str().ok_or_else(invalid)?,
                task: task.to_str().ok_or_else(invalid)?,
                epoch: epoch
                    .to_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(invalid)?,
                plan: plan
                    .to_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(invalid)?,
                reviewer: reviewer.to_str().ok_or_else(invalid)?,
                digest: digest.to_str().ok_or_else(invalid)?,
            };
            let evidence = team::review_evidence(Path::new(dir), Path::new(fix), request)?;
            serde_json::to_writer(&mut out, &evidence)?;
        }
        [op, dir] if op == "show" => serde_json::to_writer(&mut out, &team::show(Path::new(dir))?)?,
        [op, dir, actor, id, flags @ ..] if op == "trace" => {
            let through = match flags {
                [] => None,
                [flag, cursor] if flag == "--through" => Some(cursor.to_str().ok_or_else(invalid)?),
                _ => return Err(invalid()),
            };
            let page = team::trace(
                Path::new(dir),
                actor.to_str().ok_or_else(invalid)?,
                id.to_str().ok_or_else(invalid)?,
                through,
            )?;
            serde_json::to_writer(&mut out, &page)?;
        }
        [op, dir, actor, id, flags @ ..] if op == "context" => {
            let search = match flags {
                [] => None,
                [flag, term] if flag == "--search" => Some(term.to_str().ok_or_else(invalid)?),
                _ => return Err(invalid()),
            };
            let context = team::context(
                Path::new(dir),
                actor.to_str().ok_or_else(invalid)?,
                id.to_str().ok_or_else(invalid)?,
                search,
            )?;
            serde_json::to_writer(&mut out, &context)?;
        }
        [op, dir, actor, id, after] if op == "inbox" => {
            let after = after
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(invalid)?;
            let board = team::show(Path::new(dir))?;
            serde_json::to_writer(
                &mut out,
                &board.inbox(
                    actor.to_str().ok_or_else(invalid)?,
                    id.to_str().ok_or_else(invalid)?,
                    after,
                )?,
            )?;
        }
        [op, dir, actor, id] if op == "deliveries" => {
            let board = team::show(Path::new(dir))?;
            let entries = board.deliveries(
                actor.to_str().ok_or_else(invalid)?,
                id.to_str().ok_or_else(invalid)?,
            )?;
            serde_json::to_writer(&mut out, &entries)?;
        }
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
