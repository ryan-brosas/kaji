use kaji_runtime::profile::{MAX_INPUT, inventory};
use std::{
    ffi::OsString,
    io::{self, Read},
    process::ExitCode,
};

pub(super) fn run(args: &[OsString]) -> ExitCode {
    match args {
        [cmd] if cmd == "inventory" => {}
        [arg] if arg == "-h" || arg == "--help" => {
            println!(
                "kaji profile inventory < snapshots.json\nRead one private JSON envelope with a dialect and user or project snapshot strings."
            );
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("Invalid arguments. Run 'kaji profile --help' for usage.");
            return ExitCode::from(2);
        }
    }
    let mut raw = Vec::new();
    // Never print parser diagnostics. They can contain literal credentials.
    if io::stdin()
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut raw)
        .is_ok()
        && let Some(report) = inventory(&raw)
    {
        println!("{report}");
        return ExitCode::SUCCESS;
    }
    eprintln!("Invalid or unsupported profile snapshot.");
    ExitCode::FAILURE
}
