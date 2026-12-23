//! SQLite access.
//!
//! SQLite allows many readers but only one writer at a time. [`Db`] mirrors
//! that directly:
//!
//! * **one writer connection** behind an async mutex — writes queue up in
//!   Rust instead of failing with `SQLITE_BUSY`;
//! * **a small pool of reader connections** — in WAL mode readers never block
//!   the writer and see a consistent snapshot.
//!
//! SQLite calls are blocking, so every closure runs on Tokio's blocking
//! thread pool (`spawn_blocking`) and never stalls the async workers.
//!
//! All SQL in NanoCloud lives in the sub-modules of `db`.

pub mod audit;
pub mod backup;
pub mod migrate;
pub mod prefs;
pub mod sessions;
pub mod settings;
pub mod uploads;
pub mod users;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use tokio::sync::{Mutex, Semaphore};

/// Maximum number of reader connections. A home server rarely has more
/// concurrent queries than this, and each connection costs a page cache.
const MAX_READERS: usize = 3;

/// How long a connection waits for a lock held by *another process* (for
/// example `nanocloud admin reset-password` while the server runs).
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Page cache size per connection, in KiB (SQLite's negative-value syntax
/// below means "KiB" rather than "pages").
const CACHE_SIZE_KIB: i64 = 8 * 1024;

/// Whether opening a database may create the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// Create the file if it does not exist (server start).
    Create,
    /// The file must already exist (CLI maintenance commands).
    Existing,
}

/// Handle to the database. Cheap to clone; all clones share the connections.
#[derive(Clone)]
pub struct Db {
    writer: Arc<Mutex<Connection>>,
    readers: Arc<ReaderPool>,
}

/// Reader connections, opened lazily and reused.
struct ReaderPool {
    path: PathBuf,
    /// Connections not currently in use.
    idle: StdMutex<Vec<Connection>>,
    /// Limits the number of connections in use at once.
    permits: Arc<Semaphore>,
}

impl Db {
    /// Wraps an already opened (and migrated) writer connection.
    ///
    /// Opening and migrating is done by the caller first, synchronously, so
    /// startup errors surface before the server begins accepting requests.
    pub fn new(writer: Connection, path: &Path) -> Self {
        Self {
            writer: Arc::new(Mutex::new(writer)),
            readers: Arc::new(ReaderPool {
                path: path.to_path_buf(),
                idle: StdMutex::new(Vec::with_capacity(MAX_READERS)),
                permits: Arc::new(Semaphore::new(MAX_READERS)),
            }),
        }
    }

    /// Runs a read-only query on a reader connection.
    ///
    /// Reader connections are opened with `query_only`, so an accidental
    /// write here fails instead of bypassing the writer queue.
    pub async fn read<T, E, F>(&self, f: F) -> Result<T, E>
    where
        F: FnOnce(&Connection) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<rusqlite::Error> + Send + 'static,
    {
        let permit = Arc::clone(&self.readers.permits)
            .acquire_owned()
            .await
            .expect("the reader semaphore is never closed");
        let pool = Arc::clone(&self.readers);

        run_blocking(move || {
            // Holding the permit for the whole call bounds open connections.
            let _permit = permit;
            let conn = match pool.take_idle() {
                Some(conn) => conn,
                None => open_reader(&pool.path)?,
            };
            let result = f(&conn);
            pool.put_back(conn);
            result
        })
        .await
    }

    /// Runs `f` on a connection of its own that, unlike a reader, may run
    /// `VACUUM INTO` (which writes its target file). It reads one
    /// consistent snapshot and never waits for the writer.
    pub async fn snapshot<T, E, F>(&self, f: F) -> Result<T, E>
    where
        F: FnOnce(&Connection) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<rusqlite::Error> + Send + 'static,
    {
        let path = self.readers.path.clone();
        run_blocking(move || f(&open_unguarded(&path)?)).await
    }

    /// Runs `f` inside a write transaction and commits it if `f` succeeds.
    ///
    /// If `f` returns an error (or panics) the transaction is rolled back and
    /// nothing is written. The transaction is `IMMEDIATE`: it takes the write
    /// lock up front, so it cannot fail half-way with `SQLITE_BUSY`.
    pub async fn write<T, E, F>(&self, f: F) -> Result<T, E>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<rusqlite::Error> + Send + 'static,
    {
        let mut conn = Arc::clone(&self.writer).lock_owned().await;
        run_blocking(move || {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let value = f(&tx)?;
            tx.commit()?;
            Ok(value)
        })
        .await
    }

