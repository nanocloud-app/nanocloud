//! Writing a request body into a file at a given position.
//!
//! The body is never held in memory: it arrives in network-sized pieces,
//! which pass through one 64 KiB buffer into the file. The writer insists
//! on the exact length it was told to expect (fixing v3 defect #4, which
//! only counted chunk files), and checks a CRC32C when the client sent
//! one. Once [`write_at`] returns `Ok`, the data is on the disk (`fsync`),
//! so a chunk recorded as received survives a power cut.

use std::{io, io::SeekFrom, path::Path, time::Duration};

use axum::body::Bytes;
use futures_util::{Stream, StreamExt};
use tokio::{
    fs::OpenOptions,
    io::{AsyncSeekExt, AsyncWriteExt, BufWriter},
};

/// Size of the buffer between the network and the file.
const WRITE_BUFFER: usize = 64 * 1024;

/// A body that sends nothing for this long is abandoned, so a vanished
/// client cannot hold an upload slot (or block completing the upload)
/// forever.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Why a body could not be written.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    /// More or fewer bytes than expected.
    #[error("Expected {expected} bytes, but received {received}.")]
    WrongLength { expected: u64, received: u64 },

    /// The data arrived damaged (or the client computed it differently).
    #[error("The data does not match its checksum; it was damaged on the way.")]
    ChecksumMismatch,

    /// The client stopped sending: disconnected, or idle too long.
    #[error("The upload was interrupted.")]
    Interrupted,

    /// Writing to the disk failed.
    #[error("cannot write the upload: {0}")]
    Io(#[from] io::Error),
}

/// Writes exactly `expected` bytes from `body` into the existing file at
/// `path`, starting at `offset`, and syncs them to the disk.
///
/// With `checksum`, the CRC32C (Castagnoli) of the bytes must match it.
/// On any error the region may hold partial data; the caller simply does
/// not record the chunk, so it is sent again.
pub async fn write_at<S, E>(
    path: &Path,
    offset: u64,
    expected: u64,
    body: S,
    checksum: Option<u32>,
) -> Result<(), WriteError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let mut file = OpenOptions::new().write(true).open(path).await?;
    file.seek(SeekFrom::Start(offset)).await?;
    let mut out = BufWriter::with_capacity(WRITE_BUFFER, file);

    let crc = copy_exact(body, &mut out, expected).await?;
    if checksum.is_some_and(|sent| sent != crc) {
        return Err(WriteError::ChecksumMismatch);
    }
    out.flush().await?;
    out.into_inner().sync_data().await?;
    Ok(())
}

/// Writes `body` into a new file at `path` (which must not exist), then
/// syncs it. For uploads sent in one request. The file is left in place on
/// error; the caller removes it.
pub async fn write_new<S, E>(path: &Path, expected: u64, body: S) -> Result<(), WriteError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    let mut out = BufWriter::with_capacity(WRITE_BUFFER, file);
    copy_exact(body, &mut out, expected).await?;
    out.flush().await?;
    out.into_inner().sync_all().await?;
    Ok(())
}

/// Copies the body into `out`, refusing to go past `expected` bytes or to
/// stop short of it. Returns the CRC32C of what was copied.
async fn copy_exact<S, E, W>(mut body: S, out: &mut W, expected: u64) -> Result<u32, WriteError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let mut received: u64 = 0;
    let mut crc = 0;
    loop {
        let piece = match tokio::time::timeout(IDLE_TIMEOUT, body.next()).await {
            Ok(Some(Ok(piece))) => piece,
            Ok(None) => break,
            Ok(Some(Err(_))) | Err(_) => return Err(WriteError::Interrupted),
        };
        received += piece.len() as u64;
        if received > expected {
            // Stop at once: no reason to accept the rest of an oversized body.
            return Err(WriteError::WrongLength { expected, received });
        }
        crc = crc32c::crc32c_append(crc, &piece);
        out.write_all(&piece).await?;
    }
    if received != expected {
        return Err(WriteError::WrongLength { expected, received });
    }
    Ok(crc)
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use futures_util::stream;

    use super::*;

    fn body(pieces: &[&'static [u8]]) -> impl Stream<Item = Result<Bytes, Infallible>> + Unpin {
        stream::iter(
            pieces
                .iter()
                .map(|piece| Ok(Bytes::from_static(piece)))
                .collect::<Vec<_>>(),
        )
    }

    fn part_file(len: u64) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.part");
        std::fs::File::create(&path).unwrap().set_len(len).unwrap();
        (dir, path)
    }

    #[tokio::test]
    async fn chunks_can_be_written_in_any_order() {
        let (_dir, path) = part_file(10);
        write_at(&path, 5, 5, body(&[b"fgh", b"ij"]), None)
            .await
            .unwrap();
        write_at(&path, 0, 5, body(&[b"abcde"]), None)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abcdefghij");
    }

    #[tokio::test]
    async fn a_chunk_of_the_wrong_length_is_rejected() {
        let (_dir, path) = part_file(10);
        assert!(matches!(
            write_at(&path, 0, 5, body(&[b"abc"]), None).await,
            Err(WriteError::WrongLength {
                expected: 5,
                received: 3
            })
        ));
        assert!(matches!(
            write_at(&path, 0, 5, body(&[b"abc", b"def"]), None).await,
            Err(WriteError::WrongLength { expected: 5, .. })
        ));
    }

    #[tokio::test]
    async fn checksums_are_verified_when_given() {
        let (_dir, path) = part_file(9);
        // CRC32C("123456789") is the standard check value.
        let check = 0xE306_9283;
        write_at(&path, 0, 9, body(&[b"1234", b"56789"]), Some(check))
            .await
            .unwrap();
        assert!(matches!(
            write_at(&path, 0, 9, body(&[b"123456780"]), Some(check)).await,
            Err(WriteError::ChecksumMismatch)
        ));
    }

    #[tokio::test]
    async fn a_broken_request_body_is_reported_as_interrupted() {
        let (_dir, path) = part_file(4);
        let broken = stream::iter(vec![Ok(Bytes::from_static(b"ab")), Err(())]);
        assert!(matches!(
            write_at(&path, 0, 4, broken, None).await,
            Err(WriteError::Interrupted)
        ));
    }

    #[tokio::test]
    async fn new_files_are_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.tmp");
        write_new(&path, 3, body(&[b"abc"])).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        let err = write_new(&path, 3, body(&[b"xyz"])).await.unwrap_err();
        assert!(matches!(err, WriteError::Io(e) if e.kind() == io::ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
    }
}
