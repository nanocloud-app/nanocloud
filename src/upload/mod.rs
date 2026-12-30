//! The upload engine: chunked, resumable, and never overwriting.
//!
//! # How an upload works
//!
//! 1. The client opens a session (`POST /api/v1/uploads`) naming the
//!    destination, size and a fingerprint of the file. The server answers
//!    with a **random** ID, the chunk size, and which chunks it already has.
//!    The same account offering the same file for the same place again
//!    gets the existing session back, from any device: that is resuming.
//! 2. The client sends chunks (`PUT …/chunks/{n}`) in any order, several at
//!    once. Each is written straight to its place in one pre-allocated
//!    file, `<storage>/.nanocloud/uploads/<id>.part`, and synced; then its
//!    bit is set in the session's bitmap in SQLite.
//! 3. When every bit is set, the client completes the upload: the file is
//!    synced and renamed into place without overwriting anything.
//!
//! The temp folder sits inside the storage, on the same filesystem, so the
//! final rename is instant and there is no merge step and no second copy
//! (fixing v3 defects #1, #5 and #6). IDs are 128 random bits, and sessions
//! belong to an account (fixing #3). The rename refuses to replace an
//! existing file (fixing #7), and stale sessions are cleaned up by the
//! janitor (fixing #8).
//!
//! Small files skip the session: they are sent whole in one request
//! ([`session::upload_whole`]).
//!
//! Modules: [`session`] (the steps above), [`writer`] (body → disk),
//! [`finish`] (moving a finished file into place), [`bitmap`].

pub mod bitmap;
pub mod finish;
pub mod session;
pub mod writer;

