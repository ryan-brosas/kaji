use kaji_runtime::profile::{MAX_INPUT, diff, exposure, inventory, preview, resolve};
use std::{
    ffi::OsString,
    io::{self, Read},
    process::ExitCode,
};

pub(super) fn run(args: &[OsString]) -> ExitCode {
    let inspect = match args {
        #[cfg(target_os = "linux")]
        [cmd, rest @ ..] if cmd == "sandbox" => return sandbox(rest),
        [cmd] if cmd == "inventory" => inventory,
        [cmd] if cmd == "resolve" => resolve,
        [cmd] if cmd == "exposure" => exposure,
        [cmd] if cmd == "preview" => preview,
        [cmd] if cmd == "diff" => diff,
        #[cfg(target_os = "linux")]
        [cmd] if cmd == "scan" => kaji_runtime::profile::scan,
        #[cfg(target_os = "linux")]
        [cmd] if cmd == "skill-preview" => kaji_runtime::profile::skill_preview,
        [arg] if arg == "-h" || arg == "--help" => {
            println!(
                "kaji profile inventory < snapshots.json\nCount declarations in user or project snapshots.\n\nkaji profile resolve < snapshots.json\nIdentify the source of the kaji declaration across user and project snapshots or ordered OpenCode V2 layers.\n\nkaji profile exposure < snapshots.json\nReport the configured Pi exposure of one raw kaji tool name.\n\nkaji profile preview < change.json\nCompare both snapshots with a base entry and desired entries for the project kaji server.\n\nkaji profile diff < change.json\nInclude redacted categories of local and requested changes in the preview. These commands never write settings."
            );
            #[cfg(target_os = "linux")]
            println!(
                "\nkaji profile scan < request.json\nRead explicitly named snapshots beneath the current directory and report inventory and source.\n\n\
                 kaji profile skill-preview < change.json\nCompare staged copies of a shared Codex and Pi skill without installing it.\n\n\
                 kaji profile sandbox apply ROOT EXPECTED < request.json\n\
                 kaji profile sandbox status ROOT\n\
                 kaji profile sandbox rollback ROOT EXPECTED TO\n\
                 Publish and verify isolated project configurations. Start with an absent absolute ROOT and EXPECTED 0. No client is launched."
            );
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("Invalid arguments. Run 'kaji profile --help' for usage.");
            return ExitCode::from(2);
        }
    };
    if let Some(report) = input().and_then(|raw| inspect(&raw)) {
        println!("{report}");
        return ExitCode::SUCCESS;
    }
    eprintln!("Invalid or unsupported profile snapshot.");
    ExitCode::FAILURE
}

// Never print parser diagnostics. They can contain literal credentials.
fn input() -> Option<Vec<u8>> {
    let mut raw = Vec::new();
    io::stdin()
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut raw)
        .ok()?;
    (raw.len() <= MAX_INPUT).then_some(raw)
}

#[cfg(target_os = "linux")]
fn sandbox(args: &[OsString]) -> ExitCode {
    use kaji_runtime::profile::{self, SandboxAction};
    use std::path::Path;
    let number = |s: &OsString| {
        let s = s.to_str()?;
        let n = s.parse::<u64>().ok()?;
        (s == n.to_string()).then_some(n)
    };
    let failure = || {
        eprintln!(
            "Cannot verify the sandbox or apply this request. Check the inputs and current generation."
        );
        ExitCode::FAILURE
    };
    let raw;
    let (root, action) = match args {
        [cmd, root] if cmd == "status" => (root, SandboxAction::Status),
        [cmd, root, expected]
            if cmd == "apply"
                && let Some(expected) = number(expected) =>
        {
            let Some(input) = input() else {
                return failure();
            };
            raw = input;
            (
                root,
                SandboxAction::Apply {
                    expected,
                    request: &raw,
                },
            )
        }
        [cmd, root, expected, to]
            if cmd == "rollback"
                && let (Some(expected), Some(to)) = (number(expected), number(to)) =>
        {
            (root, SandboxAction::Rollback { expected, to })
        }
        _ => {
            eprintln!("Invalid arguments. Run 'kaji profile --help' for usage.");
            return ExitCode::from(2);
        }
    };
    match profile::sandbox(Path::new(root), action) {
        Some(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        None => failure(),
    }
}
