//! The steps of an upload: open, send chunks, complete (or cancel), plus
//! the single-request upload for small files and the janitor's cleanup.
//!
//! Callers (the HTTP handlers) have already checked the `upload`
//! permission and validated the destination against the principal (hidden
//! names, visible paths). Everything here is about the session itself:
//! who owns it, which chunks it has, and getting the file into place.
//!
//! Where a step first waits on the client (for data, or for chunks still
//! arriving) the caller passes `still_allowed`, which is awaited after the
//! wait and before anything counts: rights can be taken away meanwhile.

use std::{
    io,
    path::Path,
    time::{Duration, SystemTime},
};

use axum::body::Bytes;
use futures_util::Stream;
use serde::Serialize;

use super::{
    ChunkPlan, MAX_OPEN_PER_OWNER, PART_EXTENSION, UploadId, WHOLE_EXTENSION, WHOLE_UPLOAD_MAX,
    bitmap::Bitmap,
    finish::{self, Destination},
    writer::{self, WriteError},
};
use crate::{
    auth::Principal,
    clock,
    db::{
        settings,
        uploads::{self, ResumeKey, UploadRow},
    },
    error::{AppError, AppResult},
    fs::{FsError, RelPath, ops::Entry, platform},
    state::AppState,
};

/// Longest accepted fingerprint. The client derives it from the file's
/// name, size and modification time; it only needs to tell files apart.
const MAX_FINGERPRINT_LEN: usize = 256;
/// Latest accepted modification time: the end of year 9999.
const MAX_MTIME: i64 = 253_402_300_799;
/// A `.part` file without a session is removed once it is this old. The
/// grace period covers the moment between creating the file and recording
/// its session.
const ORPHAN_PART_AGE: Duration = Duration::from_secs(10 * 60);
/// A whole-file upload's temp file is removed once it is this old (it only
/// exists while its single request runs).
const ORPHAN_WHOLE_AGE: Duration = Duration::from_secs(60 * 60);
/// How long a client is asked to wait when every write slot is busy.
const BUSY_RETRY: Duration = Duration::from_secs(1);

/// Who an upload session belongs to. Only its owner can see, continue,
/// complete or cancel it; for anyone else it does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    User(i64),
    /// Every public visitor. A public session can only be reached by its
    /// (unguessable) ID, which the browser keeps.
    Public,
}

impl Owner {
    pub fn of(principal: &Principal) -> Self {
        principal
            .user()
            .map_or(Self::Public, |user| Self::User(user.id))
    }

    fn user_id(self) -> Option<i64> {
        match self {
            Self::User(id) => Some(id),
            Self::Public => None,
        }
    }
}

/// What the client wants to upload.
#[derive(Debug, Clone)]
pub struct OpenRequest {
    pub destination: Destination,
    pub size: u64,
    /// Identifies the file for resuming (same file → same fingerprint).
    pub fingerprint: String,
    /// The client's preferred chunk size.
    pub chunk_size: Option<u64>,
}

/// The state of a session, as sent to the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub id: String,
    /// Where the file will be.
    pub path: RelPath,
    pub size: u64,
    pub chunk_size: u64,
    pub total_chunks: u32,
    /// Chunks already stored, as inclusive ranges: `[[0, 41], [43, 43]]`.
    pub received: Vec<[u32; 2]>,
    pub bytes_received: u64,
    /// Every chunk is in: the upload can be completed.
    pub complete: bool,
}

/// A session returned by [`open`].
#[derive(Debug, Serialize)]
pub struct Opened {
    #[serde(flatten)]
    pub status: Status,
    /// An existing session was found and continues where it stopped.
    pub resumed: bool,
}

/// A finished upload.
#[derive(Debug)]
pub struct Placed {
    pub path: RelPath,
    pub entry: Entry,
}

// ---------------------------------------------------------------- opening

