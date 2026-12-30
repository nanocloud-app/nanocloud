//! Backups of an installation: the database and `config.toml`, with a
//! manifest describing them, in one zip archive.
//!
//! - [`manifest`]: what a backup contains and where it came from;
//! - [`archive`]: writing the zip, and opening one with its checks;
//! - [`restore`]: checking a backup against this installation, and
//!   putting it in place.
//!
//! The files in the storage are not part of a backup. They are plain
//! files, so any backup tool can copy them.
//!
//! The automatic snapshots taken before schema upgrades and updates are
//! plain database files instead (see [`crate::db::backup`]).

pub mod archive;
pub mod manifest;
pub mod restore;

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

use rusqlite::Connection;

pub use self::{
    archive::Archive,
    manifest::{Manifest, Origin},
    restore::Restore,
};
use crate::{
    clock,
    config::{Config, ConfigError},
    db,
};

/// Everything that can stop a backup, or the opening of one.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("{} already exists", .0.display())]
    TargetExists(PathBuf),

    #[error("{} is not a NanoCloud backup: {reason}", path.display())]
    NotABackup { path: PathBuf, reason: String },

    #[error(
        "{} was made by NanoCloud {version} in a newer backup format ({format}) that this \
         version cannot read. Update NanoCloud first.",
        path.display()
    )]
    NewerFormat {
        path: PathBuf,
        version: String,
        format: u32,
    },

    #[error("{name} in the backup is damaged (its size or checksum does not match)")]
    Damaged { name: String },

    #[error(
        "{} needs a newer NanoCloud: {}, and this version reads up to schema {supported}. \
         Update NanoCloud first.",
        path.display(),
        made_with(made_by.as_deref(), *schema)
    )]
    TooNew {
        path: PathBuf,
        /// The NanoCloud version that made it, when known.
        made_by: Option<String>,
        schema: u32,
        supported: u32,
    },

    #[error("the database in {} cannot be restored: {reason}", path.display())]
    BadDatabase { path: PathBuf, reason: String },

    #[error("config.toml in the backup is invalid: {0}")]
    BadConfig(String),

    #[error(transparent)]
    Config(#[from] ConfigError),

    #[error("cannot copy the database: {0}")]
    Snapshot(#[from] db::backup::BackupError),

    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),

    #[error(transparent)]
    Io(#[from] io::Error),
}

impl BackupError {
    /// The error with `name` in place of the backup's path, for a backup
    /// whose path means nothing to the reader.
    pub(crate) fn naming(self, name: &str) -> Self {
        let path = PathBuf::from(name);
        match self {
            Self::NotABackup { reason, .. } => Self::NotABackup { path, reason },
            Self::NewerFormat {
                version, format, ..
            } => Self::NewerFormat {
                path,
                version,
                format,
            },
            Self::TooNew {
                made_by,
                schema,
                supported,
                ..
            } => Self::TooNew {
                path,
                made_by,
                schema,
                supported,
            },
            Self::BadDatabase { reason, .. } => Self::BadDatabase { path, reason },
            other => other,
        }
    }

    /// `true` if the backup cannot be restored, as opposed to an error of
    /// this installation (a disk, a database).
    pub fn is_the_backups(&self) -> bool {
        matches!(
            self,
            Self::NotABackup { .. }
                | Self::NewerFormat { .. }
                | Self::Damaged { .. }
                | Self::TooNew { .. }
                | Self::BadDatabase { .. }
                | Self::BadConfig(_)
        )
    }
}

fn made_with(version: Option<&str>, schema: u32) -> String {
    match version {
        Some(version) => {
            format!("it was made by NanoCloud {version}, with database schema {schema}")
        }
        None => format!("its database has schema {schema}"),
    }
}

/// The file name of a backup made at `unix` time:
/// `nanocloud-backup-20261223T101500Z.zip`.
pub fn file_name(unix: i64) -> String {
    format!("nanocloud-backup-{}.zip", clock::format_compact(unix))
}

/// Writes a backup of the installation `config` describes, whose database
/// is open as `conn`, to `target`, which must not exist yet.
///
/// Safe while the server runs: the database is copied from a consistent
/// snapshot. Nothing is left at `target` if the backup fails.
pub fn create(
    conn: &Connection,
    config: &Config,
    origin: Origin,
    target: &Path,
) -> Result<Manifest, BackupError> {
    if target.exists() {
        return Err(BackupError::TargetExists(target.to_path_buf()));
    }
    let manifest = Manifest::new(config, db::migrate::current_version(conn)?, origin);
    let mut writer = archive::Writer::create(target)?;

    let snapshot = TempPath::new(archive::snapshot_path(target));
    // Left behind by an interrupted backup to the same file name, if at all.
    let _ = std::fs::remove_file(snapshot.path());
    db::backup::vacuum_into(conn, snapshot.path())?;
    writer.add(archive::DATABASE, File::open(snapshot.path())?)?;
    drop(snapshot);

    match File::open(config.config_file()) {
        Ok(file) => writer.add(archive::CONFIG, file)?,
        // Never written yet: the defaults apply, nothing to back up.
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    writer.finish(manifest)
}

/// [`create`] into a file that exists only as the returned open file, for
/// sending it: its name in `backups/` is removed at once (on Windows,
/// once the file is closed).
pub fn create_unnamed(
    conn: &Connection,
    config: &Config,
    origin: Origin,
) -> Result<(File, Manifest), BackupError> {
    let dir = config.backups_dir();
    std::fs::create_dir_all(&dir)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = TempPath::new(dir.join(format!(".download-{}-{nanos}.zip", std::process::id())));
    let manifest = create(conn, config, origin, path.path())?;
    let file = File::open(path.path())?;
    Ok((file, manifest))
}

/// A file that is deleted when this is dropped, unless it was kept.
struct TempPath(Option<PathBuf>);

impl TempPath {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().expect("only `keep` clears it")
    }

    /// Keeps the file: it is complete.
    fn keep(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        config::{self, Overrides},
        db::{OpenMode, migrate},
    };

    /// A data directory with a migrated database and a config file.
    pub(crate) fn installation(dir: &Path) -> (Config, Connection) {
        std::fs::write(dir.join(config::CONFIG_FILE_NAME), "port = 9000\n").unwrap();
        let config = Config::load(dir, Overrides::default()).unwrap();
        let mut conn = db::open_writer(&config.db_file(), OpenMode::Create).unwrap();
        migrate::run_in_memory(&mut conn);
        conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES ('marker', '\"42\"', 0)",
            [],
        )
        .unwrap();
        (config, conn)
    }

    #[test]
    fn a_created_backup_opens_with_its_contents_intact() {
        let dir = tempfile::tempdir().unwrap();
        let (config, conn) = installation(dir.path());
        let target = dir.path().join(file_name(0));
        assert_eq!(
            target.file_name().unwrap(),
            "nanocloud-backup-19700101T000000Z.zip"
        );

        let origin = Origin::Admin {
            user: "alice".into(),
        };
        let written = create(&conn, &config, origin.clone(), &target).unwrap();
        assert_eq!(written.schema, migrate::latest_version());
        assert_eq!(written.origin, origin);
        assert_eq!(written.files.len(), 2);
        // The snapshot was removed; only the archive is left.
        assert!(!archive::snapshot_path(&target).exists());

        let mut archive = Archive::open(&target).unwrap();
        assert_eq!(archive.manifest(), &written);

        let db = dir.path().join("restored.db");
        archive.extract(archive::DATABASE, &db).unwrap();
        let copy = Connection::open(&db).unwrap();
        let marker: String = copy
            .query_row("SELECT value FROM settings WHERE key = 'marker'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(marker, "\"42\"");

        let toml = dir.path().join("restored.toml");
        archive.extract(archive::CONFIG, &toml).unwrap();
        assert_eq!(std::fs::read_to_string(toml).unwrap(), "port = 9000\n");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn an_existing_backup_file_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let (config, conn) = installation(dir.path());
        let target = dir.path().join("taken.zip");
        std::fs::write(&target, b"mine").unwrap();

        let err = create(&conn, &config, Origin::Cli, &target).unwrap_err();
        assert!(matches!(err, BackupError::TargetExists(_)), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"mine");
    }

    #[test]
    fn without_a_config_file_only_the_database_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let (config, conn) = installation(dir.path());
        std::fs::remove_file(config.config_file()).unwrap();

        let target = dir.path().join("b.zip");
        let manifest = create(&conn, &config, Origin::Cli, &target).unwrap();
        assert_eq!(manifest.files.len(), 1);
        assert!(
            Archive::open(&target)
                .unwrap()
                .manifest()
                .file(archive::CONFIG)
                .is_none()
        );
    }

    #[test]
    fn a_failed_backup_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (config, conn) = installation(dir.path());
        let target = dir.path().join("b.zip");
        // The database snapshot cannot be written inside a transaction.
        conn.execute_batch("BEGIN").unwrap();

        assert!(create(&conn, &config, Origin::Cli, &target).is_err());
        assert!(!target.exists());
        assert!(!archive::snapshot_path(&target).exists());
    }
}
