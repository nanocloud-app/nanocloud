//! Restoring a backup into a data directory.
//!
//! [`Restore::prepare`] runs every check without changing the
//! installation, on a private copy in `<data>/restore/`: the archive and
//! its checksums, the database's integrity, its upgrade to this version's
//! schema, and the configuration. [`Restore::apply`] then backs up what
//! it replaces and moves the copy into place; if a move fails, the
//! previous files are put back.
//!
//! A plain database file (the automatic `pre-migration-…` and
//! `pre-update-…` snapshots) restores the database only.

use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::Serialize;
use serde_json::json;

use super::{
    BackupError, Manifest, Origin,
    archive::{Archive, CONFIG, DATABASE},
};
use crate::{
    clock,
    config::{self, Config, ConfigError, Overrides},
    data_dir::{self, DataLock},
    db::{
        self, OpenMode,
        audit::{self, Action, Actor},
        migrate,
    },
    fs::platform,
    version,
};

/// The folder in the data directory where backups are unpacked.
const RESTORE_DIR: &str = "restore";

/// File name prefix of the backups taken before a restore.
const PRE_RESTORE_PREFIX: &str = "pre-restore-";

/// How every SQLite database file starts.
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Restore the database only, keeping the current `config.toml`.
    pub keep_config: bool,
}

/// What a restore will do, for whoever decides to go ahead.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// The backup's manifest; `None` for a plain database file.
    pub manifest: Option<Manifest>,
    /// The database's schema version in the backup.
    pub schema_from: u32,
    /// The schema version after the restore (this version's).
    pub schema_to: u32,
    /// `true` if the backup's `config.toml` replaces the current one.
    pub replaces_config: bool,
    /// The storage directory after the restore.
    pub storage_dir: PathBuf,
    /// Things to check before going ahead, one sentence each.
    pub warnings: Vec<String>,
}

/// A backup that passed every check, unpacked and ready to restore.
/// Dropping it removes the unpacked copy.
pub struct Restore {
    data_dir: PathBuf,
    /// What the audit log names the backup.
    name: String,
    summary: Summary,
    work: WorkDir,
}

impl Restore {
    /// Checks the backup at `source` (an archive or a database file) for
    /// a restore into `data_dir`, which need not exist yet. Changes
    /// nothing in the installation.
    pub fn prepare(data_dir: &Path, source: &Path, options: Options) -> Result<Self, BackupError> {
        let name = source.file_name().unwrap_or_default().to_string_lossy();
        Self::prepare_in(WorkDir::create(data_dir)?, data_dir, source, &name, options)
    }

