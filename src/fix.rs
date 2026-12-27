//! The command host supplies the approved inputs. Checkout content cannot
//! select the command, state directory, or decision.
use kaji_runtime::fix::{self, Decision, Review};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Review a local patch in a private checkout of committed HEAD

  kaji fix propose DIR PATCH -- /absolute/test/program [ARG ...]
  kaji fix replace DIR RELATIVE BEFORE_FILE AFTER_FILE -- /absolute/test/program [ARG ...]
  kaji fix fork DIR DIGEST NEW_DIR PATCH
  kaji fix compare DIR OTHER_DIR
  kaji fix show DIR
  kaji fix verify DIR DIGEST
  kaji fix resume DIR DIGEST
  kaji fix accept DIR DIGEST
  kaji fix discard DIR DIGEST
  kaji fix patch DIR

Choose a fresh DIR outside the repository. Review the JSON preview before
verifying. Verification runs the command against the base and proposed tree.
Use the latest digest for each decision. Accept makes the patch available
on stdout via 'fix patch'. The original checkout stays unchanged.";

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() || matches!(args,[help] if help == "--help" || help == "-h") {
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
            eprintln!("kaji fix failed {e:?}");
            ExitCode::FAILURE
        }
    }
}

fn read_patch(path: &str) -> io::Result<String> {
    let mut patch = String::new();
    File::open(path)?
        .take((fix::MAX_PATCH + 1) as u64)
        .read_to_string(&mut patch)?;
    Ok(patch)
}

fn command(args: &[&str]) -> io::Result<()> {
    let argv = |words: &[&str]| words.iter().map(|s| (*s).to_owned()).collect();
    let review = match args {
        ["propose", dir, path, "--", test @ ..] if !test.is_empty() => fix::propose(
            &std::env::current_dir()?,
            Path::new(dir),
            read_patch(path)?,
            argv(test),
        )?,
        ["fork", dir, digest, child, path] => {
            fix::fork(Path::new(dir), digest, Path::new(child), read_patch(path)?)?
        }
        ["compare", dir, other] => {
            let entries =
                Review::show(Path::new(dir))?.compare(&Review::show(Path::new(other))?)?;
            let mut out = io::stdout().lock();
            serde_json::to_writer(&mut out, &entries)?;
            return writeln!(out);
        }
        ["replace", dir, name, before, after, "--", test @ ..] if !test.is_empty() => fix::replace(
            &std::env::current_dir()?,
            Path::new(dir),
            name,
            Path::new(before),
            Path::new(after),
            argv(test),
        )?,
        ["show", dir] => Review::show(Path::new(dir))?,
        ["patch", dir] => {
            let review = Review::show(Path::new(dir))?;
            return io::stdout()
                .lock()
                .write_all(review.accepted_patch()?.as_bytes());
        }
        [
            op @ ("verify" | "resume" | "accept" | "discard"),
            dir,
            digest,
        ] => {
            let decision = match *op {
                "verify" => Decision::Verify,
                "resume" => Decision::Resume,
                "accept" => Decision::Accept,
                _ => Decision::Discard,
            };
            fix::decide(Path::new(dir), digest, decision)?
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "see kaji fix --help",
            ));
        }
    };
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &review)?;
    writeln!(out)
}