use std::{
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use tokio::sync::{
    OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock, Semaphore, SemaphorePermit,
};

/// Chunk size used when the client does not ask for one.
pub const DEFAULT_CHUNK_SIZE: u64 = 8 * 1024 * 1024;
/// Smallest chunk size accepted (smaller requests are raised to this).
pub const MIN_CHUNK_SIZE: u64 = 64 * 1024;
/// Largest chunk size accepted: one chunk is one request, and a failed
/// request is sent again whole.
pub const MAX_CHUNK_SIZE: u64 = 64 * 1024 * 1024;
/// Most chunks per upload, which keeps the bitmap small (128 KB). Big files
/// get bigger chunks to stay within it: 8 TiB at 8 MiB per chunk.
pub const MAX_CHUNKS: u64 = 1 << 20;
/// Largest file accepted in a single request; anything bigger is sent in
/// chunks.
pub const WHOLE_UPLOAD_MAX: u64 = 8 * 1024 * 1024;
/// Unfinished uploads one account (or all public visitors together) may
/// have at a time. Each one reserves its full size on the disk.
pub const MAX_OPEN_PER_OWNER: u32 = 100;
/// Request bodies (chunks and whole files) being written at the same time,
/// across all clients. Each costs one 64 KiB buffer; more requests are
/// told to retry shortly (`429`).
pub const MAX_PARALLEL_WRITES: usize = 16;

/// The random ID of an upload session: 32 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UploadId(String);

impl UploadId {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("the operating system's random number generator failed");
        Self(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    /// Accepts only well-formed IDs, so an ID can safely become a file name.
    pub fn parse(text: &str) -> Option<Self> {
        let valid = text.len() == 32
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        valid.then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UploadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a file of `size` bytes is cut into chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkPlan {
    pub chunk_size: u64,
    pub total_chunks: u32,
}

impl ChunkPlan {
    /// The plan for `size` bytes, using the client's preferred chunk size
    /// where possible. `None` if the file is too large to upload at all.
    pub fn new(size: u64, requested: Option<u64>) -> Option<Self> {
        let mut chunk_size = requested
            .unwrap_or(DEFAULT_CHUNK_SIZE)
            .clamp(MIN_CHUNK_SIZE, MAX_CHUNK_SIZE);
        // Too many chunks: grow them (in whole MiB) until they fit.
        if size.div_ceil(chunk_size) > MAX_CHUNKS {
            const MIB: u64 = 1024 * 1024;
            chunk_size = size.div_ceil(MAX_CHUNKS).div_ceil(MIB) * MIB;
            if chunk_size > MAX_CHUNK_SIZE {
                return None;
            }
        }
        Some(Self::from_parts(size, chunk_size))
    }

    /// The plan of an existing session.
    pub fn from_parts(size: u64, chunk_size: u64) -> Self {
        Self {
            chunk_size,
            total_chunks: u32::try_from(size.div_ceil(chunk_size))
                .expect("chunk counts are limited to MAX_CHUNKS"),
        }
    }

    /// Where chunk `index` starts in the file.
    pub fn offset(&self, index: u32) -> u64 {
        u64::from(index) * self.chunk_size
    }

    /// The exact length of chunk `index` (the last one may be shorter).
    pub fn chunk_len(&self, index: u32, size: u64) -> u64 {
        size.saturating_sub(self.offset(index)).min(self.chunk_size)
    }
}

/// Shared state of the upload engine, one per server.
#[derive(Debug)]
pub struct Uploads {
    /// `<storage>/.nanocloud/uploads`
    dir: PathBuf,
    fences: Fences,
    writes: Semaphore,
}

impl Uploads {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            fences: Fences::default(),
            writes: Semaphore::new(MAX_PARALLEL_WRITES),
        }
    }

    /// The folder holding uploads in progress.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The temp file of a chunked upload.
    pub fn part_path(&self, id: &UploadId) -> PathBuf {
        self.dir.join(format!("{id}.{PART_EXTENSION}"))
    }

    /// A fresh temp file name for a whole-file upload.
    pub fn whole_path(&self) -> PathBuf {
        self.dir
            .join(format!("{}.{WHOLE_EXTENSION}", UploadId::generate()))
    }

    /// A slot for writing one request body, or `None` if all are busy.
    pub fn write_slot(&self) -> Option<SemaphorePermit<'_>> {
        self.writes.try_acquire().ok()
    }

    /// Held while a chunk is written: any number at once.
    pub async fn shared(&self, id: &UploadId) -> Fence<'_> {
        let lock = self.fences.lock_for(id);
        let guard = Guard::Shared(Arc::clone(&lock).read_owned().await);
        self.fences.fence(id, lock, guard)
    }

    /// Held while an upload is completed or cancelled: waits until no chunk
    /// is being written, and keeps new ones out until it is done. Without
    /// this, a late chunk could land in a file that was already moved into
    /// place.
    pub async fn exclusive(&self, id: &UploadId) -> Fence<'_> {
        let lock = self.fences.lock_for(id);
        let guard = Guard::Exclusive(Arc::clone(&lock).write_owned().await);
        self.fences.fence(id, lock, guard)
    }

    /// Like [`Self::exclusive`], but gives up at once if the upload is busy
    /// (the janitor skips it until next time).
    pub fn try_exclusive(&self, id: &UploadId) -> Option<Fence<'_>> {
        let lock = self.fences.lock_for(id);
        let guard = Guard::Exclusive(Arc::clone(&lock).try_write_owned().ok()?);
        Some(self.fences.fence(id, lock, guard))
    }
}

/// File extension of chunked uploads' temp files.
pub const PART_EXTENSION: &str = "part";
/// File extension of whole-file uploads' temp files.
pub const WHOLE_EXTENSION: &str = "tmp";

/// One reader-writer lock per upload that is currently being worked on.
/// Locks are created on demand and dropped when nobody holds them, so the
/// map only ever holds uploads with requests in flight.
#[derive(Debug, Default)]
struct Fences {
    locks: Mutex<HashMap<UploadId, Arc<RwLock<()>>>>,
}

