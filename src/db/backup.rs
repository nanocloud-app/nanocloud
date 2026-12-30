//! Database snapshots with `VACUUM INTO`, and the SQL a restore needs.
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
/// File name prefix of the backups `nanocloud update` takes.
const PRE_UPDATE_PREFIX: &str = "pre-update-";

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
    prune(dir, PRE_MIGRATION_PREFIX, ".db", keep);
    Ok(path)
}

/// Takes the backup before `nanocloud update` installs version `to`, and
/// deletes old ones, keeping the newest `keep`. Returns the new backup's path.
///
/// Named `pre-update-<to>-<UTC time>-schema<NNNN>.db`, like
/// [`pre_migration_backup`], so the downgrade guard can recommend it.
pub fn pre_update_backup(
    conn: &Connection,
    dir: &Path,
    to: &str,
    schema_version: u32,
    keep: usize,
) -> Result<PathBuf, BackupError> {
    std::fs::create_dir_all(dir)?;
    let name = format!(
        "{PRE_UPDATE_PREFIX}{to}-{}-schema{schema_version:04}.db",
        clock::format_compact(clock::now_unix())
    );
    let path = dir.join(name);
    vacuum_into(conn, &path)?;
    prune(dir, PRE_UPDATE_PREFIX, ".db", keep);
    Ok(path)
}

/// The schema version recorded in an automatic backup's name
/// (`…-schema0003.db` → 3).
fn schema_of(name: &str) -> Option<u32> {
    let digits = name.strip_suffix(".db")?.rsplit_once("-schema")?.1;
    digits.parse().ok()
}

/// The most recent automatic backup in `dir` whose schema is at most
/// `max_schema`, i.e. one this binary can open. Newest by modification time,
/// since the two kinds of backups are named differently.
pub fn newest_usable(dir: &Path, max_schema: u32) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(schema_of)
                .is_some_and(|schema| schema <= max_schema)
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .max()
        .map(|(_, path)| path)
}

/// Step-by-step instructions for going back to an older NanoCloud's
/// database, shown when a database is newer than this binary.
pub fn restore_instructions(data_dir: &Path, backups: &Path, max_schema: u32) -> String {
    let Some(backup) = newest_usable(backups, max_schema) else {
        return format!(
            "  No backup in {} can be used by this version. Install the newer \
             NanoCloud again (`nanocloud update --rollback` if you just rolled back).",
            backups.display()
        );
    };
    format!(
        "  To use this version anyway, restore the newest backup it can read:\n  \
         1. Stop NanoCloud.\n  \
         2. Run: nanocloud --data {} restore {}\n  \
         3. Start NanoCloud again.\n  \
         Changes made after the backup was taken are lost; going back to the newer \
         version (`nanocloud update --rollback`) keeps them.",
        data_dir.display(),
        backup.display(),
    )
}

/// The first problem `PRAGMA integrity_check` finds, if any.
pub fn integrity_problem(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let result: String = conn.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    Ok((result != "ok").then_some(result))
}

/// Readies a restored database for its first start: the sessions and
/// uploads in it belong to another time (everyone logs in again; the
/// upload files no longer match), and it is left as a single file.
pub fn prepare_restored(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("DELETE FROM sessions; DELETE FROM uploads;")?;
    // The server switches it back to WAL when it opens it.
    let _: String = conn.pragma_update_and_check(None, "journal_mode", "DELETE", |r| r.get(0))?;
    Ok(())
}

/// Deletes all but the newest `keep` backups named `<prefix>…<suffix>` in
/// `dir`.
///
/// Best effort: a backup that cannot be deleted is logged and left alone,
/// because failing the upgrade over a stale file would be worse.
pub fn prune(dir: &Path, prefix: &str, suffix: &str, keep: usize) {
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
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(suffix))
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
    fn pruning_keeps_only_the_newest_backups() {
        let dir = tempfile::tempdir().unwrap();
        for ts in ["20260101T000000Z", "20260201T000000Z", "20260301T000000Z"] {
            let name = format!("{PRE_MIGRATION_PREFIX}{ts}-schema0001.db");
            std::fs::write(dir.path().join(name), b"").unwrap();
        }
        // Unrelated files are never touched.
        std::fs::write(dir.path().join("manual.db"), b"").unwrap();

        // A backup of the other kind is not counted.
        std::fs::write(
            dir.path()
                .join("pre-update-99.0.0-20250101T000000Z-schema0001.db"),
            b"",
        )
        .unwrap();

        prune(dir.path(), PRE_MIGRATION_PREFIX, ".db", 2);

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
                "pre-update-99.0.0-20250101T000000Z-schema0001.db",
            ]
        );
    }

    #[test]
    fn schema_version_is_read_from_the_backup_file_name() {
        assert_eq!(
            schema_of("pre-migration-20260101T000000Z-schema0003.db"),
            Some(3)
        );
        assert_eq!(
            schema_of("pre-update-99.0.0-20260101T000000Z-schema0012.db"),
            Some(12)
        );
        assert_eq!(schema_of("manual.db"), None);
        assert_eq!(schema_of("pre-migration-x-schema0003.db-wal"), None);
    }

    #[test]
    fn newest_usable_backup_ignores_newer_schemas() {
        let dir = tempfile::tempdir().unwrap();
        let touch = |name: &str, age_secs: u64| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"").unwrap();
            let time = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        touch("pre-migration-20260101T000000Z-schema0001.db", 300);
        touch("pre-update-99.0.0-20260102T000000Z-schema0002.db", 200);
        touch("pre-migration-20260103T000000Z-schema0003.db", 100);
        touch("manual.db", 0);

        let pick = |max| newest_usable(dir.path(), max).map(|p| p.file_name().unwrap().to_owned());
        assert_eq!(
            pick(2).unwrap(),
            "pre-update-99.0.0-20260102T000000Z-schema0002.db"
        );
        assert_eq!(
            pick(9).unwrap(),
            "pre-migration-20260103T000000Z-schema0003.db"
        );
        assert_eq!(pick(0), None);

        let text = restore_instructions(Path::new("/d"), dir.path(), 2);
        assert!(text.contains("nanocloud --data /d restore "), "{text}");
        assert!(text.contains("schema0002.db"), "{text}");
        let none = restore_instructions(Path::new("/d"), dir.path(), 0);
        assert!(none.contains("No backup"), "{none}");
    }
}
