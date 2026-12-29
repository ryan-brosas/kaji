//! One detached verification per fix proposal. The launch receipt records
//! submission and liveness. Only the fix journal can authorize patch export.
use kaji_runtime::{
    fix::{self, Decision, Review, Step},
    session::Error as SessionError,
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions, TryLockError},
    io::{self, Error, ErrorKind, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const HELP: &str = "Run an approved local fix verification after disconnecting

  kaji job start DIR DIGEST
  kaji job show DIR ID
  kaji job stop DIR ID
  kaji job collect DIR ID
  kaji job leases DIR [--availability]

Review 'kaji fix show DIR' before starting. Use the proposal digest for start.
ID is the fix session ID. Repeating start never retries an uncertain test.
Review the evidence and use 'kaji fix accept DIR DIGEST' with the latest
digest before collecting the patch on stdout.";

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() || matches!(args, [help] if help == "--help" || help == "-h") {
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
            eprintln!("kaji job failed {e:?}");
            ExitCode::FAILURE
        }
    }
}

fn deny(message: &'static str) -> Error {
    Error::new(ErrorKind::PermissionDenied, message)
}

fn store_error(e: &Error) -> Option<SessionError> {
    e.get_ref()?.downcast_ref::<SessionError>().copied()
}

// A live writer can be opening or closing SQLite's WAL and shared memory
// files. Retry just the read-only snapshot across that short transition.
fn inspect(dir: &Path) -> io::Result<Review> {
    let mut view = Review::show(dir);
    for _ in 0..3 {
        if !view.as_ref().is_err_and(|e| {
            matches!(
                store_error(e),
                Some(SessionError::Denied | SessionError::Unconfirmed)
            )
        }) {
            break;
        }
        thread::sleep(Duration::from_millis(10));
        view = Review::show(dir);
    }
    view
}

fn command(args: &[&str]) -> io::Result<()> {
    if let ["leases", dir] | ["leases", dir, "--availability"] = args {
        let result = if args.len() == 3 {
            serde_json::to_value(fix::lease::availability(Path::new(dir))?)?
        } else {
            let (ledger, conflicts) = fix::lease::inspect(Path::new(dir))?;
            json!({
                "committed_microusd":ledger.committed_microusd().to_string(),
                "recovery":ledger.recovery(),
                "inventory_conflicts":conflicts,
                "ledger":ledger
            })
        };
        let mut out = io::stdout().lock();
        serde_json::to_writer(&mut out, &result)?;
        writeln!(out)?;
        return out.flush();
    }
    let [
        op @ ("start" | "show" | "stop" | "collect" | "--worker"),
        dir,
        key,
    ] = args
    else {
        return Err(Error::new(ErrorKind::InvalidInput, "see kaji job --help"));
    };
    let dir = Path::new(dir);
    let review = inspect(dir)?;
    let mut stdout = io::stdout().lock();
    let result = if *op == "start" {
        start(dir, &review, key)?
    } else {
        if *op != "--worker" && *key != review.session {
            return Err(deny("wrong job ID"));
        }
        let receipt = Receipt::find(dir, &review.session)?.ok_or_else(|| deny("unknown job"))?;
        match *op {
            "--worker" if receipt.digest == *key => return receipt.work(dir),
            "--worker" => return Err(deny("wrong approval digest")),
            "collect" => {
                stdout.write_all(review.accepted_patch()?.as_bytes())?;
                return stdout.flush();
            }
            "stop" => {
                review.request_stop(dir)?;
                receipt.show(dir, &review)?
            }
            _ => receipt.show(dir, &review)?,
        }
    };
    serde_json::to_writer(&mut stdout, &result)?;
    writeln!(stdout)?;
    stdout.flush()
}

// The atomic create_new name is the entire submission key, even if the
// client disappears before writing a byte or receiving its acknowledgement.
struct Receipt {
    path: PathBuf,
    digest: String,
}