    /// Moves the WAL contents into the main database file and truncates the
    /// WAL. Called on shutdown so the data dir is tidy (a single `.db` file)
    /// and a file-level copy is a complete backup.
    pub async fn checkpoint(&self) -> rusqlite::Result<()> {
        self.with_writer(|conn| conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())))
            .await
    }

    /// Lets SQLite refresh its query-planner statistics. Cheap when there is
    /// nothing to do; SQLite recommends running it periodically on
    /// long-lived connections.
    pub async fn optimize(&self) -> rusqlite::Result<()> {
        self.with_writer(|conn| conn.execute_batch("PRAGMA optimize"))
            .await
    }

    /// Runs `f` on the writer connection *outside* a transaction (needed for
    /// statements such as checkpoints that cannot run inside one).
    async fn with_writer<T, F>(&self, f: F) -> rusqlite::Result<T>
    where
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let mut conn = Arc::clone(&self.writer).lock_owned().await;
        run_blocking(move || f(&mut conn)).await
    }
}

impl ReaderPool {
    fn take_idle(&self) -> Option<Connection> {
        self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop()
    }

    fn put_back(&self, conn: Connection) {
        self.idle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(conn);
    }
}

/// Opens the writer connection and configures it.
///
/// The writer is the connection that switches the database to WAL mode
/// (a persistent setting stored in the file).
pub fn open_writer(path: &Path, mode: OpenMode) -> rusqlite::Result<Connection> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if mode == OpenMode::Create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let conn = Connection::open_with_flags(path, flags)?;
    configure(&conn)?;

    // WAL lets readers work while a write is in progress, and makes commits
    // cheaper (sequential appends instead of rewriting pages in place).
    let journal_mode: String =
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        // Some filesystems (certain network shares) cannot do WAL. SQLite
        // then keeps the previous mode; everything still works, just slower.
        tracing::warn!("SQLite could not enable WAL mode (using {journal_mode})");
    }
    Ok(conn)
}

/// Opens a reader connection: same settings as the writer, but writes are
/// refused (`query_only`).
fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    let conn = open_unguarded(path)?;
    conn.pragma_update(None, "query_only", true)?;
    Ok(conn)
}

/// Opens a connection to an existing database, configured like the writer.
fn open_unguarded(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    configure(&conn)?;
    Ok(conn)
}

/// Per-connection settings shared by the writer and the readers.
fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // With WAL, NORMAL is durable against application crashes and only
    // risks the last transactions on power loss — never corruption.
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // SQLite does not enforce foreign keys unless asked to, per connection.
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "cache_size", -CACHE_SIZE_KIB)?;
    Ok(())
}

/// Runs a blocking closure on Tokio's blocking pool and returns its result.
///
/// A panic inside the closure is re-raised in the caller, exactly as if the
/// code had run inline.
async fn run_blocking<T, F>(f: F) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(value) => value,
        Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
        // Blocking tasks are only cancelled when the runtime itself is
        // shutting down, at which point nobody is waiting for the result.
        Err(err) => panic!("database task did not complete: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let writer = open_writer(&path, OpenMode::Create).unwrap();
        writer
            .execute_batch("CREATE TABLE t (n INTEGER NOT NULL) STRICT;")
            .unwrap();
        (dir, Db::new(writer, &path))
    }

    #[tokio::test]
    async fn write_then_read() {
        let (_dir, db) = temp_db();
        db.write(|tx| tx.execute("INSERT INTO t (n) VALUES (42)", []))
            .await
            .unwrap();
        let n: i64 = db
            .read(|conn| conn.query_row("SELECT n FROM t", [], |row| row.get(0)))
            .await
            .unwrap();
        assert_eq!(n, 42);
    }

    #[tokio::test]
    async fn failed_write_is_rolled_back() {
        let (_dir, db) = temp_db();
        let result: Result<(), rusqlite::Error> = db
            .write(|tx| {
                tx.execute("INSERT INTO t (n) VALUES (1)", [])?;
                // Violates NOT NULL → the whole transaction must roll back.
                tx.execute("INSERT INTO t (n) VALUES (NULL)", [])?;
                Ok(())
            })
            .await;
        assert!(result.is_err());

        let count: i64 = db
            .read(|conn| conn.query_row("SELECT count(*) FROM t", [], |row| row.get(0)))
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn readers_refuse_writes() {
        let (_dir, db) = temp_db();
        let result = db
            .read(|conn| conn.execute("INSERT INTO t (n) VALUES (1)", []))
            .await;
        assert!(result.is_err(), "a reader connection accepted a write");
    }

    #[tokio::test]
    async fn database_is_in_wal_mode() {
        let (_dir, db) = temp_db();
        let mode: String = db
            .read(|conn| conn.pragma_query_value(None, "journal_mode", |row| row.get(0)))
            .await
            .unwrap();
        assert_eq!(mode, "wal");
        db.checkpoint().await.unwrap();
        db.optimize().await.unwrap();
    }
}