/// Opens a session, or resumes the owner's existing one for the same file
/// and destination.
pub async fn open(state: &AppState, owner: Owner, request: OpenRequest) -> AppResult<Opened> {
    check_fingerprint(&request.fingerprint)?;
    check_mtime(request.destination.mtime)?;
    check_size_limit(state, request.size).await?;
    let plan = ChunkPlan::new(request.size, request.chunk_size)
        .ok_or_else(|| AppError::PayloadTooLarge("This file is too large to upload.".into()))?;
    let dir = request.destination.dir.to_string();

    if let Owner::User(user_id) = owner
        && let Some(status) = resume(state, user_id, &dir, &request).await?
    {
        return Ok(Opened {
            status,
            resumed: true,
        });
    }

    // Fail early (before any data is sent) if the upload cannot succeed.
    let storage = state.storage.clone();
    let destination = request.destination.clone();
    blocking(move || finish::check(&storage, &destination)).await?;
    if let Some(usage) = state.storage.disk.usage()
        && usage.free_bytes < request.size
    {
        return Err(FsError::NoSpace.into());
    }

    // The file comes first, then its session: a crash in between leaves
    // only a file without a session, which the janitor removes.
    let id = UploadId::generate();
    let part = state.uploads.part_path(&id);
    let size = request.size;
    blocking({
        let part = part.clone();
        move || create_part(&part, size).map_err(|err| FsError::from_io(err, &RelPath::root()))
    })
    .await?;

    let now = clock::now_unix();
    let row = UploadRow {
        id: id.to_string(),
        owner_user_id: owner.user_id(),
        dir,
        name: request.destination.name.clone(),
        create_folders: request.destination.create_folders,
        size,
        mtime: request.destination.mtime,
        fingerprint: request.fingerprint,
        chunk_size: plan.chunk_size,
        received: Bitmap::new(plan.total_chunks),
        created_at: now,
        updated_at: now,
    };
    let inserted = state
        .db
        .write({
            let row = row.clone();
            move |tx| -> AppResult<()> {
                // Counted in the same transaction as the insert, so parallel
                // requests cannot slip past the limit together.
                if uploads::count_for_owner(tx, row.owner_user_id)? >= MAX_OPEN_PER_OWNER {
                    return Err(AppError::Conflict(format!(
                        "There are already {MAX_OPEN_PER_OWNER} unfinished uploads. \
                         Finish or cancel some first."
                    )));
                }
                uploads::insert(tx, &row)?;
                Ok(())
            }
        })
        .await;
    if let Err(err) = inserted {
        remove_quietly(&part);
        return Err(err);
    }
    state.storage.disk.invalidate();
    Ok(Opened {
        status: status_of(&row)?,
        resumed: false,
    })
}

/// The owner's earlier session for this file and destination, if it can
/// continue. A session whose file has vanished is dropped instead.
async fn resume(
    state: &AppState,
    user_id: i64,
    dir: &str,
    request: &OpenRequest,
) -> AppResult<Option<Status>> {
    let (dir, name, fingerprint, size) = (
        dir.to_owned(),
        request.destination.name.clone(),
        request.fingerprint.clone(),
        request.size,
    );
    let found = state
        .db
        .read(move |conn| {
            uploads::find_resumable(
                conn,
                &ResumeKey {
                    owner_user_id: user_id,
                    dir: &dir,
                    name: &name,
                    fingerprint: &fingerprint,
                    size,
                },
            )
        })
        .await?;
    let Some(mut row) = found else {
        return Ok(None);
    };

    let id = row.id.clone();
    let part_exists =
        UploadId::parse(&id).is_some_and(|parsed| state.uploads.part_path(&parsed).is_file());
    if !part_exists {
        tracing::warn!("upload {id} lost its temp file; starting over");
        state.db.write(move |tx| uploads::delete(tx, &id)).await?;
        return Ok(None);
    }

    // Settings such as "create folders" or the mtime may differ this time;
    // the session keeps its own, which describe the same file.
    let now = clock::now_unix();
    state
        .db
        .write(move |tx| uploads::touch(tx, &id, now))
        .await?;
    row.updated_at = now;
    Ok(Some(status_of(&row)?))
}

