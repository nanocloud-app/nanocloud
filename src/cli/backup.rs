//! `nanocloud backup [FILE]` — writes a backup of the database and
//! `config.toml` (see [`crate::backup`]).
//!
//! Safe while the server is running: SQLite copies from a snapshot, and
//! writes made in the meantime simply are not part of the copy. The files
//! in the storage directory are not backed up.

use std::path::PathBuf;

use anyhow::Context;
use clap::Args;

use super::{location::DataLocation, open_existing_db};
use crate::{
    backup::{self, Origin},
    clock,
    config::{Config, Overrides},
    db::audit::{self, Action, Actor, Entry},
};

#[derive(Debug, Args)]
pub struct BackupArgs {
    /// Where to write the backup, a .zip file that must not exist yet
    /// [default: <data>/backups/nanocloud-backup-<time>.zip].
    pub file: Option<PathBuf>,
}

pub fn run(data: &DataLocation, args: &BackupArgs) -> anyhow::Result<()> {
    let conn = open_existing_db(data)?;
    let config = Config::load(data.dir(), Overrides::default())?;
    let target = match &args.file {
        Some(file) => std::path::absolute(file).unwrap_or_else(|_| file.clone()),
        None => {
            let dir = config.backups_dir();
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("cannot create {}", dir.display()))?;
            dir.join(backup::file_name(clock::now_unix()))
        }
    };

    let manifest = backup::create(&conn, &config, Origin::Cli, &target)
        .with_context(|| format!("backup to {} failed", target.display()))?;

    let path = target.to_string_lossy();
    let entry = Entry::new(Actor::Cli, Action::BackupCreated).target(&path);
    if let Err(err) = audit::record(&conn, &entry) {
        tracing::warn!("the backup is not in the audit log: {err}");
    }

    let size = std::fs::metadata(&target).map_or(0, |m| m.len());
    let contents: Vec<&str> = manifest.files.iter().map(|f| f.name.as_str()).collect();
    println!(
        "Backed up {} to {} ({size} bytes).",
        contents.join(" and "),
        target.display()
    );
    println!("The files in the storage are not part of it; back them up separately.");
    Ok(())
}
