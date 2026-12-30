//! Turning client-supplied paths into filesystem paths, safely.
//!
//! [`RelPath`] is a validated path relative to the storage root, and
//! [`Storage`] is the only code that turns one into an absolute path. Every
//! absolute path it hands out is guaranteed to lie inside the storage root
//! and outside NanoCloud's private `.nanocloud` folder, even when symbolic
//! links are involved.

use std::{
    fmt, io,
    path::{Path, PathBuf},
};

use serde::{Serialize, Serializer};

use super::{FsError, disk::DiskCache, modes::NewItemModes, sanitize};
use crate::config::INTERNAL_DIR_NAME;

/// Longest accepted relative path, in bytes (Linux `PATH_MAX`).
const MAX_PATH_BYTES: usize = 4096;
/// Deepest accepted relative path, in folders.
pub const MAX_DEPTH: usize = 64;

/// A validated path relative to the storage root, with `/` separators and
/// no empty, `.` or `..` segments. The empty path is the root itself.
///
/// It is purely lexical: nothing about the filesystem is checked, so a
/// `RelPath` may name something that does not exist (yet).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct RelPath(String);

impl RelPath {
    /// The storage root.
    pub fn root() -> Self {
        Self(String::new())
    }

    /// Validates a client-supplied path such as `"Photos/2024"`.
    ///
    /// Leading, trailing and repeated slashes are ignored (`"/a//b/"` is
    /// `"a/b"`). The private `.nanocloud` folder at the root is reported as
    /// not found, so clients cannot even tell that it exists.
    pub fn parse(text: &str) -> Result<Self, FsError> {
        if text.len() > MAX_PATH_BYTES {
            return Err(FsError::InvalidPath("The path is too long.".into()));
        }
        let segments: Vec<&str> = text.split('/').filter(|s| !s.is_empty()).collect();
        if segments.len() > MAX_DEPTH {
            return Err(FsError::InvalidPath("The path is too deep.".into()));
        }
        if let Some(bad) = segments.iter().find(|s| !sanitize::is_safe_segment(s)) {
            return Err(FsError::InvalidPath(format!(
                "\"{}\" is not allowed in a path.",
                bad.escape_debug()
            )));
        }
        if segments
            .first()
            .is_some_and(|first| is_internal_dir_name(first))
        {
            return Err(FsError::NotFound);
        }
        Ok(Self(segments.join("/")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|s| !s.is_empty())
    }

    /// The last segment (`None` for the root).
    pub fn name(&self) -> Option<&str> {
        self.segments().last()
    }

    /// The containing folder (`None` for the root).
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        let parent = self.0.rsplit_once('/').map_or("", |(parent, _)| parent);
        Some(Self(parent.to_owned()))
    }

    /// The path of `name` inside this folder. `name` must be one valid
    /// segment (callers validate new names with [`sanitize::check_new_name`]
    /// first; this check is the safety net).
    pub fn join(&self, name: &str) -> Result<Self, FsError> {
        let text = if self.is_root() {
            name.to_owned()
        } else {
            format!("{}/{name}", self.0)
        };
        if name.contains('/') {
            return Err(FsError::InvalidPath(format!(
                "\"{name}\" is not a single name."
            )));
        }
        Self::parse(&text)
    }

    /// Whether any segment is hidden (starts with a dot).
    pub fn is_hidden(&self) -> bool {
        self.segments().any(sanitize::is_hidden_name)
    }

    /// Whether `self` is `ancestor` or lies inside it (by segments, so
    /// `"ab"` is not inside `"a"`).
    pub fn is_within(&self, ancestor: &Self) -> bool {
        ancestor.is_root()
            || self.0 == ancestor.0
            || self
                .0
                .strip_prefix(&ancestor.0)
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RelPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// Whether a root-level name refers to the private folder. Compared
/// case-insensitively: on macOS and Windows `.NanoCloud` is the same folder.
fn is_internal_dir_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(INTERNAL_DIR_NAME)
}

/// The shared storage space.
#[derive(Debug)]
pub struct Storage {
    /// Canonical (symlink-free, absolute) path of the storage root.
    root: PathBuf,
    /// Disk usage of the volume holding the storage, cached briefly.
    pub disk: DiskCache,
    /// Permissions given to the files and folders NanoCloud creates.
    modes: NewItemModes,
}

impl Storage {
    /// Opens the storage at `root`, which must exist.
    pub fn open(root: &Path) -> io::Result<Self> {
        let root = dunce_canonicalize(root)?;
        Ok(Self {
            disk: DiskCache::new(root.clone()),
            root,
            modes: NewItemModes::default(),
        })
    }

    /// Sets the permissions of new files and folders (see [`super::modes`]).
    #[must_use]
    pub fn with_modes(mut self, modes: NewItemModes) -> Self {
        self.modes = modes;
        self
    }

    /// The permissions of new files and folders.
    pub fn modes(&self) -> &NewItemModes {
        &self.modes
    }

    /// The canonical storage root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether a canonical path is inside the storage and not in the
    /// private `.nanocloud` folder.
    pub fn contains(&self, canonical: &Path) -> bool {
        canonical.starts_with(&self.root) && !self.is_internal(canonical)
    }