/// Creates the session's temp file and reserves its full size on the disk,
/// so an upload cannot run out of space halfway.
fn create_part(path: &Path, size: u64) -> io::Result<()> {
    let file = std::fs::File::create_new(path)?;
    if let Err(err) = platform::preallocate(&file, size) {
        drop(file);
        remove_quietly(path);
        return Err(err);
    }
    Ok(())
}

// ---------------------------------------------------------------- status

/// The current state of one of the owner's sessions.
pub async fn status(state: &AppState, owner: Owner, id: &UploadId) -> AppResult<Status> {
    let row = find_owned(state, owner, id).await?;
    status_of(&row)
}

fn status_of(row: &UploadRow) -> AppResult<Status> {
    let plan = ChunkPlan::from_parts(row.size, row.chunk_size);
    let received_chunks = u64::from(row.received.count());
    let mut bytes_received = received_chunks * row.chunk_size;
    // The last chunk is usually shorter than the others.
    if let Some(last) = plan.total_chunks.checked_sub(1)
        && row.received.get(last)
    {
        bytes_received -= row.chunk_size - plan.chunk_len(last, row.size);
    }
    Ok(Status {
        id: row.id.clone(),
        path: destination_of(row)?.path()?,
        size: row.size,
        chunk_size: row.chunk_size,
        total_chunks: plan.total_chunks,
        received: row.received.ranges(),
        bytes_received,
        complete: row.received.is_complete(),
    })
}

// ---------------------------------------------------------------- chunks

/// What a request says about the chunk it sends.
#[derive(Debug, Clone, Copy)]
pub struct ChunkHeader {
    pub index: u32,
    /// The `Content-Length` header.
    pub content_length: Option<u64>,
    /// A CRC32C of the chunk, if the client computed one.
    pub checksum: Option<u32>,
}

/// Stores one chunk. The body must be exactly the chunk's length
/// (announced up front in `Content-Length`), and match `checksum` (a
/// CRC32C) when one is given.
///
/// A chunk that is already stored is accepted without reading the body,
/// so retrying after a lost response costs nothing.
pub async fn write_chunk<S, E>(
    state: &AppState,
    owner: Owner,
    id: &UploadId,
    header: ChunkHeader,
    body: S,
    still_allowed: impl Future<Output = AppResult<()>>,
) -> AppResult<()>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let ChunkHeader {
        index,
        content_length,
        checksum,
    } = header;
    let row = find_owned(state, owner, id).await?;
    let plan = ChunkPlan::from_parts(row.size, row.chunk_size);
    if index >= plan.total_chunks {
        return Err(AppError::BadRequest(format!(
            "This upload has chunks 0 to {}; there is no chunk {index}.",
            i64::from(plan.total_chunks) - 1
        )));
    }
    if row.received.get(index) {
        return Ok(());
    }
    let expected = plan.chunk_len(index, row.size);
    match content_length {
        Some(length) if length == expected => {}
        Some(length) => {
            return Err(AppError::BadRequest(format!(
                "Chunk {index} is {expected} bytes long, not {length}."
            )));
        }
        None => {
            return Err(AppError::BadRequest(
                "A chunk must be sent with a Content-Length header.".into(),
            ));
        }
    }

    let _slot = state
        .uploads
        .write_slot()
        .ok_or(AppError::TooManyRequests {
            retry_after: BUSY_RETRY,
        })?;
    let _fence = state.uploads.shared(id).await;
    // Completed or cancelled while this request waited for the fence?
    let id_text = id.to_string();
    if !state
        .db
        .read(move |conn| uploads::exists(conn, &id_text))
        .await?
    {
        return Err(gone());
    }

    let target = destination_of(&row)?.path()?;
    let part = state.uploads.part_path(id);
    writer::write_at(&part, plan.offset(index), expected, body, checksum)
        .await
        .map_err(|err| write_error(err, &target))?;
    still_allowed.await?;

    // Only now, with the data on the disk, is the chunk recorded.
    let id_text = id.to_string();
    let now = clock::now_unix();
    let recorded = state
        .db
        .write(move |tx| uploads::mark_received(tx, &id_text, index, now))
        .await?;
    recorded.map(drop).ok_or_else(gone)
}