impl Receipt {
    fn find(dir: &Path, id: &str) -> io::Result<Option<Self>> {
        let prefix = format!("job-{id}-");
        let mut receipt = None;
        let owner = dir.metadata()?.uid();
        for entry in dir.read_dir()? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(digest) = name.to_str().and_then(|n| n.strip_prefix(&prefix)) else {
                continue;
            };
            let m = entry.metadata()?;
            if receipt.is_some()
                || digest.len() != 64
                || !digest.bytes().all(|b| b.is_ascii_hexdigit())
                || !m.is_file()
                || m.nlink() != 1
                || m.uid() != owner
                || m.mode() & 0o077 != 0
            {
                return Err(deny("unexpected job receipt, preserve for inspection"));
            }
            receipt = Some(Self {
                path: entry.path(),
                digest: digest.to_owned(),
            });
        }
        Ok(receipt)
    }

    fn work(&self, dir: &Path) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(&self.path)?;
        file.lock()?;
        if file.metadata()?.len() != 0 {
            return Err(deny("job was already claimed"));
        }
        file.write_all(b"started\n")?;
        file.sync_all()?;
        // The writer checks the original digest again under the session
        // lease. Never automatically resume a partially executed verification.
        let start = Instant::now();
        while let Err(e) = fix::decide(dir, &self.digest, Decision::Verify) {
            // Concurrent readers can briefly exclude the writer. Busy is
            // returned before admission. No other error is safe to retry.
            if store_error(&e) == Some(SessionError::Busy)
                && start.elapsed() < Duration::from_secs(1)
                && inspect(dir).is_ok_and(|view| view.digest == self.digest)
            {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            writeln!(
                file,
                "failed {}",
                e.to_string().chars().take(256).collect::<String>()
            )?;
            file.sync_all()?;
            return Err(e);
        }
        Ok(())
    }

    fn show(&self, dir: &Path, review: &Review) -> io::Result<Value> {
        let file = File::open(&self.path)?;
        let mut message = Vec::new();
        let running = match file.try_lock_shared() {
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Error(e)) => return Err(e),
            Ok(()) => {
                (&file).take(2048).read_to_end(&mut message)?;
                false
            }
        };
        // Do not expose an actionable handoff while the worker still
        // owns the fix writer. Refresh after acquiring the receipt lock.
        let fresh;
        let review = if running {
            review
        } else {
            fresh = inspect(dir)?;
            if fresh.session != review.session {
                return Err(deny("job session changed"));
            }
            &fresh
        };
        let message = str::from_utf8(&message).unwrap_or_default();
        let failure = message
            .strip_prefix("started\n")
            .unwrap_or(message)
            .strip_suffix('\n')
            .and_then(|line| line.strip_prefix("failed "));
        let mut copies = Vec::new();
        for entry in dir.read_dir()? {
            let name = entry?.file_name();
            if name.as_encoded_bytes().starts_with(b"test-copy-") {
                copies.push(name.to_string_lossy().into_owned());
            }
        }
        let stop_requested = review.stop_requested(dir)?;
        let status = match review.steps().last() {
            _ if running && stop_requested => "stopping",
            _ if running => "running",
            Some(Step::Stopped) => "stopped",
            Some(Step::Accepted) => "accepted",
            Some(Step::Cleaned) => "cleaned",
            Some(Step::Discarded) => "cleanup_pending",
            Some(Step::Failed { .. }) => "failed",
            Some(Step::Candidate { report }) if report.success => "awaiting_acceptance",
            Some(Step::Candidate { .. }) => "failed",
            Some(Step::Proposed { .. }) if failure.is_some() => "start_failed",
            _ => "uncertain",
        };
        Ok(json!({
            "id":review.session, "status":status, "error":failure,
            "cleanup_pending":status=="cleanup_pending" || (!running && !copies.is_empty()),
            "test_copies":copies, "review":review, "stop_requested":stop_requested
        }))
    }
}

fn check_window(expires: u64) -> io::Result<()> {
    if SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Error::other)?
        .as_secs()
        >= expires
    {
        return Err(deny("approval window expired"));
    }
    Ok(())
}