    fn prepare_in(
        work: WorkDir,
        data_dir: &Path,
        source: &Path,
        name: &str,
        options: Options,
    ) -> Result<Self, BackupError> {
        let db_file = work.file(DATABASE);
        let manifest = if is_database(source)? {
            fs::copy(source, &db_file)?;
            None
        } else {
            let mut archive = Archive::open(source)?;
            let manifest = archive.manifest().clone();
            // Before unpacking anything.
            check_schema(source, Some(&manifest.version), manifest.schema)?;
            archive.extract(DATABASE, &db_file)?;
            if manifest.file(CONFIG).is_some() {
                if options.keep_config {
                    tracing::debug!("restore of {name}: keeping the current {CONFIG}");
                } else {
                    archive.extract(CONFIG, &work.file(CONFIG))?;
                }
            }
            Some(manifest)
        };
        let (schema_from, schema_to) = upgrade(&db_file, source)?;

        let replaces_config = work.file(CONFIG).is_file();
        let config = if replaces_config {
            Config::load_from(data_dir, &work.file(CONFIG), Overrides::default())
                .map_err(|err| BackupError::BadConfig(config_problem(err)))?
        } else {
            Config::load(data_dir, Overrides::default())?
        };

        let summary = Summary {
            warnings: warnings(data_dir, manifest.as_ref(), &config, replaces_config),
            manifest,
            schema_from,
            schema_to,
            replaces_config,
            storage_dir: config.storage_dir,
        };
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            name: name.to_owned(),
            summary,
            work,
        })
    }

    pub fn summary(&self) -> &Summary {
        &self.summary
    }

    /// Restores the backup: records the restore in the restored database,
    /// backs up the current one (if any) to `backups/pre-restore-<time>.zip`,
    /// and moves the restored files into place. Returns the path of that
    /// backup.
    ///
    /// The lock proves that no server is running on the data directory.
    pub fn apply(self, _lock: &DataLock, origin: &Origin) -> Result<Option<PathBuf>, BackupError> {
        self.finish_database(origin)?;
        let safety_backup = self.back_up_current(origin)?;
        self.move_into_place()?;

        // A restore run with sudo must leave files the service can open.
        let mut restored = vec![config::db_file(&self.data_dir)];
        if self.summary.replaces_config {
            restored.push(self.data_dir.join(CONFIG));
        }
        restored.extend(safety_backup.iter().cloned());
        for path in &restored {
            give_owner_of(&self.data_dir, path);
        }
        Ok(safety_backup)
    }

    /// Ends the restored database's sessions and uploads and records the
    /// restore in its audit log.
    fn finish_database(&self, origin: &Origin) -> Result<(), BackupError> {
        let conn = db::open_writer(&self.work.file(DATABASE), OpenMode::Existing)?;
        let actor = match origin {
            Origin::Cli => Actor::Cli,
            Origin::Admin { user } => Actor::Named(user),
        };
        let manifest = self.summary.manifest.as_ref();
        let detail = json!({
            "version": manifest.map(|m| &m.version),
            "createdAt": manifest.map(|m| m.created_at),
            "config": self.summary.replaces_config,
        });
        audit::record(
            &conn,
            &audit::Entry::new(actor, Action::BackupRestored)
                .target(&self.name)
                .detail(detail),
        )?;
        db::backup::prepare_restored(&conn)?;
        Ok(())
    }

    /// Backs up the current database and `config.toml`, if there is a
    /// database, and deletes the oldest such backups.
    fn back_up_current(&self, origin: &Origin) -> Result<Option<PathBuf>, BackupError> {
        let current = config::db_file(&self.data_dir);
        if !current.is_file() {
            return Ok(None);
        }
        let config = Config::load(&self.data_dir, Overrides::default())?;
        let conn = db::open_writer(&current, OpenMode::Existing)?;
        let dir = config.backups_dir();
        fs::create_dir_all(&dir)?;
        let name = format!(
            "{PRE_RESTORE_PREFIX}{}.zip",
            clock::format_compact(clock::now_unix())
        );
        let path = dir.join(name);
        super::create(&conn, &config, origin.clone(), &path)?;
        db::backup::prune(&dir, PRE_RESTORE_PREFIX, ".zip", config.backups_to_keep);
        Ok(Some(path))
    }

    /// Moves the current files aside and the restored ones in, all on one
    /// filesystem. If any move fails, the ones done are undone.
    ///
    /// Other processes (`nanocloud user list`, say) may have the current
    /// database open meanwhile.
    fn move_into_place(&self) -> Result<(), BackupError> {
        let aside = self.work.file("previous");
        fs::create_dir(&aside)?;

        // The database goes first: with it gone, nobody can open it and
        // leave a new -wal or -shm beside the restored one.
        let mut replaced = vec![
            DATABASE.to_owned(),
            format!("{DATABASE}-wal"),
            format!("{DATABASE}-shm"),
        ];
        let mut incoming = vec![DATABASE];
        if self.summary.replaces_config {
            replaced.push(CONFIG.to_owned());
            incoming.push(CONFIG);
        }
        // `true` for a file that need not exist.
        let moves = replaced
            .iter()
            .map(|name| (self.data_dir.join(name), aside.join(name), true))
            .chain(
                incoming
                    .iter()
                    .map(|name| (self.work.file(name), self.data_dir.join(name), false)),
            );

        let mut done = Vec::new();
        for (from, to, optional) in moves {
            match platform::rename_when_free(&from, &to) {
                Ok(()) => done.push((from, to)),
                // Asked only now: a -wal or -shm goes away when its last
                // reader closes.
                Err(err) if optional && err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => {
                    for (from, to) in done.iter().rev() {
                        if let Err(err) = platform::rename_when_free(to, from) {
                            tracing::error!(
                                "cannot move {} back to {}: {err}",
                                to.display(),
                                from.display()
                            );
                        }
                    }
                    return Err(err.into());
                }
            }
        }
        Ok(())
    }
}

