//! Operating-system specific file operations, each with a portable
//! fallback.

use std::{fs, io, path::Path};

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

/// Errors meaning "this OS or filesystem can't do that", as opposed to a
/// real failure.
fn is_unsupported(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    // EINVAL (flag not supported by the filesystem), ENOSYS (old kernel).
    #[cfg(unix)]
    {
        let code = err.raw_os_error();
        if code == Some(rustix::io::Errno::INVAL.raw_os_error())
            || code == Some(rustix::io::Errno::NOSYS.raw_os_error())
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
    #[cfg(not(unix))]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_overwrites() {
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
    fn folders_too() {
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
    fn fallback_never_overwrites_either() {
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
    fn missing_source() {
        let dir = tempfile::tempdir().unwrap();
        let err = rename_noreplace(&dir.path().join("nope"), &dir.path().join("x")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }
}
