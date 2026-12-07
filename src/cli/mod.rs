//! Command-line interface.
//!
//! Each sub-command lives in its own module and exposes a single `run`
//! function. This module only defines the argument structure (via `clap`)
//! and dispatches to the right command.

mod admin;
mod backup;
mod health;
mod import_v3;
mod migrate;
mod serve;
mod update;
mod user;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::Context;
use clap::{Parser, Subcommand};
use rusqlite::Connection;

use crate::{config, db, db::migrate as schema, version};

/// Top-level command-line arguments.
#[derive(Debug, Parser)]
#[command(
    name = "nanocloud",
    version = version::VERSION,
    about = "A minimal, fast, self-hosted file manager",
    propagate_version = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Data directory: database, config.toml, backups and (by default) the storage.
    #[arg(long, global = true, env = "NANOCLOUD_DATA", default_value = "data")]
    pub data: PathBuf,

    /// Same as `nanocloud update` (kept for scripts written for v3).
    #[arg(long)]
    pub update: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// All available sub-commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Start the web server.
    Serve(serve::ServeArgs),
    /// Show or apply database schema migrations.
    Migrate(migrate::MigrateArgs),
    /// Write a consistent copy of the database to a file (safe while running).
    Backup(backup::BackupArgs),
    /// Administrator recovery: reset a password, create an admin, setup link.
    Admin(admin::AdminArgs),
    /// Inspect user accounts.
    User(user::UserArgs),
    /// Update this binary to the latest release (binary installs; not Docker).
    Update(update::UpdateArgs),
    /// Check that the server on this machine answers (exit code 0 if so).
    Health(health::HealthArgs),
    /// Carry the settings of a NanoCloud v3 installation over (its config/local.php).
    #[command(name = "import-v3-config")]
    ImportV3Config(import_v3::ImportArgs),
}

/// Executes the parsed command line and returns the process exit code.
///
/// Most commands exit with 0 or, on error, 1; `update` has more codes for
/// scripts (see `cli/update.rs`).
pub fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    // Absolute paths make every message unambiguous, whatever the working
    // directory was.
    let data_dir = std::path::absolute(&cli.data)
        .with_context(|| format!("invalid data directory {}", cli.data.display()))?;

    let done = match chosen_command(cli.command, cli.update) {
        Command::Serve(args) => serve::run(&data_dir, args),
        Command::Migrate(args) => migrate::run(&data_dir, &args),
        Command::Backup(args) => backup::run(&data_dir, &args),
        Command::Admin(args) => admin::run(&data_dir, &args),
        Command::User(args) => user::run(&data_dir, &args),
        Command::Health(args) => health::run(&data_dir, &args),
        Command::ImportV3Config(args) => import_v3::run(&data_dir, &args),
        Command::Update(args) => return update::run(&data_dir, &args),
    };
    done.map(|()| ExitCode::SUCCESS)
}

/// The command to run: the sub-command, or `update` for `--update`.
///
/// Neither, or both, is a usage error, reported (exit code 2) the way clap
/// reports its own. A bare `nanocloud` already printed the help.
fn chosen_command(command: Option<Command>, update_flag: bool) -> Command {
    use clap::{CommandFactory, error::ErrorKind};

    match (command, update_flag) {
        (Some(command), false) => command,
        (None, true) => Command::Update(update::UpdateArgs::default()),
        (Some(_), true) => Cli::command()
            .error(
                ErrorKind::ArgumentConflict,
                "--update stands for the `update` command and cannot be combined with another",
            )
            .exit(),
        (None, false) => Cli::command()
            .error(
                ErrorKind::MissingSubcommand,
                "no command given, e.g. `nanocloud serve` (see `nanocloud --help`)",
            )
            .exit(),
    }
}

/// Opens the database of an existing installation for a maintenance command.
///
/// Unlike `serve`, maintenance commands never create a database: a missing
/// file almost always means a wrong `--data` directory.
fn open_existing_db(data_dir: &Path) -> anyhow::Result<Connection> {
    let path = config::db_file(data_dir);
    if !path.is_file() {
        anyhow::bail!(
            "no database found at {}.\n  Start the server once (`nanocloud serve`) to create \
             it, or pass the right --data directory.",
            path.display()
        );
    }
    db::open_writer(&path, db::OpenMode::Existing)
        .with_context(|| format!("cannot open the database {}", path.display()))
}

/// Like [`open_existing_db`], but also requires the schema to be current.
///
/// Commands that read or write accounts must not run against an older (or
/// newer) schema than this binary was built for.
fn open_current_db(data_dir: &Path) -> anyhow::Result<Connection> {
    let conn = open_existing_db(data_dir)?;
    if !schema::pending(&conn)?.is_empty() {
        anyhow::bail!(
            "the database schema is out of date. Start the server once, or run \
             `nanocloud migrate`, then try again."
        );
    }
    Ok(conn)
}
