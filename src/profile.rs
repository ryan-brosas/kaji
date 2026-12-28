use kaji_runtime::profile::{MAX_INPUT, inventory, preview, resolve};
use std::{
    ffi::OsString,
    io::{self, Read},
    process::ExitCode,
};

pub(super) fn run(args: &[OsString]) -> ExitCode {
    let inspect = match args {
        [cmd] if cmd == "inventory" => inventory,
        [cmd] if cmd == "resolve" => resolve,
        [cmd] if cmd == "preview" => preview,
        [arg] if arg == "-h" || arg == "--help" => {
            println!(
                "kaji profile inventory < snapshots.json\nCount declarations in user or project snapshots.\n\nkaji profile resolve < snapshots.json\nIdentify the source of the kaji declaration across both snapshots.\n\nkaji profile preview < change.json\nCompare both snapshots with a base entry and desired entries for the project kaji server. These commands never write settings."
            );
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("Invalid arguments. Run 'kaji profile --help' for usage.");
            return ExitCode::from(2);
        }
    };
    let mut raw = Vec::new();
    // Never print parser diagnostics. They can contain literal credentials.
    if io::stdin()
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut raw)
        .is_ok()
        && let Some(report) = inspect(&raw)
    {
        println!("{report}");
        return ExitCode::SUCCESS;
    }
    eprintln!("Invalid or unsupported profile snapshot.");
    ExitCode::FAILURE
}
