//! Database snapshots with `VACUUM INTO`.
//!
//! `VACUUM INTO` writes a complete, compacted copy of the database to a new
//! file. It reads from a consistent snapshot, so it is safe while the server
//! is running and other connections keep writing.

use std::{
    io,
    path::{Path, PathBuf},
};

use rusqlite::Connection;

use crate::clock;

/// File name prefix of the automatic backups taken before schema upgrades.
const PRE_MIGRATION_PREFIX: &str = "pre-migration-";

/// Errors while taking a backup.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("{0} already exists")]
    TargetExists(PathBuf),

    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),

    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Writes a consistent copy of the database behind `conn` to `target`.
///
/// Fails if `target` already exists; an existing file is never overwritten.
/// Must not be called inside a transaction.
pub fn vacuum_into(conn: &Connection, target: &Path) -> Result<(), BackupError> {
    // SQLite also refuses an existing target, but with a less helpful message.
    if target.exists() {
        return Err(BackupError::TargetExists(target.to_path_buf()));
    }
    // SQLite file names are UTF-8 strings.
    let target_str = target
        .to_str()
        .ok_or_else(|| rusqlite::Error::InvalidPath(target.to_path_buf()))?;
    conn.execute("VACUUM INTO ?1", [target_str])?;
    Ok(())
}

/// Takes the automatic backup before a schema upgrade and deletes old ones,
/// keeping the newest `keep` backups. Returns the new backup's path.
///
/// Backups are named `pre-migration-<UTC time>-schema<NNNN>.db`, where
/// `NNNN` is the schema version the backup contains — the version an older
/// NanoCloud needs if the user goes back.
pub fn pre_migration_backup(
    conn: &Connection,
    dir: &Path,
    schema_version: u32,
    keep: usize,
) -> Result<PathBuf, BackupError> {
    std::fs::create_dir_all(dir)?;
    let name = format!(
        "{PRE_MIGRATION_PREFIX}{}-schema{schema_version:04}.db",
        clock::format_compact(clock::now_unix())
    );
    let path = dir.join(name);
    vacuum_into(conn, &path)?;
    prune(dir, keep);
    Ok(path)
}

/// Deletes all but the newest `keep` pre-migration backups in `dir`.
///
/// Best effort: a backup that cannot be deleted is logged and left alone,
/// because failing the upgrade over a stale file would be worse.
fn prune(dir: &Path, keep: usize) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            tracing::warn!("cannot list {} to prune old backups: {err}", dir.display());
            return;
        }
    };

    // The timestamp in the name makes alphabetical order chronological.
    let mut backups: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(PRE_MIGRATION_PREFIX) && name.ends_with(".db"))
        })
        .collect();
    backups.sort();

    let excess = backups.len().saturating_sub(keep);
    for old in &backups[..excess] {
        match std::fs::remove_file(old) {
            Ok(()) => tracing::info!("removed old backup {}", old.display()),
            Err(err) => tracing::warn!("cannot remove old backup {}: {err}", old.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_contains_data_and_refuses_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("live.db")).unwrap();
        conn.execute_batch("CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('hello');")
            .unwrap();

        let target = dir.path().join("copy.db");
        vacuum_into(&conn, &target).unwrap();
        let copy = Connection::open(&target).unwrap();
        let v: String = copy.query_row("SELECT v FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "hello");

        assert!(matches!(
            vacuum_into(&conn, &target),
            Err(BackupError::TargetExists(_))
        ));
    }

    #[test]
    fn prune_keeps_newest() {
        let dir = tempfile::tempdir().unwrap();
        for ts in ["20260101T000000Z", "20260201T000000Z", "20260301T000000Z"] {
            let name = format!("{PRE_MIGRATION_PREFIX}{ts}-schema0001.db");
            std::fs::write(dir.path().join(name), b"").unwrap();
        }
        // Unrelated files are never touched.
        std::fs::write(dir.path().join("manual.db"), b"").unwrap();

        prune(dir.path(), 2);

        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "manual.db",
                "pre-migration-20260201T000000Z-schema0001.db",
                "pre-migration-20260301T000000Z-schema0001.db",
            ]
        );
    }
}