    /// Whether a path below the root starts with the private folder.
    /// Compared case-insensitively, because canonical paths keep the
    /// on-disk spelling and macOS/Windows folders are case-insensitive.
    pub(crate) fn is_internal(&self, path: &Path) -> bool {
        path.strip_prefix(&self.root)
            .ok()
            .and_then(|rest| rest.components().next())
            .and_then(|first| first.as_os_str().to_str())
            .is_some_and(is_internal_dir_name)
    }

    /// The absolute path of an **existing** item, with symlinks resolved.
    ///
    /// Use this to read things (list, search, download). Fails with
    /// `NotFound` if the item is missing or a symlink leads outside the
    /// storage (which is deliberately indistinguishable from missing).
    pub fn existing(&self, path: &RelPath) -> Result<PathBuf, FsError> {
        let lexical = self.lexical(path);
        let canonical = match dunce_canonicalize(&lexical) {
            Ok(canonical) => canonical,
            Err(err) => return Err(FsError::from_io(err, path)),
        };
        if self.contains(&canonical) {
            Ok(canonical)
        } else {
            tracing::warn!("refused {path:?}: it leads outside the storage");
            Err(FsError::NotFound)
        }
    }

    /// The absolute path of an existing **folder** (see [`Self::existing`]).
    pub fn existing_dir(&self, path: &RelPath) -> Result<PathBuf, FsError> {
        let dir = self.existing(path)?;
        if dir.is_dir() {
            Ok(dir)
        } else {
            Err(FsError::NotAFolder(path.clone()))
        }
    }

    /// The absolute path of an item to **act on as itself**: to create,
    /// rename, move or delete it.
    ///
    /// The containing folder is resolved like [`Self::existing_dir`], but the
    /// last segment is not followed: renaming or deleting a symlink affects
    /// the link, never its target. The item itself need not exist. The
    /// root cannot be acted on.
    pub fn entry(&self, path: &RelPath) -> Result<PathBuf, FsError> {
        let (Some(parent), Some(name)) = (path.parent(), path.name()) else {
            return Err(FsError::InvalidPath(
                "The storage root itself cannot be changed.".into(),
            ));
        };
        let parent_dir = self.existing_dir(&parent)?;
        let entry = parent_dir.join(name);
        if self.is_internal(&entry) || self.is_internal_alias(&entry) {
            return Err(FsError::NotFound);
        }
        Ok(entry)
    }

    /// Whether `entry` is the private folder under another spelling.
    ///
    /// Some filesystems know a folder by more than one name: Windows (and
    /// FAT disks on any system) by its 8.3 short name, such as `NANOCL~1`,
    /// and Windows also ignores trailing dots and spaces. Only the
    /// filesystem can tell, so an existing entry is resolved to its real
    /// name. A symlink is left alone: acting on it never touches its
    /// target (see [`Self::entry`]).
    fn is_internal_alias(&self, entry: &Path) -> bool {
        let is_real_entry =
            std::fs::symlink_metadata(entry).is_ok_and(|meta| !meta.file_type().is_symlink());
        is_real_entry
            && dunce_canonicalize(entry).is_ok_and(|canonical| self.is_internal(&canonical))
    }

    /// Joins without resolving anything. Private: callers must go through
    /// one of the checked methods above.
    fn lexical(&self, path: &RelPath) -> PathBuf {
        let mut absolute = self.root.clone();
        absolute.extend(path.segments());
        absolute
    }