// ---------------------------------------------------------------- finishing

/// Moves the finished file into place and ends the session.
///
/// If the name has been taken in the meantime, this fails with `409` and
/// the session stays, so nothing that was uploaded is lost.
pub async fn complete(
    state: &AppState,
    owner: Owner,
    id: &UploadId,
    still_allowed: impl Future<Output = AppResult<()>>,
) -> AppResult<Placed> {
    // Wait for chunks still being written, and keep new ones out.
    let _fence = state.uploads.exclusive(id).await;
    still_allowed.await?;
    let row = find_owned(state, owner, id).await?;
    let missing = row.received.len() - row.received.count();
    if missing > 0 {
        return Err(AppError::Conflict(format!(
            "The upload is not finished: {missing} chunk(s) are still missing."
        )));
    }

    let part = state.uploads.part_path(id);
    if !part.is_file() {
        tracing::warn!("upload {id} lost its temp file; removing the session");
        delete_row(state, id).await?;
        return Err(gone());
    }
    let destination = destination_of(&row)?;
    let storage = state.storage.clone();
    let (path, entry) = blocking(move || finish::place(&storage, &part, &destination)).await?;

    delete_row(state, id).await?;
    state.storage.disk.invalidate();
    Ok(Placed { path, entry })
}

/// Ends a session and frees its disk space.
pub async fn cancel(
    state: &AppState,
    owner: Owner,
    id: &UploadId,
    still_allowed: impl Future<Output = AppResult<()>>,
) -> AppResult<()> {
    let _fence = state.uploads.exclusive(id).await;
    still_allowed.await?;
    find_owned(state, owner, id).await?;
    delete_row(state, id).await?;
    remove_part(state, id).await;
    Ok(())
}

/// Uploads a small file in one request: no session, nothing to resume.
/// The body must be exactly `content_length` bytes, at most
/// [`WHOLE_UPLOAD_MAX`].
pub async fn upload_whole<S, E>(
    state: &AppState,
    destination: Destination,
    content_length: Option<u64>,
    body: S,
    still_allowed: impl Future<Output = AppResult<()>>,
) -> AppResult<Placed>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    check_mtime(destination.mtime)?;
    let length = content_length.ok_or_else(|| {
        AppError::BadRequest("The file must be sent with a Content-Length header.".into())
    })?;
    if length > WHOLE_UPLOAD_MAX {
        return Err(AppError::PayloadTooLarge(format!(
            "Files over {} MiB must be uploaded in chunks.",
            WHOLE_UPLOAD_MAX / (1024 * 1024)
        )));
    }
    check_size_limit(state, length).await?;

    let storage = state.storage.clone();
    let checked = destination.clone();
    blocking(move || finish::check(&storage, &checked)).await?;

    let _slot = state
        .uploads
        .write_slot()
        .ok_or(AppError::TooManyRequests {
            retry_after: BUSY_RETRY,
        })?;
    let temp = state.uploads.whole_path();
    let target = destination.path()?;
    let placed = async {
        writer::write_new(&temp, length, body)
            .await
            .map_err(|err| write_error(err, &target))?;
        still_allowed.await?;
        let storage = state.storage.clone();
        let temp = temp.clone();
        blocking(move || finish::place(&storage, &temp, &destination)).await
    }
    .await;
    // Gone after a successful rename; removed on any failure.
    remove_quietly(&temp);
    state.storage.disk.invalidate();
    let (path, entry) = placed?;
    Ok(Placed { path, entry })
}

// ---------------------------------------------------------------- janitor

