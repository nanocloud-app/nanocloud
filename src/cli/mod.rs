//! Command-line interface.
//!
//! Each sub-command lives in its own module and exposes a single `run`
//! function. This module only defines the argument structure (via `clap`)
//! and dispatches to the right command.

mod admin;
mod backup;
mod doctor;
mod health;
mod location;
mod migrate;
mod prompt;
mod restore;
mod serve;
mod thumbnail_worker;
mod update;
mod user;

use std::{path::PathBuf, process::ExitCode};

use anyhow::Context;
use clap::{Parser, Subcommand};
use rusqlite::Connection;

use self::location::DataLocation;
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
    /// Data directory: database, config.toml, backups and (by default) the
    /// storage [default: the installation's, else ./data].
    #[arg(long, global = true, env = "NANOCLOUD_DATA")]
    pub data: Option<PathBuf>,

    /// Same as `nanocloud update`.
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
    /// Back up the database and config.toml to a .zip file (safe while running).
    Backup(backup::BackupArgs),
    /// Restore a backup made with `backup` (or a database snapshot); run it
    /// while NanoCloud is stopped.
    Restore(restore::RestoreArgs),
    /// Administrator recovery: reset a password, create an admin, setup link.
    Admin(admin::AdminArgs),
    /// Inspect user accounts.
    User(user::UserArgs),
    /// Update this binary to the latest release (binary installs; not Docker).
    Update(update::UpdateArgs),
    /// Check that the server on this machine answers (exit code 0 if so).
    Health(health::HealthArgs),
    /// Check that NanoCloud can work with the files in the storage (owner,
    /// permissions); changes nothing.
    Doctor(doctor::DoctorArgs),
    /// Make thumbnails for a running server (internal).
    #[command(hide = true)]
    ThumbnailWorker(thumbnail_worker::ThumbnailWorkerArgs),
}

/// Executes the parsed command line and returns the process exit code.
///
/// Most commands exit with 0 or, on error, 1; `update`, `restore` and
/// `doctor` have more codes for scripts (see their modules).
pub fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let command = match chosen_command(cli.command, cli.update) {
        // The thumbnail helper uses no data directory, so it must not fail
        // because of one.
        Command::ThumbnailWorker(args) => return thumbnail_worker::run(&args),
        command => command,
    };
    let data = DataLocation::resolve(cli.data)?;

    let done = match command {
        Command::Serve(args) => serve::run(&data, args),
        Command::Migrate(args) => migrate::run(&data, &args),
        Command::Backup(args) => backup::run(&data, &args),
        Command::Admin(args) => admin::run(&data, &args),
        Command::User(args) => user::run(&data, &args),
        Command::Health(args) => health::run(&data, &args),
        Command::Update(args) => return update::run(&data, &args),
        Command::Restore(args) => return restore::run(&data, &args),
        Command::Doctor(args) => return doctor::run(&data, &args),
        Command::ThumbnailWorker(_) => unreachable!("handled above"),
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
/// file almost always means a wrong data directory, so the error says
/// where this one came from.
fn open_existing_db(data: &DataLocation) -> anyhow::Result<Connection> {
    let path = config::db_file(data.dir());
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => anyhow::bail!(
            "cannot read the database {}: permission denied.\n  {}",
            path.display(),
            run_as_advice(data)
        ),
        _ => anyhow::bail!(
            "no database found at {}.\n  Data directory {} {}.\n  {}",
            path.display(),
            data.dir().display(),
            data.why(),
            match data.source() {
                location::Source::Record => {
                    "Start NanoCloud once to create it. If the data directory has moved, \
                     pass --data, or correct DATA_DIR in that file."
                }
                _ => {
                    "Start the server once (`nanocloud serve`) to create it, or pass the \
                     right --data directory."
                }
            }
        ),
    }
    db::open_writer(&path, db::OpenMode::Existing).with_context(|| {
        format!(
            "cannot open the database {}\n  {}",
            path.display(),
            run_as_advice(data)
        )
    })
}

/// "Run it as NanoCloud's user: sudo -u alice nanocloud user list".
fn run_as_advice(data: &DataLocation) -> String {
    let command: Vec<String> = std::env::args().skip(1).collect();
    let command = format!("nanocloud {}", command.join(" "));
    match data.service_user() {
        Some(user) => format!("Run it as NanoCloud's user: sudo -u {user} {command}"),
        None => format!("Run it as the user NanoCloud runs as (or with sudo: sudo {command})."),
    }
}

/// Like [`open_existing_db`], but also requires the schema to be current.
///
/// Commands that read or write accounts must not run against an older (or
/// newer) schema than this binary was built for.
fn open_current_db(data: &DataLocation) -> anyhow::Result<Connection> {
    let conn = open_existing_db(data)?;
    if !schema::pending(&conn)?.is_empty() {
        anyhow::bail!(
            "the database schema is out of date. Start the server once, or run \
             `nanocloud migrate`, then try again."
        );
    }
    Ok(conn)
}
