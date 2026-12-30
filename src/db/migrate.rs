//! Schema migrations.
//!
//! The schema is described by an ordered list of [`Migration`]s compiled into
//! the binary. A database records how far it has been migrated in two places:
//!
//! * `PRAGMA user_version` — the authoritative schema version (an integer in
//!   the database header, updated atomically with each migration);
//! * the `schema_migrations` table — history: which migration ran when, with
//!   a checksum of its content.
//!
//! On every start [`run`]:
//!
//! 1. refuses to touch a database **newer** than the binary (downgrade guard);
//! 2. verifies the checksums of applied migrations (released migrations must
//!    never be edited);
//! 3. if anything is pending on an existing database, takes a backup;
//! 4. applies all pending migrations in **one transaction** — the database
//!    ends up either fully upgraded or exactly as it was.
//!
//! # Adding a migration
//!
//! Append an entry to [`MIGRATIONS`] with the next version number. Prefer
//! SQL (`migrations/NNNN_name.sql`); use a Rust step only for data
//! transformations that SQL cannot express. Migration SQL runs inside a
//! transaction, where `PRAGMA foreign_keys` cannot be changed; table rebuilds
//! should follow SQLite's documented "12-step" procedure without it.

use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

use super::backup::{self, BackupError};
use crate::{clock, hash};

/// One step in the schema history.
#[derive(Debug)]
pub struct Migration {
    /// Schema version after this migration. Starts at 1, no gaps.
    pub version: u32,
    /// Short name, matching the SQL file name (`0001_init.sql` → `init`).
    pub name: &'static str,
    pub step: Step,
}

/// What a migration does.
#[derive(Debug)]
pub enum Step {
    /// A batch of SQL statements.
    Sql(&'static str),
    /// Arbitrary code, for data changes SQL cannot express.
    Rust(fn(&Transaction<'_>) -> rusqlite::Result<()>),
}

/// The complete schema history, oldest first.
///
/// **Released entries are immutable.** Changing one would make databases
/// that already applied it fail the checksum check.
pub static MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "init",
        step: Step::Sql(include_str!("../../migrations/0001_init.sql")),
    },
    Migration {
        version: 2,
        name: "uploads",
        step: Step::Sql(include_str!("../../migrations/0002_uploads.sql")),
    },
];

/// Bookkeeping table, created by the migrator itself rather than by a
/// numbered migration so it exists before the first one runs.
const BOOKKEEPING_SQL: &str = "
    CREATE TABLE IF NOT EXISTS schema_migrations (
        version    INTEGER PRIMARY KEY,
        name       TEXT    NOT NULL,
        checksum   TEXT    NOT NULL,
        applied_at INTEGER NOT NULL
    ) STRICT;
";

/// Errors that stop the migrator. In every case the database is unchanged.
#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error(
        "the database uses schema version {db}, but this NanoCloud build only supports up to \
         version {binary}.\n  It was probably upgraded by a newer NanoCloud. Run that newer \
         version again, or restore a matching backup from the backups directory."
    )]
    DatabaseTooNew { db: u32, binary: u32 },

    #[error(
        "migration {version:04}_{name} differs from the one applied to this database \
         (checksum mismatch). Released migrations must never be edited."
    )]
    ChecksumMismatch { version: u32, name: String },

    #[error("could not back up the database before upgrading it")]
    Backup(#[source] BackupError),

    #[error("migration {version:04}_{name} failed; the database was left unchanged")]
    Failed {
        version: u32,
        name: &'static str,
        #[source]
        source: rusqlite::Error,
    },

    #[error("the upgrade would leave {0} broken foreign key reference(s); nothing was changed")]
    ForeignKeyViolations(usize),

    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

/// Where automatic pre-upgrade backups go, and how many to keep.
#[derive(Debug, Clone)]
pub struct BackupPolicy {
    pub dir: PathBuf,
    pub keep: usize,
}

/// What [`run`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Schema version before.
    pub from: u32,
    /// Schema version after.
    pub to: u32,
    /// The backup taken before upgrading, if any.
    pub backup: Option<PathBuf>,
}

/// A row of the `schema_migrations` history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub version: u32,
    pub name: String,
    pub checksum: String,
    pub applied_at: i64,
}

/// Schema version supported by this binary.
pub fn latest_version() -> u32 {
    latest_in(MIGRATIONS)
}