/// Ends sessions untouched for longer than the `upload_stale_hours`
/// setting and frees their disk space. Sessions with a request in flight
/// are left for next time. Returns how many were removed.
pub async fn expire_stale(state: &AppState) -> anyhow::Result<usize> {
    let hours = state
        .db
        .read(|conn| settings::UPLOAD_STALE_HOURS.get(conn))
        .await?;
    let age = i64::try_from(hours.saturating_mul(3600)).unwrap_or(i64::MAX);
    let cutoff = clock::now_unix().saturating_sub(age);
    let stale = state
        .db
        .read(move |conn| uploads::stale(conn, cutoff))
        .await?;

    let mut removed = 0;
    for id in stale.iter().filter_map(|id| UploadId::parse(id)) {
        let Some(_fence) = state.uploads.try_exclusive(&id) else {
            continue;
        };
        // Resumed since the list was made? Then it is not stale any more.
        let id_text = id.to_string();
        let deleted = state
            .db
            .write(move |tx| uploads::delete_if_stale(tx, &id_text, cutoff))
            .await?;
        if deleted {
            remove_part(state, &id).await;
            removed += 1;
        }
    }
    if removed > 0 {
        state.storage.disk.invalidate();
    }
    Ok(removed)
}

/// Removes temp files that no session refers to: left behind by a crash,
/// or by sessions that ended while their file could not be removed (or
/// were deleted along with their account). Returns how many were removed.
pub async fn remove_orphans(state: &AppState) -> anyhow::Result<usize> {
    let dir = state.uploads.dir().to_owned();
    let candidates = tokio::task::spawn_blocking(move || orphan_candidates(&dir)).await??;

    let mut removed = 0;
    for candidate in candidates {
        let orphaned = match &candidate.id {
            // A chunked upload's file: orphaned if its session is gone.
            Some(id) => {
                let id = id.to_string();
                !state
                    .db
                    .read(move |conn| uploads::exists(conn, &id))
                    .await?
            }
            None => true,
        };
        if orphaned && tokio::fs::remove_file(&candidate.path).await.is_ok() {
            removed += 1;
        }
    }
    if removed > 0 {
        state.storage.disk.invalidate();
    }
    Ok(removed)
}

/// A temp file old enough to be an orphan.
struct Candidate {
    path: std::path::PathBuf,
    /// The session ID, for chunked uploads' files.
    id: Option<UploadId>,
}

fn orphan_candidates(dir: &Path) -> io::Result<Vec<Candidate>> {
    let now = SystemTime::now();
    let mut candidates = Vec::new();
    for item in std::fs::read_dir(dir)?.flatten() {
        let path = item.path();
        let (Some(stem), Some(extension)) = (
            path.file_stem().and_then(|s| s.to_str()),
            path.extension().and_then(|s| s.to_str()),
        ) else {
            continue;
        };
        let Some(id) = UploadId::parse(stem) else {
            continue;
        };
        let (min_age, id) = match extension {
            PART_EXTENSION => (ORPHAN_PART_AGE, Some(id)),
            WHOLE_EXTENSION => (ORPHAN_WHOLE_AGE, None),
            _ => continue,
        };
        let Ok(metadata) = item.metadata() else {
            continue;
        };
        let age = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .unwrap_or_default();
        if metadata.is_file() && age >= min_age {
            candidates.push(Candidate { path, id });
        }
    }
    Ok(candidates)
}

// ---------------------------------------------------------------- helpers

/// The session, if it exists and belongs to `owner`. Someone else's
/// session is reported as missing, so IDs cannot be probed.
async fn find_owned(state: &AppState, owner: Owner, id: &UploadId) -> AppResult<UploadRow> {
    let id = id.to_string();
    let row = state.db.read(move |conn| uploads::find(conn, &id)).await?;
    row.filter(|row| row.owner_user_id == owner.user_id())
        .ok_or_else(gone)
}

fn gone() -> AppError {
    AppError::NotFound("No such upload. It may have been completed, cancelled or expired.".into())
}

fn destination_of(row: &UploadRow) -> AppResult<Destination> {
    let dir = RelPath::parse(&row.dir).map_err(|err| {
        AppError::Internal(anyhow::anyhow!(
            "upload {} has an invalid folder: {err}",
            row.id
        ))
    })?;
    Ok(Destination {
        dir,
        name: row.name.clone(),
        create_folders: row.create_folders,
        mtime: row.mtime,
    })
}

