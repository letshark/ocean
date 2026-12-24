//! `sea`: the Ocean command-line tool (`sea build`, `sea check`,
//! `sea dev`).

use std::process::ExitCode;

mod build;
mod check;
mod config;
#[cfg(unix)]
mod dev;
mod report;

/// `sea dev` runs the runtime, which needs Unix (ADR-0017).
#[cfg(not(unix))]
mod dev {
    pub const USAGE: &str = "sea dev (Linux and macOS)";

    pub fn main(_args: &[String]) -> u8 {
        eprintln!(
            "sea dev: the runtime runs on Linux and macOS: on Windows, run sea dev in WSL 2 or Docker"
        );
        2
    }
}

/// The allocator the `mago` CLI uses: parsing and analysis allocate
/// heavily, and on the system allocator embedded analysis ran about 2.5
/// times slower (ADR-0008).
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn usage() -> String {
    format!(
        "usage: sea --version\n       {}\n       {}\n       {}",
        build::command::USAGE,
        check::USAGE,
        dev::USAGE
    )
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--version" || flag == "-V" => {
            println!("sea {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        [command, rest @ ..] if command == "build" => ExitCode::from(build::command::main(rest)),
        [command, rest @ ..] if command == "check" => ExitCode::from(check::main(rest)),
        [command, rest @ ..] if command == "dev" => ExitCode::from(dev::main(rest)),
        _ => {
            eprintln!("{}", usage());
            ExitCode::from(2)
        }
    }
}
