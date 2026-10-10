//! The `birdwatch` command line. See the crate's library for the commands.

use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(birdwatch_cli::run(std::env::args(), &mut std::io::stdout(), &mut std::io::stderr()))
}