fn start(dir: &Path, review: &Review, digest: &str) -> io::Result<Value> {
    let id = &review.session;
    let prior = |receipt: Receipt| {
        if receipt.digest != digest {
            return Err(deny("wrong approval digest"));
        }
        let status = receipt.show(dir, review)?["status"].take();
        Ok(json!({"id":id, "status":status, "reused":true}))
    };
    if let Some(receipt) = Receipt::find(dir, id)? {
        return prior(receipt);
    }
    let Some(Step::Proposed { expires, .. }) = review.steps().last() else {
        return Err(deny("inspect a current proposal before starting"));
    };
    if review.digest != digest {
        return Err(deny("stale decision, inspect the current fix session"));
    }
    check_window(*expires)?;
    let dir = dir.canonicalize()?;
    let path = dir.join(format!("job-{id}-{digest}"));
    let mut file = match OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
    {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            return prior(Receipt::find(&dir, id)?.ok_or_else(|| deny("unconfirmed submission"))?);
        }
        other => other?,
    };
    file.sync_all()?;
    File::open(&dir)?.sync_all()?;
    // A separate process group and no connection to the invoking terminal
    // let a short-lived CLI hand off the work, including on a broken pipe.
    if let Err(error) = Command::new("/proc/self/exe")
        .args(["job", "--worker"])
        .arg(&dir)
        .arg(digest)
        .process_group(0)
        .current_dir("/")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        writeln!(file, "failed worker launch")?;
        file.sync_all()?;
        return Err(error);
    }
    Ok(json!({"id":id, "status":"submitted", "reused":false}))
}

#[test]
fn expired_approval_is_not_submitted() {
    assert_eq!(
        check_window(0).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
}

/// Selected only by the operator's forced command. The wire cannot switch
/// from a patch to a draft or provide a child directory.
#[cfg(feature = "remote")]
pub(crate) enum Assignment {
    Proposal,
    #[cfg(feature = "author")]
    Draft,
}

/// The forced SSH account can operate on just the prearranged session.
/// Recheck both keys even on reads. The receipt keeps the original digest
/// after a verification has advanced the journal.
#[cfg(feature = "remote")]
pub(crate) fn remote(
    assignment: Assignment,
    op: &str,
    id: &str,
    digest: &str,
) -> io::Result<Value> {
    let root = Path::new(".kaji-remote-job");
    let dir = match assignment {
        Assignment::Proposal => root,
        #[cfg(feature = "author")]
        Assignment::Draft => Path::new(".kaji-remote-job/fix"),
    };
    let review = inspect(dir)?;
    #[cfg(feature = "author")]
    if matches!(assignment, Assignment::Draft) {
        let draft = kaji_runtime::fix::author::show(root)?;
        if review.proposal().draft.as_ref() != Some(&draft.digest) {
            return Err(deny("wrong authoring draft"));
        }
    }
    if review.session != id {
        return Err(deny("wrong job ID"));
    }
    if op == "start" {
        return start(dir, &review, digest);
    }
    let Some(receipt) = Receipt::find(dir, id)? else {
        if op == "show"
            && review.digest == digest
            && matches!(review.steps().last(), Some(Step::Proposed { .. }))
        {
            return Ok(json!({"id":id,"status":"not_submitted"}));
        }
        return Err(deny("unknown job"));
    };
    if receipt.digest != digest {
        return Err(deny("wrong approval digest"));
    }
    match op {
        "collect" => Ok(
            json!({"id":id,"status":"accepted","digest":review.digest,"patch":review.accepted_patch()?}),
        ),
        "show" => {
            // Derive the reports from the same refreshed snapshot as the status.
            // Never export the path, arguments, raw worker errors or pending patch.
            let state = receipt.show(dir, &review)?;
            let snapshot = &state["review"];
            let steps = snapshot["steps"]
                .as_array()
                .ok_or_else(|| deny("missing steps"))?;
            let report = |name: &str| {
                steps
                    .iter()
                    .find(|step| step["step"] == name)
                    .map(|step| &step["report"])
            };
            Ok(
                json!({"id":id,"status":state["status"],"cleanup_pending":state["cleanup_pending"],
                "digest":snapshot["digest"],"revision":snapshot["revision"],
                "baseline":report("baseline"),"candidate":report("candidate")}),
            )
        }
        _ => Err(deny("unexpected job operation")),
    }
}
