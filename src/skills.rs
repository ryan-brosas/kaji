use kaji_runtime::skills::{Catalog, Invoker, Refusal};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const USAGE: &str = "Usage: kaji skills list --root LABEL ABS_DIR ...
       kaji skills prompt [--budget BYTES] --root LABEL ABS_DIR ...
       kaji skills expand LABEL/NAME DIGEST [--argument TEXT] [--budget BYTES] --root LABEL ABS_DIR ...
       kaji skills resource LABEL/NAME DIGEST NAME [--budget BYTES] --root LABEL ABS_DIR ...

Repeat --root for each enabled directory. Prompt shows model-visible metadata only.
Expansion and resource reads are operator actions. No command runs scripts or contacts a model.";

pub(super) fn catalog(args: &[&str]) -> Option<Catalog> {
    let mut roots = Vec::new();
    for triple in args.chunks(3) {
        let ["--root", label, directory] = triple else {
            return None;
        };
        roots.push((*label, Path::new(directory)));
    }
    Catalog::discover(&roots)
}

fn execute(args: &[&str]) -> Option<Result<String, Refusal>> {
    enum Action<'a> {
        List,
        Prompt,
        Expand(&'a str, &'a str, &'a str),
        Resource(&'a str, &'a str, &'a str),
    }
    let (action, options) = match args {
        ["list", options @ ..] => (Action::List, options),
        ["prompt", options @ ..] => (Action::Prompt, options),
        ["expand", id, digest, "--argument", data, options @ ..] => {
            (Action::Expand(id, digest, data), options)
        }
        ["expand", id, digest, options @ ..] => (Action::Expand(id, digest, ""), options),
        ["resource", id, digest, name, options @ ..] => {
            (Action::Resource(id, digest, name), options)
        }
        _ => return None,
    };
    let (roots, budget) = match options {
        ["--budget", n, roots @ ..] if !matches!(action, Action::List) => {
            let bytes = n.parse::<usize>().ok()?;
            if bytes.to_string() != *n {
                return None;
            }
            (roots, bytes)
        }
        roots => (roots, usize::MAX),
    };
    let Some(catalog) = catalog(roots) else {
        return Some(Err(Refusal::Unavailable));
    };
    let operator = catalog.view(Invoker::Operator);
    Some(match action {
        Action::List => Ok(catalog.inventory().to_string()),
        Action::Prompt => catalog.view(Invoker::Model).prompt(budget),
        Action::Expand(id, digest, data) => operator.expand(id, digest, data, budget),
        Action::Resource(id, digest, name) => operator.resource(id, digest, name, budget),
    })
}

pub(super) fn run(args: &[OsString]) -> ExitCode {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let args = args.iter().map(|s| s.to_str()).collect::<Option<Vec<_>>>();
    match args.and_then(|args| execute(&args)) {
        Some(Ok(frame)) => {
            // Keep the byte count exact. A hidden catalog contributes no newline.
            if io::stdout().lock().write_all(frame.as_bytes()).is_ok() {
                return ExitCode::SUCCESS;
            }
            eprintln!("Cannot write skill output.");
        }
        Some(Err(Refusal::OverBudget { required_bytes })) => {
            eprintln!("Skill content needs {required_bytes} bytes. No content was returned.")
        }
        Some(Err(Refusal::Unavailable)) => {
            eprintln!("Cannot verify the skill catalog or selection.")
        }
        None => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    ExitCode::FAILURE
}
