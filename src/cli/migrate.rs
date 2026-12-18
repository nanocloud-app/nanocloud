//! `nanocloud migrate` — inspect or apply database schema migrations.
//!
//! `nanocloud serve` applies migrations automatically on start; this command
//! exists to look before leaping (`--status`, `--dry-run`) and for scripted
//! upgrades.

use anyhow::Context;
use clap::Args;

use super::{location::DataLocation, open_existing_db};
use crate::{
    clock,
    config::{Config, Overrides},
    db::migrate,
};

#[derive(Debug, Args)]
pub struct MigrateArgs {
    /// Show the schema version and migration history; change nothing.
    #[arg(long, conflicts_with = "dry_run")]
    pub status: bool,

    /// List the migrations that would be applied; change nothing.
    #[arg(long)]
    pub dry_run: bool,
}

pub fn run(data: &DataLocation, args: &MigrateArgs) -> anyhow::Result<()> {
    let mut conn = open_existing_db(data)?;

    if args.status {
        return print_status(&conn);
    }

    let pending = migrate::pending(&conn)?;
    if pending.is_empty() {
        println!(
            "Database is up to date (schema {}).",
            migrate::current_version(&conn)?
        );
        return Ok(());
    }

    if args.dry_run {
        println!("Would apply:");
        for migration in &pending {
            println!("  {:04}_{}", migration.version, migration.name);
        }
        return Ok(());
    }

    // The backup location and retention come from the configuration.
    let config = Config::load(data.dir(), Overrides::default())?;
    let policy = migrate::BackupPolicy {
        dir: config.backups_dir(),
        keep: config.backups_to_keep,
    };
    let outcome = migrate::run(&mut conn, &policy).context("database upgrade failed")?;

    println!(
        "Database upgraded (schema {} → {}).",
        outcome.from, outcome.to
    );
    if let Some(backup) = outcome.backup {
        println!("Backup of the previous version: {}", backup.display());
    }
    Ok(())
}

fn print_status(conn: &rusqlite::Connection) -> anyhow::Result<()> {
    let current = migrate::current_version(conn)?;
    let latest = migrate::latest_version();
    println!("Schema version: {current} (this NanoCloud supports up to {latest})");

    let history = migrate::applied(conn)?;
    if !history.is_empty() {
        println!();
        println!("Applied:");
        for row in &history {
            println!(
                "  {:04}_{:<24} {}",
                row.version,
                row.name,
                clock::format_human(row.applied_at)
            );
        }
    }

    // `pending` also runs the safety checks, so problems show up here too.
    let pending = migrate::pending(conn)?;
    println!();
    if pending.is_empty() {
        println!("Pending: none");
    } else {
        println!("Pending:");
        for migration in &pending {
            println!("  {:04}_{}", migration.version, migration.name);
        }
    }
    Ok(())
}
