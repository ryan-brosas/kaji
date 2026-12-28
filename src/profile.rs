use kaji_runtime::profile::{MAX_INPUT, diff, exposure, inventory, preview, resolve};
use std::{
    ffi::OsString,
    io::{self, Read},
    process::ExitCode,
};

pub(super) fn run(args: &[OsString]) -> ExitCode {
    let inspect = match args {
        [cmd] if cmd == "inventory" => inventory,
        [cmd] if cmd == "resolve" => resolve,
        [cmd] if cmd == "exposure" => exposure,
        [cmd] if cmd == "preview" => preview,
        [cmd] if cmd == "diff" => diff,
        #[cfg(target_os = "linux")]
        [cmd] if cmd == "scan" => kaji_runtime::profile::scan,
        [arg] if arg == "-h" || arg == "--help" => {
            println!(
                "kaji profile inventory < snapshots.json\nCount declarations in user or project snapshots.\n\nkaji profile resolve < snapshots.json\nIdentify the source of the kaji declaration across both snapshots.\n\nkaji profile exposure < snapshots.json\nReport the configured Pi exposure of one raw kaji tool name.\n\nkaji profile preview < change.json\nCompare both snapshots with a base entry and desired entries for the project kaji server.\n\nkaji profile diff < change.json\nInclude redacted categories of local and requested changes in the preview. These commands never write settings."
            );
            #[cfg(target_os = "linux")]
            println!(
                "\nkaji profile scan < request.json\nRead explicitly named snapshots beneath the current directory and report inventory and source."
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
