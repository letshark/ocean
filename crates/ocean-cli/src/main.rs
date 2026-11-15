//! `sea`: the Ocean command-line tool (`sea build`, `sea check`,
//! `sea dev`).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [flag] if flag == "--version" || flag == "-V") {
        println!("sea {}", env!("CARGO_PKG_VERSION"));
        ExitCode::SUCCESS
    } else {
        eprintln!("usage: sea --version");
        ExitCode::from(2)
    }
}
