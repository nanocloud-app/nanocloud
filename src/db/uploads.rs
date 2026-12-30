//! Upload sessions: what is being uploaded where, and which chunks have
//! arrived. The rules (limits, ownership, completing) live in
//! [`crate::upload`]; this module only stores and queries rows.

use rusqlite::{Connection, OptionalExtension, Row};

use crate::upload::bitmap::Bitmap;

/// One upload in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadRow {
    pub id: String,
    /// `None` for a public visitor's upload.
    pub owner_user_id: Option<i64>,
    /// Destination folder, storage-relative (`""` is the root).
    pub dir: String,
    pub name: String,
    /// Create missing folders of `dir` when the upload completes.
    pub create_folders: bool,
    pub size: u64,
    /// Modification time to give the finished file (Unix seconds).
    pub mtime: Option<i64>,
    pub fingerprint: String,
    pub chunk_size: u64,
    pub received: Bitmap,
    pub created_at: i64,
    pub updated_at: i64,
}

const COLUMNS: &str = "id, owner_user_id, dir, name, create_folders, size, mtime, fingerprint, \
                       chunk_size, total_chunks, received, created_at, updated_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<UploadRow> {
    let total_chunks: u32 = row.get("total_chunks")?;
    let bytes: Vec<u8> = row.get("received")?;
    let received = Bitmap::from_bytes(bytes, total_chunks).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            10,
            rusqlite::types::Type::Blob,
            "the received-chunks bitmap does not match the chunk count".into(),
        )
    })?;
    Ok(UploadRow {
        id: row.get("id")?,
        owner_user_id: row.get("owner_user_id")?,
        dir: row.get("dir")?,
        name: row.get("name")?,
        create_folders: row.get("create_folders")?,
        size: get_u64(row, "size")?,
        mtime: row.get("mtime")?,
        fingerprint: row.get("fingerprint")?,
        chunk_size: get_u64(row, "chunk_size")?,
        received,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

/// Sizes are `u64` in Rust and `INTEGER` (`i64`) in SQLite. Upload sizes
/// are far below `i64::MAX` (see [`crate::upload::ChunkPlan`]), so these
/// conversions only fail on a damaged row.
fn sql_u64(value: u64) -> rusqlite::Result<i64> {
    i64::try_from(value).map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))
}

fn get_u64(row: &Row<'_>, column: &str) -> rusqlite::Result<u64> {
    let value: i64 = row.get(column)?;
    u64::try_from(value).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Integer, Box::new(err))
    })
}

pub fn insert(conn: &Connection, upload: &UploadRow) -> rusqlite::Result<()> {
    conn.execute(
        &format!("INSERT INTO uploads ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"),
        rusqlite::params![
            upload.id,
            upload.owner_user_id,
            upload.dir,
            upload.name,
            upload.create_folders,
            sql_u64(upload.size)?,
            upload.mtime,
            upload.fingerprint,
            sql_u64(upload.chunk_size)?,
            upload.received.len(),
            upload.received.as_bytes(),
            upload.created_at,
            upload.updated_at,
        ],
    )?;
    Ok(())
}

pub fn find(conn: &Connection, id: &str) -> rusqlite::Result<Option<UploadRow>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM uploads WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()
}

/// What identifies "the same file, to the same place, by the same account"
/// when an upload is offered again.
pub struct ResumeKey<'a> {
    pub owner_user_id: i64,
    pub dir: &'a str,
    pub name: &'a str,
    pub fingerprint: &'a str,
    pub size: u64,
}

/// An upload that can be continued instead of starting over. Only account
/// uploads are found this way (public visitors resume by ID only).
pub fn find_resumable(
    conn: &Connection,
    key: &ResumeKey<'_>,
) -> rusqlite::Result<Option<UploadRow>> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM uploads
             WHERE owner_user_id = ?1 AND dir = ?2 AND name = ?3 AND fingerprint = ?4 AND size = ?5
             ORDER BY updated_at DESC LIMIT 1"
        ),
        rusqlite::params![
            key.owner_user_id,
            key.dir,
            key.name,
            key.fingerprint,
            sql_u64(key.size)?
        ],
        from_row,
    )
    .optional()
}

/// Uploads in progress, for the admin overview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub count: u32,
    /// Disk space reserved by them (their full sizes).
    pub reserved_bytes: u64,
}

pub fn summary(conn: &Connection) -> rusqlite::Result<Summary> {
    conn.query_row(
        "SELECT count(*) AS count, coalesce(sum(size), 0) AS reserved FROM uploads",
        [],
        |row| {
            Ok(Summary {
                count: row.get("count")?,
                reserved_bytes: get_u64(row, "reserved")?,
            })
        },
    )
}

/// Number of uploads in progress for an owner (`None`: public visitors).
pub fn count_for_owner(conn: &Connection, owner_user_id: Option<i64>) -> rusqlite::Result<u32> {
    conn.query_row(
        "SELECT count(*) FROM uploads WHERE owner_user_id IS ?1",
        [owner_user_id],
        |row| row.get(0),
    )
}