impl Fences {
    fn lock_for(&self, id: &UploadId) -> Arc<RwLock<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(locks.entry(id.clone()).or_default())
    }

    fn fence(&self, id: &UploadId, lock: Arc<RwLock<()>>, guard: Guard) -> Fence<'_> {
        Fence {
            fences: self,
            id: id.clone(),
            lock,
            guard: Some(guard),
        }
    }
}

#[derive(Debug)]
enum Guard {
    Shared(#[allow(dead_code)] OwnedRwLockReadGuard<()>),
    Exclusive(#[allow(dead_code)] OwnedRwLockWriteGuard<()>),
}

/// Proof of holding an upload's lock; released when dropped.
#[derive(Debug)]
pub struct Fence<'a> {
    fences: &'a Fences,
    id: UploadId,
    lock: Arc<RwLock<()>>,
    guard: Option<Guard>,
}

impl Drop for Fence<'_> {
    fn drop(&mut self) {
        // Release first; then, if only the map and this fence still know
        // the lock, nobody is using or waiting for it, so forget it. Taking
        // a lock happens under the map's mutex, so this cannot race.
        self.guard.take();
        let mut locks = self.fences.locks.lock().unwrap_or_else(|e| e.into_inner());
        if Arc::strong_count(&self.lock) == 2 {
            locks.remove(&self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn upload_ids_are_random_and_strictly_parsed() {
        let a = UploadId::generate();
        assert_ne!(a, UploadId::generate());
        assert_eq!(UploadId::parse(a.as_str()), Some(a));
        for bad in ["", "../../etc/passwd", &"A".repeat(32), &"0".repeat(31)] {
            assert_eq!(UploadId::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn chunk_size_and_count_follow_the_file_size() {
        const MIB: u64 = 1024 * 1024;
        let plan = ChunkPlan::new(20 * MIB + 1, None).unwrap();
        assert_eq!((plan.chunk_size, plan.total_chunks), (8 * MIB, 3));
        assert_eq!(plan.offset(2), 16 * MIB);
        assert_eq!(plan.chunk_len(0, 20 * MIB + 1), 8 * MIB);
        assert_eq!(plan.chunk_len(2, 20 * MIB + 1), 4 * MIB + 1);

        // Requests outside the limits are brought within them.
        assert_eq!(
            ChunkPlan::new(MIB, Some(1)).unwrap().chunk_size,
            MIN_CHUNK_SIZE
        );
        assert_eq!(
            ChunkPlan::new(MIB, Some(u64::MAX)).unwrap().chunk_size,
            MAX_CHUNK_SIZE
        );

        // An empty file has no chunks at all.
        assert_eq!(ChunkPlan::new(0, None).unwrap().total_chunks, 0);

        // Huge files get bigger chunks, up to the limit.
        let huge = ChunkPlan::new(16 * 1024 * 1024 * MIB, None).unwrap();
        assert_eq!(huge.chunk_size, 16 * MIB);
        assert!(u64::from(huge.total_chunks) <= MAX_CHUNKS);
        assert_eq!(ChunkPlan::new(u64::MAX, None), None);
    }

    #[tokio::test]
    async fn exclusive_lock_waits_for_writers_and_unused_locks_are_dropped() {
        let uploads = Arc::new(Uploads::new(PathBuf::new()));
        let id = UploadId::generate();
        let writer = uploads.shared(&id).await;
        let _other_writer = uploads.shared(&id).await;
        assert!(uploads.try_exclusive(&id).is_none());
        drop(writer);
        assert!(uploads.try_exclusive(&id).is_none());
        drop(_other_writer);

        let finisher = uploads.exclusive(&id).await;
        // While completing, new chunks wait.
        let waiting = {
            let uploads = Arc::clone(&uploads);
            let id = id.clone();
            tokio::spawn(async move {
                let _fence = uploads.shared(&id).await;
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiting.is_finished());
        drop(finisher);
        waiting.await.unwrap();
        assert!(uploads.fences.locks.lock().unwrap().is_empty());
    }
}
