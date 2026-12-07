//! Command-line interface.
//!
//! Each sub-command lives in its own module and exposes a single `run`
//! function. This module only defines the argument structure (via `clap`)
//! and dispatches to the right command.

mod admin;
mod backup;
mod migrate;
mod serve;
mod user;

use std::path::{Path, PathBuf};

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
    propagate_version = true
)]
pub struct Cli {
    /// Data directory: database, config.toml, backups and (by default) the storage.
    #[arg(long, global = true, env = "NANOCLOUD_DATA", default_value = "data")]
    pub data: PathBuf,

    #[command(subcommand)]
    pub command: Command,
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
}

/// Executes the parsed command line.
pub fn run(cli: Cli) -> anyhow::Result<()> {
    // Absolute paths make every message unambiguous, whatever the working
    // directory was.
    let data_dir = std::path::absolute(&cli.data)
        .with_context(|| format!("invalid data directory {}", cli.data.display()))?;

    match cli.command {
        Command::Serve(args) => serve::run(&data_dir, args),
        Command::Migrate(args) => migrate::run(&data_dir, &args),
        Command::Backup(args) => backup::run(&data_dir, &args),
        Command::Admin(args) => admin::run(&data_dir, &args),
        Command::User(args) => user::run(&data_dir, &args),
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