/// Records that chunk `index` has arrived and returns the updated bitmap
/// (`None` if the upload no longer exists). Run inside a write transaction,
/// so concurrent chunks never lose each other's bits.
pub fn mark_received(
    conn: &Connection,
    id: &str,
    index: u32,
    now: i64,
) -> rusqlite::Result<Option<Bitmap>> {
    let Some(mut upload) = find(conn, id)? else {
        return Ok(None);
    };
    upload.received.set(index);
    conn.execute(
        "UPDATE uploads SET received = ?2, updated_at = ?3 WHERE id = ?1",
        rusqlite::params![id, upload.received.as_bytes(), now],
    )?;
    Ok(Some(upload.received))
}

/// Keeps a resumed upload from expiring.
pub fn touch(conn: &Connection, id: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE uploads SET updated_at = ?2 WHERE id = ?1",
        rusqlite::params![id, now],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM uploads WHERE id = ?1", [id])? > 0)
}

/// Deletes an upload only if it still has not changed since `cutoff` (it
/// may have been resumed after [`stale`] listed it).
pub fn delete_if_stale(conn: &Connection, id: &str, cutoff: i64) -> rusqlite::Result<bool> {
    let deleted = conn.execute(
        "DELETE FROM uploads WHERE id = ?1 AND updated_at < ?2",
        rusqlite::params![id, cutoff],
    )?;
    Ok(deleted > 0)
}

/// IDs of uploads that have not changed since `cutoff`.
pub fn stale(conn: &Connection, cutoff: i64) -> rusqlite::Result<Vec<String>> {
    let mut statement = conn.prepare("SELECT id FROM uploads WHERE updated_at < ?1")?;
    let ids = statement.query_map([cutoff], |row| row.get(0))?;
    ids.collect()
}

/// Whether an upload with this ID exists (the orphaned-file sweep).
pub fn exists(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    conn.query_row("SELECT 1 FROM uploads WHERE id = ?1", [id], |_| Ok(()))
        .optional()
        .map(|found| found.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::{
            migrate,
            users::{self, NewUser, Role},
        },
        perms::Permissions,
    };

    fn setup() -> (Connection, i64) {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate::run_in_memory(&mut conn);
        let id = users::create(
            &conn,
            &NewUser {
                username: "alice",
                password_hash: "x",
                role: Role::User,
                permissions: Permissions::default(),
            },
        )
        .unwrap();
        (conn, id)
    }

    fn row(id: &str, owner: Option<i64>) -> UploadRow {
        UploadRow {
            id: id.to_owned(),
            owner_user_id: owner,
            dir: "Photos".into(),
            name: "a.jpg".into(),
            create_folders: false,
            size: 25,
            mtime: Some(1_700_000_000),
            fingerprint: "fp".into(),
            chunk_size: 10,
            received: Bitmap::new(3),
            created_at: 100,
            updated_at: 100,
        }
    }

    fn id(n: u8) -> String {
        format!("{n:032x}")
    }

    #[test]
    fn upload_records_can_be_created_updated_and_deleted() {
        let (conn, alice) = setup();
        let upload = row(&id(1), Some(alice));
        insert(&conn, &upload).unwrap();
        assert_eq!(find(&conn, &id(1)).unwrap(), Some(upload));

        let bitmap = mark_received(&conn, &id(1), 2, 150).unwrap().unwrap();
        assert_eq!(bitmap.ranges(), [[2, 2]]);
        let stored = find(&conn, &id(1)).unwrap().unwrap();
        assert_eq!(stored.received, bitmap);
        assert_eq!(stored.updated_at, 150);

        assert!(exists(&conn, &id(1)).unwrap());
        assert!(delete(&conn, &id(1)).unwrap());
        assert!(!delete(&conn, &id(1)).unwrap());
        assert_eq!(mark_received(&conn, &id(1), 0, 200).unwrap(), None);
    }

    #[test]
    fn resume_lookup_matches_account_target_and_file() {
        let (conn, alice) = setup();
        insert(&conn, &row(&id(1), Some(alice))).unwrap();
        insert(&conn, &row(&id(2), None)).unwrap();
        let key = |fingerprint, size| ResumeKey {
            owner_user_id: alice,
            dir: "Photos",
            name: "a.jpg",
            fingerprint,
            size,
        };
        assert_eq!(
            find_resumable(&conn, &key("fp", 25)).unwrap().unwrap().id,
            id(1)
        );
        assert!(find_resumable(&conn, &key("other", 25)).unwrap().is_none());
        assert!(find_resumable(&conn, &key("fp", 26)).unwrap().is_none());

        assert_eq!(count_for_owner(&conn, Some(alice)).unwrap(), 1);
        assert_eq!(count_for_owner(&conn, None).unwrap(), 1);
    }

    #[test]
    fn idle_uploads_are_stale_and_deleting_a_user_removes_theirs() {
        let (conn, alice) = setup();
        insert(&conn, &row(&id(1), Some(alice))).unwrap();
        insert(&conn, &row(&id(2), None)).unwrap();
        touch(&conn, &id(2), 500).unwrap();
        assert_eq!(stale(&conn, 200).unwrap(), [id(1)]);
        assert!(!delete_if_stale(&conn, &id(2), 200).unwrap());

        // Deleting the account deletes its uploads.
        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();
        assert!(find(&conn, &id(1)).unwrap().is_none());
        assert!(find(&conn, &id(2)).unwrap().is_some());
    }
}