/// The database's current schema version (`0` = empty database).
pub fn current_version(conn: &Connection) -> rusqlite::Result<u32> {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// The recorded migration history, oldest first. Empty for a new database.
pub fn applied(conn: &Connection) -> rusqlite::Result<Vec<Applied>> {
    let table_exists = conn
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !table_exists {
        return Ok(Vec::new());
    }

    let mut stmt = conn.prepare(
        "SELECT version, name, checksum, applied_at FROM schema_migrations ORDER BY version",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(Applied {
            version: row.get(0)?,
            name: row.get(1)?,
            checksum: row.get(2)?,
            applied_at: row.get(3)?,
        })
    })?;
    rows.collect()
}

/// Checks the database and returns the migrations that [`run`] would apply,
/// without changing anything. Used by `nanocloud migrate --dry-run/--status`.
pub fn pending(conn: &Connection) -> Result<Vec<&'static Migration>, MigrateError> {
    pending_in(conn, MIGRATIONS)
}

/// Brings the database up to [`latest_version`].
pub fn run(conn: &mut Connection, policy: &BackupPolicy) -> Result<Outcome, MigrateError> {
    run_with(conn, MIGRATIONS, Some(policy))
}

/// [`run`] without the backup: for a copy of a database, whose original
/// is the backup.
pub fn run_on_copy(conn: &mut Connection) -> Result<Outcome, MigrateError> {
    run_with(conn, MIGRATIONS, None)
}

/// Brings a fresh in-memory database to the latest schema, for unit tests
/// of the other `db` modules.
#[cfg(test)]
pub(crate) fn run_in_memory(conn: &mut Connection) {
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    run_on_copy(conn).expect("migrations apply to an empty database");
}

/// Brings a fresh database to schema `version`, as an older NanoCloud
/// left it, for tests of what happens to old databases.
#[cfg(test)]
pub(crate) fn run_up_to(conn: &mut Connection, version: u32) {
    let older = &MIGRATIONS[..version as usize];
    run_with(conn, older, None).expect("migrations apply to an empty database");
}

/// [`run`] with an explicit migration list (so tests can use their own).
fn run_with(
    conn: &mut Connection,
    migrations: &'static [Migration],
    policy: Option<&BackupPolicy>,
) -> Result<Outcome, MigrateError> {
    let from = current_version(conn)?;
    let pending = pending_in(conn, migrations)?;
    let Some(last) = pending.last() else {
        return Ok(Outcome {
            from,
            to: from,
            backup: None,
        });
    };
    let to = last.version;

    // A brand-new database has nothing worth backing up.
    let backup = if let Some(policy) = policy.filter(|_| from > 0) {
        let path = backup::pre_migration_backup(conn, &policy.dir, from, policy.keep)
            .map_err(MigrateError::Backup)?;
        tracing::info!("database backed up to {}", path.display());
        Some(path)
    } else {
        None
    };

    // All pending migrations share one transaction: if any step fails, the
    // transaction is dropped without commit and SQLite rolls everything back.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(BOOKKEEPING_SQL)?;
    for migration in &pending {
        tracing::info!(
            "applying migration {:04}_{}",
            migration.version,
            migration.name
        );
        apply(&tx, migration).map_err(|source| MigrateError::Failed {
            version: migration.version,
            name: migration.name,
            source,
        })?;
    }

    // Catch migrations that orphan rows (foreign keys are only checked per
    // statement, and table rebuilds can hide violations until here).
    let violations = count_foreign_key_violations(&tx)?;
    if violations > 0 {
        return Err(MigrateError::ForeignKeyViolations(violations));
    }

    tx.commit()?;
    Ok(Outcome { from, to, backup })
}

/// Applies one migration and records it, inside the caller's transaction.
fn apply(tx: &Transaction<'_>, migration: &Migration) -> rusqlite::Result<()> {
    match migration.step {
        Step::Sql(sql) => tx.execute_batch(sql)?,
        Step::Rust(step) => step(tx)?,
    }
    tx.execute(
        "INSERT INTO schema_migrations (version, name, checksum, applied_at)
         VALUES (?1, ?2, ?3, ?4)",
        (
            migration.version,
            migration.name,
            checksum(migration),
            clock::now_unix(),
        ),
    )?;
    tx.pragma_update(None, "user_version", migration.version)?;
    Ok(())
}

/// Runs the safety checks and lists the migrations newer than the database.
fn pending_in(
    conn: &Connection,
    migrations: &'static [Migration],
) -> Result<Vec<&'static Migration>, MigrateError> {
    debug_assert_sequential(migrations);
    let current = current_version(conn)?;
    let latest = latest_in(migrations);

    if current > latest {
        return Err(MigrateError::DatabaseTooNew {
            db: current,
            binary: latest,
        });
    }

    for row in applied(conn)? {
        let known = migrations.iter().find(|m| m.version == row.version);
        match known {
            Some(migration) if checksum_matches(migration, &row.checksum) => {}
            Some(_) => {
                return Err(MigrateError::ChecksumMismatch {
                    version: row.version,
                    name: row.name,
                });
            }
            // History mentions a migration this binary has never heard of.
            None => {
                return Err(MigrateError::DatabaseTooNew {
                    db: row.version.max(current),
                    binary: latest,
                });
            }
        }
    }

    Ok(migrations.iter().filter(|m| m.version > current).collect())
}

