//! File operations: list, create folder, rename, move, delete.
//!
//! Paths come in as [`RelPath`]s and are resolved through [`Storage`], so
//! nothing here can touch anything outside the storage. Nothing ever
//! overwrites an existing item: name conflicts fail with
//! [`FsError::AlreadyExists`].

use std::{
    fs::{self, FileType, Metadata},
    path::Path,
    time::UNIX_EPOCH,
};

use serde::Serialize;

use super::{FsError, RelPath, Storage, platform, sanitize};

/// File or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Dir,
    File,
}

/// One item of a listing (same shape as in v3, which the UI relies on).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Size in bytes (files only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Last modification time, Unix seconds.
    pub mtime: Option<i64>,
    /// Number of visible items inside (folders only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

/// Lists a folder (an absolute path from [`Storage::existing_dir`]):
/// folders first, then files, each sorted by name.
///
/// Hidden items (dot-files) are left out unless `show_hidden`. Items that
/// cannot be shown are skipped silently: names that are not valid UTF-8,
/// sockets and other special files, broken symlinks, and symlinks that lead
/// outside the storage.
pub fn list(storage: &Storage, dir: &Path, show_hidden: bool) -> Result<Vec<Entry>, FsError> {
    let read = fs::read_dir(dir).map_err(|err| FsError::from_io(err, &RelPath::root()))?;
    let mut entries = Vec::new();
    for item in read.flatten() {
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        let path = item.path();
        if !is_visible(storage, &path, &name, show_hidden) {
            continue;
        }
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        let Some((kind, metadata)) = inspect(storage, &path, file_type) else {
            continue;
        };
        let count = match kind {
            Kind::Dir => count_children(storage, &path, show_hidden),
            Kind::File => None,
        };
        entries.push(entry(name, kind, &metadata, count));
    }
    entries.sort_by(|a, b| {
        (a.kind != Kind::Dir)
            .cmp(&(b.kind != Kind::Dir))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

/// Creates a folder (with the configured mode). Fails if anything with
/// that name exists.
pub fn create_dir(storage: &Storage, path: &RelPath) -> Result<Entry, FsError> {
    let absolute = storage.entry(path)?;
    fs::create_dir(&absolute).map_err(|err| FsError::from_io(err, path))?;
    storage.modes().apply_to_dir(&absolute);
    let metadata = fs::metadata(&absolute).map_err(|err| FsError::from_io(err, path))?;
    let name = path.name().unwrap_or_default().to_owned();
    Ok(entry(name, Kind::Dir, &metadata, Some(0)))
}

/// Renames an item within its folder and returns its new path.
pub fn rename(storage: &Storage, path: &RelPath, new_name: &str) -> Result<RelPath, FsError> {
    let from = storage.entry(path)?;
    fs::symlink_metadata(&from).map_err(|err| FsError::from_io(err, path))?;
    let parent = path.parent().unwrap_or_default();
    let target = parent.join(new_name)?;
    let to = storage.entry(&target)?;
    platform::rename_noreplace(&from, &to).map_err(|err| FsError::from_io(err, &target))?;
    Ok(target)
}

/// Moves an item into another folder (keeping its name) and returns its
/// new path.
pub fn move_into(storage: &Storage, path: &RelPath, folder: &RelPath) -> Result<RelPath, FsError> {
    if folder.is_within(path) {
        return Err(FsError::IntoItself);
    }
    let name = path
        .name()
        .ok_or_else(|| FsError::InvalidPath("The storage root itself cannot be moved.".into()))?;
    let from = storage.entry(path)?;
    let metadata = fs::symlink_metadata(&from).map_err(|err| FsError::from_io(err, path))?;

    let target = folder.join(name)?;
    let destination_dir = storage.existing_dir(folder)?;
    // The lexical check above misses folders reached through a symlink.
    if metadata.is_dir() && destination_dir.starts_with(&from) {
        return Err(FsError::IntoItself);
    }
    let to = storage.entry(&target)?;
    platform::rename_noreplace(&from, &to).map_err(|err| FsError::from_io(err, &target))?;
    Ok(target)
}

/// Deletes a file, or a folder with everything in it. A symlink is
/// removed itself; what it points to is left alone.
pub fn delete(storage: &Storage, path: &RelPath) -> Result<(), FsError> {
    let absolute = storage.entry(path)?;
    let metadata = fs::symlink_metadata(&absolute).map_err(|err| FsError::from_io(err, path))?;
    let result = if metadata.is_dir() {
        // Does not follow symlinks inside the folder (std guarantees this).
        fs::remove_dir_all(&absolute)
    } else if cfg!(windows) && metadata.is_symlink() && absolute.is_dir() {
        // Windows directory symlinks are removed like folders.
        fs::remove_dir(&absolute)
    } else {
        fs::remove_file(&absolute)
    };
    result.map_err(|err| FsError::from_io(err, path))
}

/// The paths of a batch with duplicates removed, and with items dropped
/// whose parent folder is also in the batch (moving or deleting the parent
/// already takes care of them).
pub fn outermost(mut paths: Vec<RelPath>) -> Vec<RelPath> {
    paths.sort();
    paths.dedup();
    let mut kept: Vec<RelPath> = Vec::with_capacity(paths.len());
    for path in paths {
        if !kept.iter().any(|ancestor| path.is_within(ancestor)) {
            kept.push(path);
        }
    }
    kept
}

/// Whether a directory entry should appear in listings and searches.
pub(crate) fn is_visible(storage: &Storage, path: &Path, name: &str, show_hidden: bool) -> bool {
    if storage.is_internal(path) {
        return false;
    }
    show_hidden || !sanitize::is_hidden_name(name)
}

/// What a directory entry is, if it can be shown. Symlinks are followed,
/// but only to targets inside the storage.
pub(crate) fn inspect(
    storage: &Storage,
    path: &Path,
    file_type: FileType,
) -> Option<(Kind, Metadata)> {
    let metadata = if file_type.is_symlink() {
        let target = fs::canonicalize(path).ok()?;
        if !storage.contains(&target) {
            return None;
        }
        fs::metadata(&target).ok()?
    } else {
        fs::symlink_metadata(path).ok()?
    };
    let kind = if metadata.is_dir() {
        Kind::Dir
    } else if metadata.is_file() {
        Kind::File
    } else {
        return None;
    };
    Some((kind, metadata))
}

/// Builds a listing entry.
pub(crate) fn entry(name: String, kind: Kind, metadata: &Metadata, count: Option<u64>) -> Entry {
    Entry {
        name,
        kind,
        size: (kind == Kind::File).then_some(metadata.len()),
        mtime: modified_unix(metadata),
        count,
    }
}

/// Counts the visible items in a folder (without inspecting each one).
/// `None` if the folder cannot be read.
fn count_children(storage: &Storage, dir: &Path, show_hidden: bool) -> Option<u64> {
    let read = fs::read_dir(dir).ok()?;
    let count = read
        .flatten()
        .filter(|item| {
            item.file_name()
                .to_str()
                .is_some_and(|name| is_visible(storage, &item.path(), name, show_hidden))
        })
        .count();
    Some(count as u64)
}

/// Modification time in unix seconds, as listings report it.
pub(crate) fn modified_unix(metadata: &Metadata) -> Option<i64> {
    let modified = metadata.modified().ok()?;
    let seconds = modified.duration_since(UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(seconds).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(text: &str) -> RelPath {
        RelPath::parse(text).unwrap()
    }

    fn fixture() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("Music/Albums")).unwrap();
        fs::create_dir_all(root.join(".nanocloud/uploads")).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join("b.txt"), "bb").unwrap();
        fs::write(root.join("A.txt"), "a").unwrap();
        fs::write(root.join("Music/.DS_Store"), "").unwrap();
        fs::write(root.join("Music/song.mp3"), "la").unwrap();
        let storage = Storage::open(root).unwrap();
        (dir, storage)
    }

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn listing_puts_folders_first() {
        let (_dir, storage) = fixture();
        let entries = list(&storage, storage.root(), false).unwrap();
        assert_eq!(names(&entries), ["Music", "A.txt", "b.txt"]);
        assert_eq!(entries[0].kind, Kind::Dir);
        assert_eq!(
            entries[0].count,
            Some(2),
            "Albums + song.mp3, not .DS_Store"
        );
        assert_eq!(entries[0].size, None);
        assert_eq!(entries[2].size, Some(2));
        assert!(entries[2].mtime.is_some());

        // Hidden items for admins; the private folder never.
        let all = list(&storage, storage.root(), true).unwrap();
        assert_eq!(names(&all), [".git", "Music", "A.txt", "b.txt"]);
        let music = storage.existing_dir(&rel("Music")).unwrap();
        assert_eq!(list(&storage, &music, true).unwrap().len(), 3);
    }

    #[test]
    fn library_create_rename_move_and_delete() {
        let (_dir, storage) = fixture();
        let created = create_dir(&storage, &rel("New")).unwrap();
        assert_eq!((created.kind, created.count), (Kind::Dir, Some(0)));
        assert!(matches!(
            create_dir(&storage, &rel("New")),
            Err(FsError::AlreadyExists(name)) if name == "New"
        ));
        assert!(matches!(
            create_dir(&storage, &rel("nope/New")),
            Err(FsError::NotFound)
        ));

        assert_eq!(
            rename(&storage, &rel("b.txt"), "c.txt").unwrap(),
            rel("c.txt")
        );
        assert!(matches!(
            rename(&storage, &rel("c.txt"), "A.txt"),
            Err(FsError::AlreadyExists(_))
        ));
        assert!(matches!(
            rename(&storage, &rel("gone"), "x"),
            Err(FsError::NotFound)
        ));
        // Changing only the case works everywhere.
        assert_eq!(
            rename(&storage, &rel("c.txt"), "C.txt").unwrap(),
            rel("C.txt")
        );

        assert_eq!(
            move_into(&storage, &rel("C.txt"), &rel("Music")).unwrap(),
            rel("Music/C.txt")
        );
        assert!(storage.root().join("Music/C.txt").is_file());
        assert!(matches!(
            move_into(&storage, &rel("Music"), &rel("Music/Albums")),
            Err(FsError::IntoItself)
        ));
        assert!(matches!(
            move_into(&storage, &rel("Music"), &rel("Music")),
            Err(FsError::IntoItself)
        ));
        assert!(matches!(
            move_into(&storage, &rel("A.txt"), &rel("b-is-gone")),
            Err(FsError::NotFound)
        ));
        fs::write(storage.root().join("Music/A.txt"), "other").unwrap();
        assert!(matches!(
            move_into(&storage, &rel("A.txt"), &rel("Music")),
            Err(FsError::AlreadyExists(_))
        ));

        delete(&storage, &rel("Music")).unwrap();
        assert!(!storage.root().join("Music").exists());
        delete(&storage, &rel("A.txt")).unwrap();
        assert!(matches!(
            delete(&storage, &rel("A.txt")),
            Err(FsError::NotFound)
        ));
        assert!(matches!(
            delete(&storage, &RelPath::root()),
            Err(FsError::InvalidPath(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_listed_and_changed_safely() {
        use std::os::unix::fs::symlink;
        let (outside, _) = fixture();
        let (_dir, storage) = fixture();
        let root = storage.root().to_owned();
        symlink(outside.path().join("A.txt"), root.join("escape.txt")).unwrap();
        symlink(root.join("Music"), root.join("Music-link")).unwrap();
        symlink(root.join("missing"), root.join("broken")).unwrap();

        let entries = list(&storage, &root, false).unwrap();
        assert_eq!(names(&entries), ["Music", "Music-link", "A.txt", "b.txt"]);

        // Moving a folder into itself through a link is caught.
        assert!(matches!(
            move_into(&storage, &rel("Music"), &rel("Music-link/Albums")),
            Err(FsError::IntoItself)
        ));
        // Deleting a link leaves its target alone.
        delete(&storage, &rel("Music-link")).unwrap();
        delete(&storage, &rel("escape.txt")).unwrap();
        assert!(root.join("Music/song.mp3").exists());
        assert!(outside.path().join("A.txt").exists());
    }

    #[test]
    fn batch_selection_drops_items_inside_other_selected_ones() {
        let paths = ["a/b", "a", "a b", "a", "a/b/c", "c", "ab"]
            .map(rel)
            .to_vec();
        assert_eq!(outermost(paths), ["a", "a b", "ab", "c"].map(rel));
    }
}
