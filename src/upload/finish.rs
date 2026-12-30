//! Putting a finished upload in its place (blocking file work).
//!
//! The temp file is synced, given the client's modification time and the
//! configured mode (see [`crate::fs::modes`]), and renamed to its destination with [`platform::rename_noreplace`]: if
//! something with that name appeared in the meantime (another upload, a
//! file copied in over SMB), the rename fails and nothing is overwritten.
//! The folder is synced as well, so the new name survives a power cut.

use std::{
    fs::{self, File},
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

use crate::fs::{
    FsError, RelPath, Storage,
    ops::{self, Entry, Kind},
    platform, sanitize,
};

/// Where an upload goes. Validated by the caller (visible path, allowed
/// name); [`check`] and [`place`] check it against the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// The folder.
    pub dir: RelPath,
    pub name: String,
    /// Create `dir` (and its missing parents) if needed. Folder uploads
    /// use this to recreate the folder structure.
    pub create_folders: bool,
    /// Modification time for the finished file, Unix seconds.
    pub mtime: Option<i64>,
}

impl Destination {
    /// The path of the finished file.
    pub fn path(&self) -> Result<RelPath, FsError> {
        self.dir.join(&self.name)
    }
}

/// Checks, before any data is sent, that the upload can succeed: the
/// folder exists (or may be created) and the name is free. The final
/// rename checks again; this only spares the client a pointless upload.
pub fn check(storage: &Storage, destination: &Destination) -> Result<(), FsError> {
    let mut folder = RelPath::root();
    for segment in destination.dir.segments() {
        folder = folder.join(segment)?;
        match storage.existing_dir(&folder) {
            Ok(_) => {}
            Err(FsError::NotFound) if destination.create_folders => {
                // This folder and everything below it will be created.
                return destination
                    .dir
                    .segments()
                    .skip(folder.segments().count() - 1)
                    .try_for_each(|name| sanitize::check_new_name(name).map_err(FsError::from));
            }
            Err(err) => return Err(err),
        }
    }
    let target = destination.path()?;
    let absolute = storage.entry(&target)?;
    if fs::symlink_metadata(&absolute).is_ok() {
        return Err(FsError::AlreadyExists(destination.name.clone()));
    }
    Ok(())
}

/// Moves the complete temp file at `temp` to `destination` and returns the
/// new file's path and listing entry.
pub fn place(
    storage: &Storage,
    temp: &Path,
    destination: &Destination,
) -> Result<(RelPath, Entry), FsError> {
    let folder = ensure_folder(storage, &destination.dir, destination.create_folders)?;
    let target = destination.path()?;
    let to = storage.entry(&target)?;

    let file = File::options()
        .write(true)
        .open(temp)
        .map_err(|err| FsError::from_io(err, &target))?;
    if let Some(mtime) = destination.mtime.and_then(|secs| u64::try_from(secs).ok()) {
        // Cosmetic: a filesystem that cannot store it is no reason to fail.
        if let Err(err) = file.set_modified(UNIX_EPOCH + Duration::from_secs(mtime)) {
            tracing::debug!("cannot set the modification time of {target}: {err}");
        }
    }
    // Before the rename, so the file never appears with another mode.
    storage.modes().apply_to_file(&file, temp);
    file.sync_all()
        .map_err(|err| FsError::from_io(err, &target))?;
    drop(file);

    platform::rename_noreplace(temp, &to).map_err(|err| FsError::from_io(err, &target))?;
    if let Err(err) = platform::sync_dir(&folder) {
        tracing::warn!("cannot sync folder {}: {err}", folder.display());
    }

    let metadata = fs::metadata(&to).map_err(|err| FsError::from_io(err, &target))?;
    let entry = ops::entry(destination.name.clone(), Kind::File, &metadata, None);
    Ok((target, entry))
}