fn latest_in(migrations: &[Migration]) -> u32 {
    migrations.last().map_or(0, |m| m.version)
}

/// Content fingerprint of a migration (hex SHA-256).
///
/// For Rust steps only the name is hashed: the compiled code cannot be
/// inspected, so renaming is the only change that can be detected.
///
/// SQL is hashed with CRLF read as LF: a build from a Windows checkout with
/// `core.autocrlf` embeds the same migration with different line endings,
/// and that must not look like an edited migration.
fn checksum(migration: &Migration) -> String {
    match migration.step {
        Step::Sql(sql) => hash::sha256_hex(sql.replace("\r\n", "\n").as_bytes()),
        Step::Rust(_) => hash::sha256_hex(format!("rust:{}", migration.name).as_bytes()),
    }
}

/// Whether `stored` (read from a database) is this migration's checksum.
///
/// Also accepts the hash of the text with either line-ending style: a
/// database created by a build with CRLF line endings recorded that hash,
/// before checksums ignored the line-ending style, and an LF build must
/// still accept it (and the other way round).
fn checksum_matches(migration: &Migration, stored: &str) -> bool {
    if stored == checksum(migration) {
        return true;
    }
    let Step::Sql(sql) = migration.step else {
        return false;
    };
    let lf = sql.replace("\r\n", "\n");
    stored == hash::sha256_hex(lf.replace('\n', "\r\n").as_bytes())
}

fn count_foreign_key_violations(conn: &Connection) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    let mut count = 0;
    while rows.next()?.is_some() {
        count += 1;
    }
    Ok(count)
}

