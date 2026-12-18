//! `nanocloud backup <FILE>` — writes a consistent copy of the database.
//!
//! Safe while the server is running: SQLite copies from a snapshot, and
//! writes made in the meantime simply are not part of the copy. Only the
//! database is backed up; the files in the storage directory are not.

use std::path::PathBuf;

use anyhow::Context;
use clap::Args;

use super::{location::DataLocation, open_existing_db};
use crate::db::backup;

#[derive(Debug, Args)]
pub struct BackupArgs {
    /// Where to write the backup. Must not exist yet.
    pub file: PathBuf,
}

pub fn run(data: &DataLocation, args: &BackupArgs) -> anyhow::Result<()> {
    let conn = open_existing_db(data)?;
    let target = std::path::absolute(&args.file).unwrap_or_else(|_| args.file.clone());

    backup::vacuum_into(&conn, &target)
        .with_context(|| format!("backup to {} failed", target.display()))?;

    let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    println!("Database backed up to {} ({size} bytes).", target.display());
    Ok(())
}
