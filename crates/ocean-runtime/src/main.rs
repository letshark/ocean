//! `ocean-runtime`: serves HTTP and hands requests to PHP worker processes
//! (ADR-0001, ADR-0015).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [flag] if flag == "--version" || flag == "-V") {
        println!("ocean-runtime {}", env!("CARGO_PKG_VERSION"));
        ExitCode::SUCCESS
    } else {
        eprintln!("usage: ocean-runtime --version");
        ExitCode::from(2)
    }
}