/// Programming-error check: versions must be 1, 2, 3, … in order.
fn debug_assert_sequential(migrations: &[Migration]) {
    debug_assert!(
        migrations
            .iter()
            .zip(1u32..)
            .all(|(migration, expected)| migration.version == expected),
        "migration versions must be numbered 1, 2, 3, ... without gaps"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{OpenMode, open_writer};

    #[test]
    fn migration_checksum_ignores_line_endings() {
        let lf = Migration {
            version: 1,
            name: "x",
            step: Step::Sql("A;\nB;\n"),
        };
        let crlf = Migration {
            version: 1,
            name: "x",
            step: Step::Sql("A;\r\nB;\r\n"),
        };
        let edited = Migration {
            version: 1,
            name: "x",
            step: Step::Sql("A;\nC;\n"),
        };
        assert_eq!(checksum(&lf), checksum(&crlf));
        assert_ne!(checksum(&lf), checksum(&edited));
        // A database created by a CRLF build stored the raw hash.
        let raw = hash::sha256_hex("A;\r\nB;\r\n".as_bytes());
        assert!(checksum_matches(&lf, &raw));
        assert!(checksum_matches(&crlf, &raw));
        assert!(!checksum_matches(&edited, &raw));
    }

    // Small schemas used to exercise the runner itself.
    static V1: &[Migration] = &[Migration {
        version: 1,
        name: "one",
        step: Step::Sql("CREATE TABLE a (x INTEGER) STRICT; INSERT INTO a VALUES (1);"),
    }];

    static V2: &[Migration] = &[
        Migration {
            version: 1,
            name: "one",
            step: Step::Sql("CREATE TABLE a (x INTEGER) STRICT; INSERT INTO a VALUES (1);"),
        },
        Migration {
            version: 2,
            name: "two",
            step: Step::Rust(|tx| {
                tx.execute_batch("CREATE TABLE b (y INTEGER) STRICT; INSERT INTO b VALUES (2);")
            }),
        },
    ];

    static V2_BROKEN: &[Migration] = &[
        Migration {
            version: 1,
            name: "one",
            step: Step::Sql("CREATE TABLE a (x INTEGER) STRICT; INSERT INTO a VALUES (1);"),
        },
        Migration {
            version: 2,
            name: "two",
            // The first statement succeeds, the second fails: the first
            // must be rolled back too.
            step: Step::Sql("CREATE TABLE b (y INTEGER) STRICT; INSERT INTO nope VALUES (1);"),
        },
    ];

    static V1_EDITED: &[Migration] = &[Migration {
        version: 1,
        name: "one",
        step: Step::Sql("CREATE TABLE a (x INTEGER, extra TEXT) STRICT;"),
    }];

    struct Fixture {
        _dir: tempfile::TempDir,
        conn: Connection,
        policy: BackupPolicy,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_writer(&dir.path().join("test.db"), OpenMode::Create).unwrap();
        let policy = BackupPolicy {
            dir: dir.path().join("backups"),
            keep: 3,
        };
        Fixture {
            _dir: dir,
            conn,
            policy,
        }
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1",
            [name],
            |_| Ok(()),
        )
        .optional()
        .unwrap()
        .is_some()
    }

    #[test]
    fn shipped_migrations_are_sequential_and_apply_cleanly() {
        debug_assert_sequential(MIGRATIONS);
        let mut f = fixture();
        let outcome = run(&mut f.conn, &f.policy).unwrap();
        assert_eq!(outcome.from, 0);
        assert_eq!(outcome.to, latest_version());
        assert_eq!(outcome.backup, None, "an empty database needs no backup");
        assert_eq!(applied(&f.conn).unwrap().len(), MIGRATIONS.len());
        for table in ["users", "sessions", "user_prefs", "settings", "audit_log"] {
            assert!(table_exists(&f.conn, table), "missing table {table}");
        }
    }

    #[test]
    fn running_migrations_again_changes_nothing() {
        let mut f = fixture();
        run_with(&mut f.conn, V1, Some(&f.policy)).unwrap();
        let again = run_with(&mut f.conn, V1, Some(&f.policy)).unwrap();
        assert_eq!(
            again,
            Outcome {
                from: 1,
                to: 1,
                backup: None
            }
        );
    }

    #[test]
    fn upgrading_backs_up_the_database_first() {
        let mut f = fixture();
        run_with(&mut f.conn, V1, Some(&f.policy)).unwrap();
        let outcome = run_with(&mut f.conn, V2, Some(&f.policy)).unwrap();
        assert_eq!((outcome.from, outcome.to), (1, 2));

        // The backup holds the *old* schema.
        let backup = outcome.backup.expect("a backup should be taken");
        assert!(backup.starts_with(&f.policy.dir));
        assert!(backup.to_string_lossy().ends_with("-schema0001.db"));
        let old = Connection::open(&backup).unwrap();
        assert_eq!(current_version(&old).unwrap(), 1);
        assert!(!table_exists(&old, "b"));
        assert!(table_exists(&f.conn, "b"));
    }

    #[test]
    fn failed_migration_leaves_database_untouched() {
        let mut f = fixture();
        run_with(&mut f.conn, V1, Some(&f.policy)).unwrap();

        let err = run_with(&mut f.conn, V2_BROKEN, Some(&f.policy)).unwrap_err();
        assert!(
            matches!(err, MigrateError::Failed { version: 2, .. }),
            "{err}"
        );
        assert_eq!(current_version(&f.conn).unwrap(), 1);
        assert!(!table_exists(&f.conn, "b"), "partial migration was kept");
        assert_eq!(applied(&f.conn).unwrap().len(), 1);
    }

    #[test]
    fn failure_on_empty_db_rolls_back_everything() {
        let mut f = fixture();
        run_with(&mut f.conn, V2_BROKEN, Some(&f.policy)).unwrap_err();
        assert_eq!(current_version(&f.conn).unwrap(), 0);
        assert!(!table_exists(&f.conn, "a"));
        assert!(!table_exists(&f.conn, "schema_migrations"));
    }

    #[test]
    fn newer_database_is_refused() {
        let mut f = fixture();
        run_with(&mut f.conn, V2, Some(&f.policy)).unwrap();

        // An older binary that only knows V1 must not touch it.
        let err = run_with(&mut f.conn, V1, Some(&f.policy)).unwrap_err();
        assert!(
            matches!(err, MigrateError::DatabaseTooNew { db: 2, binary: 1 }),
            "{err}"
        );
        assert!(!f.policy.dir.exists(), "no backup should be attempted");
    }

    #[test]
    fn edited_migration_is_detected() {
        let mut f = fixture();
        run_with(&mut f.conn, V1, Some(&f.policy)).unwrap();
        let err = run_with(&mut f.conn, V1_EDITED, Some(&f.policy)).unwrap_err();
        assert!(
            matches!(err, MigrateError::ChecksumMismatch { version: 1, .. }),
            "{err}"
        );
    }

    #[test]
    fn listing_pending_migrations_does_not_apply_them() {
        let mut f = fixture();
        run_with(&mut f.conn, V1, Some(&f.policy)).unwrap();
        let pending = pending_in(&f.conn, V2).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].name, "two");
        assert_eq!(current_version(&f.conn).unwrap(), 1);
    }
}
