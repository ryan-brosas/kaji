use std::{env, process::ExitCode};

const HELP: &str = "Kaji — a Rust agent runtime inspired by Pi and Fabric

Usage: kaji [OPTIONS]

Options:
  -h, --help       Show this help
  -V, --version    Show CLI and runtime versions";

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => println!("{HELP}"),
        [arg] if arg == "-h" || arg == "--help" => println!("{HELP}"),
        [arg] if arg == "-V" || arg == "--version" => {
            println!(
                "kaji {} (runtime {})",
                env!("CARGO_PKG_VERSION"),
                kaji_runtime::VERSION
            );
        }
        _ => {
            eprintln!("Invalid arguments. Run 'kaji --help' for usage.");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