/// A backup sent over the network, kept in the restore folder until it
/// is checked.
pub struct Upload {
    data_dir: PathBuf,
    work: WorkDir,
}

impl Upload {
    /// The name errors give the backup: its path means nothing to the
    /// person who sent it.
    const NAME: &str = "the uploaded file";

    pub fn create(data_dir: &Path) -> io::Result<Self> {
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            work: WorkDir::create(data_dir)?,
        })
    }

    /// Where to write the backup.
    pub fn path(&self) -> PathBuf {
        self.work.file("upload.zip")
    }

    /// [`Restore::prepare`] for the received backup. It always keeps the
    /// current `config.toml`: that holds settings of the host, such as
    /// where files are stored and how the server listens, which nothing
    /// sent over the network may change.
    pub fn prepare(self) -> Result<Restore, BackupError> {
        let source = self.path();
        let options = Options { keep_config: true };
        Restore::prepare_in(self.work, &self.data_dir, &source, "upload", options)
            .map_err(|err| err.naming(Self::NAME))
    }
}

/// `true` if `path` is an SQLite database rather than an archive.
fn is_database(path: &Path) -> io::Result<bool> {
    let mut header = [0; SQLITE_HEADER.len()];
    match File::open(path)?.read_exact(&mut header) {
        Ok(()) => Ok(&header == SQLITE_HEADER),
        // Too short for either; the archive check says what it is not.
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(err) => Err(err),
    }
}

fn check_schema(source: &Path, made_by: Option<&str>, schema: u32) -> Result<(), BackupError> {
    let supported = migrate::latest_version();
    if schema > supported {
        return Err(BackupError::TooNew {
            path: source.to_path_buf(),
            made_by: made_by.map(str::to_owned),
            schema,
            supported,
        });
    }
    Ok(())
}

/// Checks the unpacked database at `path` and brings it to this
/// version's schema. Returns the schema versions before and after.
fn upgrade(path: &Path, source: &Path) -> Result<(u32, u32), BackupError> {
    let unusable = |reason: String| BackupError::BadDatabase {
        path: source.to_path_buf(),
        reason,
    };
    let sqlite = |err: rusqlite::Error| unusable(err.to_string());

    let mut conn = db::open_writer(path, OpenMode::Existing).map_err(sqlite)?;
    if let Some(problem) = db::backup::integrity_problem(&conn).map_err(sqlite)? {
        return Err(unusable(format!("it is damaged ({problem})")));
    }
    let schema = migrate::current_version(&conn).map_err(sqlite)?;
    if schema == 0 {
        return Err(unusable("it holds no NanoCloud data".to_owned()));
    }
    check_schema(source, None, schema)?;
    let outcome = migrate::run_on_copy(&mut conn).map_err(|err| unusable(err.to_string()))?;
    Ok((outcome.from, outcome.to))
}

/// What is wrong with a config file, without the path of the unpacked
/// copy (which is gone by the time anyone reads the message).
fn config_problem(err: ConfigError) -> String {
    match err {
        ConfigError::Parse { message, .. } => message,
        ConfigError::Invalid(message) => message,
        ConfigError::Read { source, .. } => source.to_string(),
    }
}