/// The absolute path of folder `dir`, creating it and any missing parents
/// first when `create` is set.
///
/// Each folder is created on its own, through [`Storage::entry`], so a
/// symlink planted along the way cannot redirect the upload outside the
/// storage. A folder created at the same moment by another upload (same
/// folder upload, parallel files) is fine.
fn ensure_folder(
    storage: &Storage,
    dir: &RelPath,
    create: bool,
) -> Result<std::path::PathBuf, FsError> {
    if !create {
        return storage.existing_dir(dir);
    }
    let mut folder = RelPath::root();
    let mut absolute = storage.existing_dir(&folder)?;
    for segment in dir.segments() {
        folder = folder.join(segment)?;
        match storage.existing_dir(&folder) {
            Ok(existing) => absolute = existing,
            Err(FsError::NotFound) => {
                sanitize::check_new_name(segment)?;
                let parent = absolute;
                let new = storage.entry(&folder)?;
                match fs::create_dir(&new) {
                    Ok(()) => {
                        storage.modes().apply_to_dir(&new);
                        if let Err(err) = platform::sync_dir(&parent) {
                            tracing::warn!("cannot sync folder {}: {err}", parent.display());
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(err) => return Err(FsError::from_io(err, &folder)),
                }
                // Resolve again: whatever is there now must be a folder
                // inside the storage.
                absolute = storage.existing_dir(&folder)?;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(absolute)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(text: &str) -> RelPath {
        RelPath::parse(text).unwrap()
    }

    fn fixture() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("Photos")).unwrap();
        fs::create_dir_all(dir.path().join(".nanocloud/uploads")).unwrap();
        fs::write(dir.path().join("Photos/taken.jpg"), "old").unwrap();
        fs::write(dir.path().join("file"), "").unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        (dir, storage)
    }

    fn destination(dir: &str, name: &str, create_folders: bool) -> Destination {
        Destination {
            dir: rel(dir),
            name: name.into(),
            create_folders,
            mtime: Some(1_000_000_000),
        }
    }

    fn temp(storage: &Storage, content: &str) -> std::path::PathBuf {
        let path = storage.root().join(".nanocloud/uploads/x.part");
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn destination_is_checked_before_uploading() {
        let (_dir, storage) = fixture();
        check(&storage, &destination("Photos", "new.jpg", false)).unwrap();
        assert!(matches!(
            check(&storage, &destination("Photos", "taken.jpg", false)),
            Err(FsError::AlreadyExists(_))
        ));
        assert!(matches!(
            check(&storage, &destination("Trip/Day 1", "a.jpg", false)),
            Err(FsError::NotFound)
        ));
        check(&storage, &destination("Trip/Day 1", "a.jpg", true)).unwrap();
        check(&storage, &destination("Photos/Trip", "a.jpg", true)).unwrap();
        // A folder that would be created must have an acceptable name.
        assert!(matches!(
            check(&storage, &destination("Photos/trailing.", "a.jpg", true)),
            Err(FsError::InvalidName(_))
        ));
        // A file in the way of a folder.
        assert!(matches!(
            check(&storage, &destination("file/sub", "a.jpg", true)),
            Err(FsError::NotAFolder(_))
        ));
    }

    #[test]
    fn finished_upload_never_overwrites_a_file() {
        let (_dir, storage) = fixture();
        let part = temp(&storage, "new content");
        let (path, entry) =
            place(&storage, &part, &destination("Photos", "new.jpg", false)).unwrap();
        assert_eq!(path, rel("Photos/new.jpg"));
        assert_eq!((entry.size, entry.mtime), (Some(11), Some(1_000_000_000)));
        assert!(!part.exists());

        let part = temp(&storage, "intruder");
        assert!(matches!(
            place(&storage, &part, &destination("Photos", "taken.jpg", false)),
            Err(FsError::AlreadyExists(_))
        ));
        assert_eq!(
            fs::read_to_string(storage.root().join("Photos/taken.jpg")).unwrap(),
            "old"
        );
        assert!(part.exists(), "the upload is kept for another try");
    }

    #[test]
    fn creates_missing_folders() {
        let (_dir, storage) = fixture();
        let part = temp(&storage, "x");
        let (path, _) = place(&storage, &part, &destination("Trip/Day 1", "a.jpg", true)).unwrap();
        assert_eq!(path, rel("Trip/Day 1/a.jpg"));
        assert!(storage.root().join("Trip/Day 1/a.jpg").is_file());
        // Existing folders are reused.
        let part = temp(&storage, "y");
        place(&storage, &part, &destination("Trip/Day 2", "b.jpg", true)).unwrap();
        assert!(storage.root().join("Trip/Day 2/b.jpg").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn new_files_and_folders_get_the_configured_modes() {
        use std::os::unix::fs::PermissionsExt;

        use crate::fs::modes::{CreateMode, NewItemModes};

        let (_dir, storage) = fixture();
        let storage = storage.with_modes(NewItemModes {
            file: CreateMode::Exact(0o660),
            dir: CreateMode::Exact(0o770),
        });
        let mode = |path: &str| {
            fs::metadata(storage.root().join(path))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        let part = temp(&storage, "x");
        place(&storage, &part, &destination("Trip/Day 1", "a.jpg", true)).unwrap();
        assert_eq!(mode("Trip"), 0o770);
        assert_eq!(mode("Trip/Day 1"), 0o770);
        assert_eq!(mode("Trip/Day 1/a.jpg"), 0o660);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_folders_cannot_lead_outside() {
        let (outside, _) = fixture();
        let (_dir, storage) = fixture();
        std::os::unix::fs::symlink(outside.path(), storage.root().join("escape")).unwrap();
        let part = temp(&storage, "x");
        assert!(matches!(
            place(&storage, &part, &destination("escape/sub", "a.jpg", true)),
            Err(FsError::NotFound)
        ));
        assert!(!outside.path().join("sub").exists());
    }
}
