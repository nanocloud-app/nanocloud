//! Command-line interface.
//!
//! Each sub-command lives in its own module and exposes a single `run`
//! function. This module only defines the argument structure (via `clap`)
//! and dispatches to the right command.

mod serve;

use clap::{Parser, Subcommand};

use crate::version;

/// Top-level command-line arguments.
#[derive(Debug, Parser)]
#[command(
    name = "nanocloud",
    version = version::VERSION,
    about = "A minimal, fast, self-hosted file manager",
    propagate_version = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

/// All available sub-commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Start the web server.
    Serve(serve::ServeArgs),
}

/// Executes the parsed command line.
pub fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Command::Serve(args) => serve::run(args),
    }
}