/// What may not work after restoring into `data_dir`, whose configuration
/// will be `config`.
fn warnings(
    data_dir: &Path,
    manifest: Option<&Manifest>,
    config: &Config,
    replaces_config: bool,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Some(manifest) = manifest {
        let here = version::platform();
        let os = |platform: &str| platform.split('-').next().unwrap_or_default().to_owned();
        if os(&manifest.platform) != os(&here) {
            warnings.push(format!(
                "The backup was made on {} and this is {here}: check the paths in config.toml.",
                manifest.platform
            ));
        }
        if !data_dir::same_dir(Path::new(&manifest.data_dir), data_dir) {
            warnings.push(format!(
                "The backup comes from the data directory {}, not {}.",
                manifest.data_dir,
                data_dir.display()
            ));
        }
        if !data_dir::same_dir(Path::new(&manifest.storage_dir), &config.storage_dir) {
            warnings.push(format!(
                "The backup's storage folder was {}; after the restore it is {}.",
                manifest.storage_dir,
                config.storage_dir.display()
            ));
        }
    }
    if !config.storage_dir.is_dir() {
        warnings.push(format!(
            "The storage folder {} does not exist, so NanoCloud would start with an empty \
             one. Copy the files there first, or set storage_dir in config.toml.",
            config.storage_dir.display()
        ));
    }
    let current_config = data_dir.join(CONFIG);
    if replaces_config && current_config.is_file() && !config::db_file(data_dir).is_file() {
        warnings.push(format!(
            "{} is replaced, and not backed up: there is no database to back up with it.",
            current_config.display()
        ));
    }
    warnings
}

/// Gives `path` the owner of `dir` (on Linux and macOS), when it differs.
/// Only root can give a file away; for anyone else this changes nothing.
#[cfg(unix)]
fn give_owner_of(dir: &Path, path: &Path) {
    use std::os::unix::fs::MetadataExt;

    let (Ok(owner), Ok(file)) = (fs::metadata(dir), fs::metadata(path)) else {
        return;
    };
    if (file.uid(), file.gid()) != (owner.uid(), owner.gid()) {
        let _ = std::os::unix::fs::chown(path, Some(owner.uid()), Some(owner.gid()));
    }
}

#[cfg(not(unix))]
fn give_owner_of(_dir: &Path, _path: &Path) {}

/// `<data>/restore/work-…/`, where a backup is unpacked and checked.
/// Removed when dropped, with `restore/` if nothing else is left in it.
struct WorkDir(PathBuf);

impl WorkDir {
    fn create(data_dir: &Path) -> io::Result<Self> {
        let parent = data_dir.join(RESTORE_DIR);
        fs::create_dir_all(&parent)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = parent.join(format!("work-{}-{nanos}", std::process::id()));
        // `create_dir` (not `_all`) fails if the name is taken.
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        if let Some(parent) = self.0.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::backup::{self, tests::installation};

    fn marker(db: &Path) -> String {
        Connection::open(db)
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key = 'marker'", [], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn count(db: &Path, sql: &str) -> i64 {
        Connection::open(db)
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    }

    /// The installation the backups come from: marker "42", one session,
    /// `port = 9000`.
    fn original(root: &Path) -> (Config, Connection) {
        let dir = root.join("original");
        fs::create_dir(&dir).unwrap();
        let (config, conn) = installation(&dir);
        conn.execute_batch(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at,
                                password_changed_at)
             VALUES (1, 'alice', 'x', 'admin', 0, 0, 0);
             INSERT INTO sessions (token_hash, user_id, created_at, last_seen_at, expires_at)
             VALUES (x'00', 1, 0, 0, 0);",
        )
        .unwrap();
        (config, conn)
    }

    fn archive_of(root: &Path) -> PathBuf {
        let (config, conn) = original(root);
        let path = root.join("backup.zip");
        backup::create(&conn, &config, Origin::Cli, &path).unwrap();
        path
    }

    /// The installation restored into: marker "7", `port = 9100`.
    fn current(root: &Path) -> PathBuf {
        let dir = root.join("current");
        fs::create_dir(&dir).unwrap();
        let (config, conn) = installation(&dir);
        conn.execute(
            "UPDATE settings SET value = '\"7\"' WHERE key = 'marker'",
            [],
        )
        .unwrap();
        fs::write(config.config_file(), "port = 9100\n").unwrap();
        dir
    }