async fn delete_row(state: &AppState, id: &UploadId) -> AppResult<()> {
    let id = id.to_string();
    state.db.write(move |tx| uploads::delete(tx, &id)).await?;
    Ok(())
}

/// Removes a session's temp file. A failure is only logged: the orphan
/// sweep tries again later.
async fn remove_part(state: &AppState, id: &UploadId) {
    let part = state.uploads.part_path(id);
    match tokio::fs::remove_file(&part).await {
        Ok(()) => state.storage.disk.invalidate(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => tracing::warn!("cannot remove {}: {err}", part.display()),
    }
}

fn remove_quietly(path: &Path) {
    if let Err(err) = std::fs::remove_file(path)
        && err.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!("cannot remove {}: {err}", path.display());
    }
}

fn write_error(err: WriteError, target: &RelPath) -> AppError {
    match err {
        WriteError::Io(source) => FsError::from_io(source, target).into(),
        other => AppError::BadRequest(other.to_string()),
    }
}

/// Refuses files larger than the admin's upload limit (if one is set).
async fn check_size_limit(state: &AppState, size: u64) -> AppResult<()> {
    let limit = state
        .db
        .read(|conn| settings::UPLOAD_MAX_SIZE.get(conn))
        .await?;
    if limit > 0 && size > limit {
        return Err(AppError::PayloadTooLarge(format!(
            "Files may be at most {} large.",
            human_size(limit)
        )));
    }
    Ok(())
}

/// `1.5 GiB`-style sizes for messages.
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value.fract() == 0.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn check_fingerprint(fingerprint: &str) -> AppResult<()> {
    if fingerprint.is_empty() || fingerprint.len() > MAX_FINGERPRINT_LEN {
        return Err(AppError::BadRequest(format!(
            "The fingerprint must be 1 to {MAX_FINGERPRINT_LEN} bytes long."
        )));
    }
    Ok(())
}

fn check_mtime(mtime: Option<i64>) -> AppResult<()> {
    if mtime.is_some_and(|mtime| !(0..=MAX_MTIME).contains(&mtime)) {
        return Err(AppError::BadRequest(
            "The modification time is out of range.".into(),
        ));
    }
    Ok(())
}

/// Runs blocking file work on Tokio's blocking pool.
async fn blocking<T, F>(work: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, FsError> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result.map_err(AppError::from),
        Err(join) => Err(AppError::Internal(
            anyhow::Error::new(join).context("a file operation crashed"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_received_accounts_for_the_short_last_chunk() {
        let mut received = Bitmap::new(3);
        let mut row = UploadRow {
            id: "0".repeat(32),
            owner_user_id: None,
            dir: "Photos".into(),
            name: "a.jpg".into(),
            create_folders: false,
            size: 25,
            mtime: None,
            fingerprint: "fp".into(),
            chunk_size: 10,
            received: received.clone(),
            created_at: 0,
            updated_at: 0,
        };
        assert_eq!(status_of(&row).unwrap().bytes_received, 0);
        received.set(2);
        row.received = received.clone();
        assert_eq!(status_of(&row).unwrap().bytes_received, 5);
        received.set(0);
        received.set(1);
        row.received = received;
        let status = status_of(&row).unwrap();
        assert_eq!((status.bytes_received, status.complete), (25, true));
        assert_eq!(status.path, RelPath::parse("Photos/a.jpg").unwrap());
    }

    #[test]
    fn out_of_range_client_values_are_rejected() {
        assert!(check_fingerprint("").is_err());
        assert!(check_fingerprint(&"x".repeat(257)).is_err());
        check_fingerprint("a.jpg|25|1700000000").unwrap();
        check_mtime(None).unwrap();
        check_mtime(Some(0)).unwrap();
        assert!(check_mtime(Some(-1)).is_err());
        assert!(check_mtime(Some(MAX_MTIME + 1)).is_err());
    }

    #[test]
    fn sizes_are_formatted_for_messages() {
        assert_eq!(human_size(500), "500 bytes");
        assert_eq!(human_size(2048), "2 KiB");
        assert_eq!(human_size(1536 * 1024 * 1024), "1.5 GiB");
    }
}
