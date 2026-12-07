//! NanoCloud executable entry point.
//!
//! This file stays deliberately thin: it sets up logging, parses the command
//! line and hands control to the matching command in [`nanocloud::cli`].
//! All real functionality lives in the library crate so that integration
//! tests can exercise it in-process.

use std::process::ExitCode;

use clap::Parser;
use nanocloud::cli::Cli;

fn main() -> ExitCode {
    init_logging();

    let cli = Cli::parse();
    match nanocloud::cli::run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            // `{:#}` prints the whole context chain on one line, e.g.
            // "failed to start server: address already in use".
            eprintln!("Error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

/// Configures `tracing` to log to stdout.
///
/// The level can be overridden with the standard `RUST_LOG` variable, e.g.
/// `RUST_LOG=debug nanocloud serve` or `RUST_LOG=nanocloud=trace`.
fn init_logging() {
    use std::io::IsTerminal;
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("nanocloud=info,tower_http=info"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        // Colours only on a terminal: journald, Docker logs and files get
        // plain text.
        .with_ansi(std::io::stdout().is_terminal())
        .compact()
        .init();
}