    fn prepare(data_dir: &Path, source: &Path) -> Result<Restore, BackupError> {
        Restore::prepare(data_dir, source, Options::default())
    }

    #[test]
    fn a_restore_replaces_the_database_and_config_and_backs_up_both() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let source = archive_of(root);
        let data = current(root);
        let db = config::db_file(&data);

        let restore = prepare(&data, &source).unwrap();
        // Checking changed nothing.
        assert_eq!(marker(&db), "\"7\"");
        let summary = restore.summary();
        assert!(summary.replaces_config);
        assert_eq!(summary.schema_from, migrate::latest_version());
        assert_eq!(summary.storage_dir, data.join("storage"));
        let warnings = summary.warnings.join("\n");
        assert!(
            warnings.contains("comes from the data directory"),
            "{warnings}"
        );
        assert!(warnings.contains("storage folder was"), "{warnings}");
        assert!(warnings.contains("does not exist"), "{warnings}");

        let lock = data_dir::lock(&data).unwrap();
        let safety = restore.apply(&lock, &Origin::Cli).unwrap().unwrap();

        assert_eq!(marker(&db), "\"42\"");
        assert_eq!(
            fs::read_to_string(data.join(CONFIG)).unwrap(),
            "port = 9000\n"
        );
        assert_eq!(count(&db, "SELECT count(*) FROM sessions"), 0);
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM audit_log WHERE action = 'backup.restore' \
                 AND actor_name = '(command line)' AND target = 'backup.zip'"
            ),
            1
        );
        assert!(!data.join(RESTORE_DIR).exists());

        // The safety backup holds what was replaced.
        let name = safety.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(PRE_RESTORE_PREFIX), "{name}");
        let mut old = Archive::open(&safety).unwrap();
        let old_db = root.join("old.db");
        old.extract(DATABASE, &old_db).unwrap();
        assert_eq!(marker(&old_db), "\"7\"");
        let old_config = root.join("old.toml");
        old.extract(CONFIG, &old_config).unwrap();
        assert_eq!(fs::read_to_string(old_config).unwrap(), "port = 9100\n");
    }

    #[test]
    fn restore_with_keep_config_replaces_only_the_database() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let source = archive_of(root);
        let data = current(root);

        let options = Options { keep_config: true };
        let restore = Restore::prepare(&data, &source, options).unwrap();
        assert!(!restore.summary().replaces_config);
        restore
            .apply(&data_dir::lock(&data).unwrap(), &Origin::Cli)
            .unwrap();
        assert_eq!(marker(&config::db_file(&data)), "\"42\"");
        assert_eq!(
            fs::read_to_string(data.join(CONFIG)).unwrap(),
            "port = 9100\n"
        );
    }

    #[test]
    fn a_database_file_restores_into_a_new_data_directory() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (_, conn) = original(root);
        let source = root.join("pre-update-snapshot.db");
        db::backup::vacuum_into(&conn, &source).unwrap();
        let data = root.join("new");

        let restore = prepare(&data, &source).unwrap();
        assert!(restore.summary().manifest.is_none());
        let admin = Origin::Admin {
            user: "alice".into(),
        };
        let lock = data_dir::lock(&data).unwrap();
        // Nothing to back up on a new installation.
        assert_eq!(restore.apply(&lock, &admin).unwrap(), None);

        let db = config::db_file(&data);
        assert_eq!(marker(&db), "\"42\"");
        assert!(!data.join(CONFIG).exists());
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM audit_log WHERE actor_name = 'alice' \
                 AND actor_user_id IS NULL"
            ),
            1
        );
    }

    #[test]
    fn an_older_database_is_upgraded() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("v1.db");
        migrate::run_up_to(&mut db::open_writer(&source, OpenMode::Create).unwrap(), 1);

        let restore = prepare(&root.path().join("data"), &source).unwrap();
        let summary = restore.summary();
        assert_eq!(
            (summary.schema_from, summary.schema_to),
            (1, migrate::latest_version())
        );
        // The backup itself is not changed.
        assert_eq!(count(&source, "PRAGMA user_version"), 1);
    }

    #[test]
    fn a_backup_from_a_newer_version_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (config, conn) = original(root);
        let newer = migrate::latest_version() + 1;
        conn.pragma_update(None, "user_version", newer).unwrap();
        let data = root.join("data");

        let archive = root.join("newer.zip");
        backup::create(&conn, &config, Origin::Cli, &archive).unwrap();
        let err = prepare(&data, &archive).err().unwrap();
        assert!(
            matches!(err, BackupError::TooNew { made_by: Some(_), schema, .. } if schema == newer),
            "{err}"
        );
        assert!(err.to_string().contains("Update NanoCloud first"), "{err}");

        let file = root.join("newer.db");
        db::backup::vacuum_into(&conn, &file).unwrap();
        let err = prepare(&data, &file).err().unwrap();
        assert!(
            matches!(err, BackupError::TooNew { made_by: None, .. }),
            "{err}"
        );
        assert!(!data.join(RESTORE_DIR).exists());
    }

    #[test]
    fn damaged_or_foreign_files_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let data = root.join("data");

        let junk = root.join("junk.db");
        let mut bytes = SQLITE_HEADER.to_vec();
        bytes.resize(4096, 0xAB);
        fs::write(&junk, bytes).unwrap();
        let err = prepare(&data, &junk).err().unwrap();
        assert!(matches!(err, BackupError::BadDatabase { .. }), "{err}");

        let empty = root.join("empty.db");
        Connection::open(&empty)
            .unwrap()
            .execute_batch("CREATE TABLE t (x)")
            .unwrap();
        let err = prepare(&data, &empty).err().unwrap().to_string();
        assert!(err.contains("holds no NanoCloud data"), "{err}");

        // A config.toml this version does not understand.
        let (config, conn) = original(root);
        fs::write(config.config_file(), "prot = 9000\n").unwrap();
        let archive = root.join("bad-config.zip");
        backup::create(&conn, &config, Origin::Cli, &archive).unwrap();
        let err = prepare(&data, &archive).err().unwrap();
        assert!(matches!(err, BackupError::BadConfig(_)), "{err}");
        assert!(err.to_string().contains("prot"), "{err}");
        assert!(!err.to_string().contains(RESTORE_DIR), "{err}");

        assert!(!data.join(RESTORE_DIR).exists());
    }

    /// Windows refuses to move a database that is open (`nanocloud user
    /// list`, say): the restore waits for it to be closed.
    #[test]
    fn a_restore_waits_for_an_open_database() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let source = archive_of(root);
        let data = current(root);
        let db = config::db_file(&data);
        let restore = prepare(&data, &source).unwrap();

        let reader = Connection::open(&db).unwrap();
        reader
            .query_row("SELECT count(*) FROM settings", [], |_| Ok(()))
            .unwrap();
        let closing = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            drop(reader);
        });

        let lock = data_dir::lock(&data).unwrap();
        restore.apply(&lock, &Origin::Cli).unwrap();
        closing.join().unwrap();
        assert_eq!(marker(&db), "\"42\"");
    }

    #[test]
    fn a_failed_restore_puts_the_current_files_back() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let source = archive_of(root);
        let data = current(root);

        let restore = prepare(&data, &source).unwrap();
        // The second move in fails.
        fs::remove_file(restore.work.file(CONFIG)).unwrap();
        let lock = data_dir::lock(&data).unwrap();
        assert!(restore.apply(&lock, &Origin::Cli).is_err());

        assert_eq!(marker(&config::db_file(&data)), "\"7\"");
        assert_eq!(
            fs::read_to_string(data.join(CONFIG)).unwrap(),
            "port = 9100\n"
        );
        assert!(!data.join(RESTORE_DIR).exists());
    }
}
