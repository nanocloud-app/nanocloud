//! Operating-system specific file operations, each with a portable
//! fallback: no-overwrite rename, rename of a file in use, space
//! reservation, folder fsync.

use std::{
    fs::{self, File},
    io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

/// How long [`rename_when_free`] waits for a file to be closed.
const RENAME_WAIT: Duration = Duration::from_secs(10);
const RENAME_RETRY: Duration = Duration::from_millis(20);

/// Renames `from` to `to`, failing with [`io::ErrorKind::AlreadyExists`]
/// instead of replacing an existing `to`.
///
/// `std::fs::rename` silently overwrites files, so two clients could
/// destroy each other's work. Where the OS can do it atomically we let it:
///
/// * Linux: `renameat2(RENAME_NOREPLACE)`
/// * macOS: `renamex_np(RENAME_EXCL)`
///
/// Elsewhere, or when the filesystem does not support it (some network and
/// FAT filesystems), files are hard-linked then unlinked (atomic too), and
/// folders are checked and then renamed (a tiny race, only on those
/// systems).
///
/// Changing only the letter case of a name (`a.txt` → `A.txt`) works on
/// case-insensitive filesystems too, where `to` "already exists" because it
/// is the same item as `from`.
pub fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    match native_rename_noreplace(from, to) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists && is_same_item(from, to) => {
            fs::rename(from, to)
        }
        Err(err) if is_unsupported(&err) => fallback_rename_noreplace(from, to),
        Err(err) => Err(err),
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn native_rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn native_rename_noreplace(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// [`fs::rename`], waiting while another process has `from` open.
///
/// Windows refuses to rename a file that is open without delete sharing, as
/// SQLite opens its files, and as virus scanners may. Elsewhere open files
/// can be renamed, so this is a plain rename.
pub fn rename_when_free(from: &Path, to: &Path) -> io::Result<()> {
    let deadline = Instant::now() + RENAME_WAIT;
    let mut waiting = false;
    loop {
        match fs::rename(from, to) {
            Err(err) if is_in_use(&err) && Instant::now() < deadline => {
                if !waiting {
                    tracing::debug!("{} is in use, waiting: {err}", from.display());
                    waiting = true;
                }
                thread::sleep(RENAME_RETRY);
            }
            result => return result,
        }
    }
}

/// Reserves disk space for a file of `len` bytes and sets its length.
///
/// Reserving up front means a large upload fails at once when the disk is
/// too small, instead of after hours, and the file is laid out in one
/// piece. On filesystems that cannot reserve space (FAT, some network
/// shares) the file just gets its length, as a sparse file; the caller has
/// checked the free space beforehand.
pub fn preallocate(file: &File, len: u64) -> io::Result<()> {
    if len == 0 {
        return Ok(());
    }
    match fs4::FileExt::allocate(file, len) {
        Ok(()) => {}
        Err(err) if is_unsupported(&err) => {}
        Err(err) => return Err(err),
    }
    // `allocate` already extends the file where it works; this covers the
    // fallback and is a no-op otherwise.
    if file.metadata()?.len() < len {
        file.set_len(len)?;
    }
    Ok(())
}

/// Makes a folder's entries durable: after a rename into `dir`, the new
/// name survives a power cut once this returns.
///
/// Needed on Unix, where fsyncing a file does not persist its directory
/// entry. Windows offers no way to sync a folder (NTFS journals metadata
/// itself), so there it does nothing.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Errors Windows gives for a file that another process has open.
fn is_in_use(err: &io::Error) -> bool {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
    cfg!(windows) && matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

/// Errors meaning "this OS or filesystem can't do that", as opposed to a
/// real failure.
fn is_unsupported(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    // EINVAL (flag not supported by the filesystem), ENOSYS (old kernel),
    // EOPNOTSUPP (no space reservation on this filesystem).
    #[cfg(unix)]
    {
        use rustix::io::Errno;
        let code = err.raw_os_error();
        if [Errno::INVAL, Errno::NOSYS, Errno::OPNOTSUPP]
            .iter()
            .any(|errno| code == Some(errno.raw_os_error()))
        {
            return true;
        }
    }
    false
}

fn fallback_rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(from)?;
    if metadata.is_file() {
        match fs::hard_link(from, to) {
            Ok(()) => return fs::remove_file(from),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && is_same_item(from, to) => {
                return fs::rename(from, to);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => return Err(err),
            // Hard links unsupported here (e.g. FAT): use the check below.
            Err(_) => {}
        }
    }
    if fs::symlink_metadata(to).is_ok() && !is_same_item(from, to) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Whether two paths name the very same item (same file on disk).
fn is_same_item(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(windows)]
    {
        match (windows_file_identity(a), windows_file_identity(b)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        // Without inode numbers: same folder, names equal ignoring case.
        let same_name = match (a.file_name(), b.file_name()) {
            (Some(x), Some(y)) => {
                x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase()
            }
            _ => false,
        };
        same_name && a.parent() == b.parent()
    }
}

#[cfg(windows)]
fn windows_file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;

    let info = winapi_util::file::information(&file).ok()?;
    let file_index = info.file_index();
    (file_index != 0).then_some((info.volume_serial_number(), file_index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_never_overwrites_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();

        let err = rename_noreplace(&a, &b).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");

        let c = dir.path().join("c");
        rename_noreplace(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(&c).unwrap(), "a");
    }

    #[test]
    fn rename_can_change_only_the_letter_case() {
        let dir = tempfile::tempdir().unwrap();
        let lowercase = dir.path().join("a");
        let uppercase = dir.path().join("A");
        fs::write(&lowercase, "contents").unwrap();

        rename_noreplace(&lowercase, &uppercase).unwrap();

        assert_eq!(fs::read_to_string(&uppercase).unwrap(), "contents");
        let entries = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].to_str(), Some("A"));
    }

    #[test]
    fn hard_links_are_recognized_as_the_same_item() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original");
        let link = dir.path().join("link");
        fs::write(&original, "contents").unwrap();
        fs::hard_link(&original, &link).unwrap();

        assert!(is_same_item(&original, &link));
    }

    #[cfg(unix)]
    #[test]
    fn fallback_allows_renaming_to_the_same_item() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original");
        let link = dir.path().join("link");
        fs::write(&original, "contents").unwrap();
        fs::hard_link(&original, &link).unwrap();

        fallback_rename_noreplace(&original, &link).unwrap();
    }

    #[test]
    fn rename_never_overwrites_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::create_dir(&a).unwrap();
        fs::write(a.join("inner"), "x").unwrap();
        fs::create_dir(&b).unwrap();
        assert_eq!(
            rename_noreplace(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        rename_noreplace(&a, &dir.path().join("c")).unwrap();
        assert!(dir.path().join("c/inner").exists());
    }

    #[test]
    fn fallback_rename_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        assert_eq!(
            fallback_rename_noreplace(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        fallback_rename_noreplace(&a, &dir.path().join("c")).unwrap();
        assert!(!a.exists());
    }

    #[test]
    fn preallocating_sets_the_file_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.part");
        let file = File::create(&path).unwrap();
        preallocate(&file, 1 << 20).unwrap();
        assert_eq!(file.metadata().unwrap().len(), 1 << 20);
        // Again (a resumed upload): nothing changes.
        preallocate(&file, 1 << 20).unwrap();
        assert_eq!(file.metadata().unwrap().len(), 1 << 20);
        preallocate(&file, 0).unwrap();
        sync_dir(dir.path()).unwrap();
    }

    #[test]
    fn renaming_a_missing_file_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let err = rename_noreplace(&dir.path().join("nope"), &dir.path().join("x")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }
}
