//! The command host supplies the approved inputs. Checkout content cannot
//! select the command, state directory, or decision.
#[cfg(feature = "author")]
use kaji_runtime::fix::author::{self, Provider};
use kaji_runtime::fix::{self, Decision, Review, adapter};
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
  kaji fix integrate DIR DIGEST OTHER_DIR OTHER_DIGEST NEW_DIR [--resolve PATCH]
  kaji fix regression DIR DIGEST TEST_DIR TEST_DIGEST NEW_DIR EXPECTED_FAILURE
  kaji fix show DIR
  kaji fix verify DIR DIGEST
  kaji fix adapter-pin /absolute/node /absolute/cli.mjs
  kaji fix adapter DIR DIGEST fovea|contour /absolute/node /absolute/cli.mjs PIN
  kaji fix resume DIR DIGEST
  kaji fix accept DIR DIGEST
  kaji fix discard DIR DIGEST
  kaji fix patch DIR
  kaji fix checkout DIR ACCEPTED_DIGEST NEW_DIR
  kaji fix verify-checkout DIR ACCEPTED_DIGEST CHECKOUT_DIR

Choose a fresh DIR outside the repository. Review the JSON preview before
verifying. Verification runs the command against the base and proposed tree.
Use the latest digest for each decision. Accept makes the patch available
on stdout via 'fix patch'. The original checkout stays unchanged.";

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() || matches!(args,[help] if help == "--help" || help == "-h") {
        println!("{HELP}");
        #[cfg(feature = "author")]
        println!(
            "
  kaji fix draft-files DIR FILE FILE [FILE ...] --profile recorded|deepseek|zro TASK -- /absolute/test/program [ARG ...]
  kaji fix draft|draft-batch|draft-create DIR FILE --profile recorded|deepseek|zro TASK -- /absolute/test/program [ARG ...]
  kaji fix draft-show DIR
  kaji fix draft-cancel DIR DIGEST
  kaji fix generate DIR DIGEST --profile deepseek|zro
  kaji fix generate DIR DIGEST --reply RECORDED.json

Review the exact draft before sending. Generated proposals use DIR/fix."
        );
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
    #[cfg(feature = "author")]
    match args {
        ["draft-files", dir, rest @ ..] => {
            let Some(at) = rest.iter().position(|s| *s == "--profile") else {
                return Err(io::Error::other("expected --profile"));
            };
            let (files, options) = rest.split_at(at);
            let ["--profile", profile, task, "--", test @ ..] = options else {
                return Err(io::Error::other("expected profile, task and test"));
            };
            let draft = author::draft_files(
                &std::env::current_dir()?,
                Path::new(dir),
                files,
                task,
                argv(test),
                provider(profile)?,
            )?;
            return print_draft(&draft);
        }
        [
            op @ ("draft" | "draft-batch" | "draft-create"),
            dir,
            file,
            "--profile",
            profile,
            task,
            "--",
            test @ ..,
        ] if !test.is_empty() => {
            if *op == "draft-create" {
                return print_draft(&author::draft_create(
                    &std::env::current_dir()?,
                    Path::new(dir),
                    file,
                    task,
                    argv(test),
                    provider(profile)?,
                )?);
            }
            let mode = if *op == "draft-batch" {
                author::EditMode::Batch
            } else {
                author::EditMode::Single
            };
            let draft = author::draft_with_mode(
                &std::env::current_dir()?,
                Path::new(dir),
                file,
                task,
                argv(test),
                provider(profile)?,
                mode,
            )?;
            return print_draft(&draft);
        }
        ["draft-show", dir] => return print_draft(&author::show(Path::new(dir))?),
        ["draft-cancel", dir, digest] => {
            return print_draft(&author::cancel(Path::new(dir), digest)?);
        }
        _ => {}
    }
    let review = match args {
        ["adapter-pin", node, script] => {
            let pin = adapter::pin(Path::new(node), Path::new(script))?;
            return writeln!(io::stdout().lock(), "{pin}");
        }
        ["adapter", dir, digest, name, node, script, pin] => {
            let tool = match *name {
                "fovea" => adapter::Tool::Fovea,
                "contour" => adapter::Tool::Contour,
                _ => return Err(io::Error::other("unknown adapter")),
            };
            let report = adapter::inspect(
                Path::new(dir),
                digest,
                tool,
                Path::new(node),
                Path::new(script),
                pin,
            )?;
            let mut out = io::stdout().lock();
            serde_json::to_writer(&mut out, &report)?;
            return writeln!(out);
        }
        #[cfg(feature = "author")]
        ["generate", dir, digest, flag, value] => {
            let (model, reply) = match *flag {
                "--profile" => (provider(value)?, None),
                "--reply" => (
                    Provider::Recorded,
                    Some(crate::read(Path::new(value), 16 * 1024)?),
                ),
                _ => return Err(io::Error::other("see kaji fix --help")),
            };
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(author::generate(
                    Path::new(dir),
                    digest,
                    model,
                    reply.as_deref(),
                ))?
        }
        ["propose", dir, path, "--", test @ ..] if !test.is_empty() => fix::propose(
            &std::env::current_dir()?,
            Path::new(dir),
            read_patch(path)?,
            argv(test),
        )?,
        ["fork", dir, digest, child, path] => {
            fix::fork(Path::new(dir), digest, Path::new(child), read_patch(path)?)?
        }
        ["regression", dir, digest, test, revision, child, message] => fix::regression(
            (Path::new(dir), digest),
            (Path::new(test), revision),
            Path::new(child),
            message,
        )?,
        ["integrate", dir, digest, other, revision, child, rest @ ..] => {
            let patch = match rest {
                [] => None,
                ["--resolve", path] => Some(read_patch(path)?),
                _ => return Err(io::Error::other("see kaji fix --help")),
            };
            fix::integrate(
                (Path::new(dir), digest),
                (Path::new(other), revision),
                Path::new(child),
                patch,
            )?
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
        [op @ ("checkout" | "verify-checkout"), dir, digest, target] => {
            let run = if *op == "checkout" {
                fix::checkout
            } else {
                fix::verify_checkout
            };
            let receipt = run(Path::new(dir), digest, Path::new(target))?;
            let mut out = io::stdout().lock();
            serde_json::to_writer(&mut out, &receipt)?;
            return writeln!(out);
        }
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

#[cfg(feature = "author")]
fn print_draft(draft: &author::Draft) -> io::Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, draft)?;
    writeln!(out)
}

#[cfg(feature = "author")]
fn provider(name: &str) -> io::Result<Provider> {
    let options = |variable: &str| {
        let raw =
            std::env::var(variable).map_err(|_| io::Error::other(format!("missing {variable}")))?;
        serde_json::from_str(&raw).map_err(|_| io::Error::other(format!("invalid {variable}")))
    };
    match name {
        "recorded" => Ok(Provider::Recorded),
        "zro" => Ok(Provider::Zro(options("KAJI_ZRO_PROFILE")?)),
        "deepseek" => Ok(Provider::DeepSeek(options("KAJI_DEEPSEEK_PROFILE")?)),
        _ => Err(io::Error::other("unknown author profile")),
    }
}
