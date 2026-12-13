//! `sea`: the Ocean command-line tool (`sea build`, `sea check`,
//! `sea dev`).

use std::process::ExitCode;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the sea build command (plan step 14c) calls it")
)]
mod build;
mod check;
mod config;
mod report;

/// The allocator the `mago` CLI uses: parsing and analysis allocate
/// heavily, and on the system allocator embedded analysis ran about 2.5
/// times slower (ADR-0008).
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn usage() -> String {
    format!("usage: sea --version\n       {}", check::USAGE)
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
        [command, rest @ ..] if command == "check" => ExitCode::from(check::main(rest)),
        _ => {
            eprintln!("{}", usage());
            ExitCode::from(2)
        }
    }
}