    /// The storage-relative path of a canonical path inside the storage, if
    /// it can be expressed as a [`RelPath`] (it can't if it is not UTF-8).
    pub fn relative(&self, canonical: &Path) -> Option<RelPath> {
        let rest = canonical.strip_prefix(&self.root).ok()?;
        let mut segments = Vec::new();
        for component in rest.components() {
            segments.push(component.as_os_str().to_str()?);
        }
        RelPath::parse(&segments.join("/")).ok()
    }
}

/// `fs::canonicalize`, but on Windows without the `\\?\` prefix where
/// possible, so paths compare and display normally. (Same idea as the
/// `dunce` crate, reduced to what NanoCloud needs.)
fn dunce_canonicalize(path: &Path) -> io::Result<PathBuf> {
    let canonical = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    {
        if let Some(text) = canonical.to_str()
            && let Some(plain) = text.strip_prefix(r"\\?\")
            && plain.as_bytes().get(1) == Some(&b':')
        {
            return Ok(PathBuf::from(plain));
        }
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(text: &str) -> RelPath {
        RelPath::parse(text).unwrap()
    }

    #[test]
    fn paths_are_normalized_and_traversal_rejected() {
        assert_eq!(rel("").as_str(), "");
        assert_eq!(rel("/").as_str(), "");
        assert_eq!(rel("//a///b/").as_str(), "a/b");
        assert_eq!(rel("a/.hidden/b").as_str(), "a/.hidden/b");
        assert_eq!(rel("sub/.nanocloud").as_str(), "sub/.nanocloud");

        for bad in ["..", "a/../b", "./a", "a/.", "a\0b"] {
            assert!(
                matches!(RelPath::parse(bad), Err(FsError::InvalidPath(_))),
                "{bad:?}"
            );
        }
        for internal in [".nanocloud", "/.nanocloud/uploads", ".NanoCloud"] {
            assert!(
                matches!(RelPath::parse(internal), Err(FsError::NotFound)),
                "{internal:?}"
            );
        }
        assert!(RelPath::parse(&"a/".repeat(MAX_DEPTH + 1)).is_err());
        assert!(RelPath::parse(&"a".repeat(MAX_PATH_BYTES + 1)).is_err());
    }

    #[test]
    fn path_name_parent_join_and_containment() {
        let path = rel("a/b/c.txt");
        assert_eq!(path.name(), Some("c.txt"));
        assert_eq!(path.parent(), Some(rel("a/b")));
        assert_eq!(rel("a").parent(), Some(RelPath::root()));
        assert_eq!(RelPath::root().parent(), None);
        assert_eq!(RelPath::root().join("x").unwrap(), rel("x"));
        assert_eq!(rel("a").join("x").unwrap(), rel("a/x"));
        assert!(rel("a").join("..").is_err());
        assert!(rel("a").join("x/y").is_err());
        assert!(RelPath::root().join(".nanocloud").is_err());

        assert!(rel("a/b").is_within(&rel("a")));
        assert!(rel("a").is_within(&rel("a")));
        assert!(rel("a").is_within(&RelPath::root()));
        assert!(!rel("ab").is_within(&rel("a")));
        assert!(!rel("a").is_within(&rel("a/b")));

        assert!(rel("a/.git/config").is_hidden());
        assert!(!rel("a/b.c").is_hidden());
    }

    fn storage() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("root/docs")).unwrap();
        std::fs::create_dir_all(dir.path().join("root/.nanocloud/uploads")).unwrap();
        std::fs::write(dir.path().join("root/docs/a.txt"), "a").unwrap();
        std::fs::write(dir.path().join("outside.txt"), "secret").unwrap();
        let storage = Storage::open(&dir.path().join("root")).unwrap();
        (dir, storage)
    }

    #[test]
    fn paths_resolve_inside_the_storage_root() {
        let (_dir, storage) = storage();
        let file = storage.existing(&rel("docs/a.txt")).unwrap();
        assert!(file.starts_with(storage.root()));
        assert_eq!(storage.relative(&file), Some(rel("docs/a.txt")));
        assert_eq!(storage.existing(&RelPath::root()).unwrap(), storage.root());
        assert!(matches!(
            storage.existing(&rel("nope")),
            Err(FsError::NotFound)
        ));
        assert!(matches!(
            storage.existing_dir(&rel("docs/a.txt")),
            Err(FsError::NotAFolder(_))
        ));

        // New items: the parent must exist; the item need not.
        let new = storage.entry(&rel("docs/new.txt")).unwrap();
        assert_eq!(new, storage.root().join("docs/new.txt"));
        assert!(matches!(
            storage.entry(&rel("missing/new.txt")),
            Err(FsError::NotFound)
        ));
        assert!(matches!(
            storage.entry(&RelPath::root()),
            Err(FsError::InvalidPath(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_lead_outside_the_root() {
        use std::os::unix::fs::symlink;
        let (dir, storage) = storage();
        let root = storage.root().to_owned();
        symlink(dir.path().join("outside.txt"), root.join("leak.txt")).unwrap();
        symlink(dir.path(), root.join("leakdir")).unwrap();
        symlink(root.join(".nanocloud"), root.join("internal")).unwrap();
        symlink(root.join("docs"), root.join("docs-link")).unwrap();

        for escaping in [
            "leak.txt",
            "leakdir",
            "leakdir/outside.txt",
            "internal/uploads",
        ] {
            assert!(
                matches!(storage.existing(&rel(escaping)), Err(FsError::NotFound)),
                "{escaping}"
            );
        }
        // Acting on the link itself is fine (e.g. deleting it)...
        assert_eq!(
            storage.entry(&rel("leak.txt")).unwrap(),
            root.join("leak.txt")
        );
        // ...but not on something reached through it.
        assert!(storage.entry(&rel("leakdir/outside.txt")).is_err());
        assert!(storage.entry(&rel("internal/x")).is_err());

        // Links that stay inside are followed.
        let through = storage.existing(&rel("docs-link/a.txt")).unwrap();
        assert_eq!(through, root.join("docs/a.txt"));
    }

    /// Windows ignores trailing dots and spaces, so these name the private
    /// folder too. (8.3 short names are the same case, but whether a
    /// volume creates them is a system setting.)
    #[cfg(windows)]
    #[test]
    fn other_spellings_of_the_private_folder_are_refused() {
        let (_dir, storage) = storage();
        for alias in [".nanocloud.", ".nanocloud ", ".NANOCLOUD.."] {
            assert!(
                matches!(storage.entry(&rel(alias)), Err(FsError::NotFound)),
                "{alias:?}"
            );
        }
        assert!(storage.entry(&rel("docs")).is_ok());
    }
}
