//! Can NanoCloud work with what is already in the storage?
//!
//! NanoCloud never writes into an existing file: it reads files (to send
//! them) and changes folders (uploads, new folders, rename, move and delete
//! all write the *folder* that holds the item). So what matters is:
//!
//! * files must be readable;
//! * folders must be readable, writable and searchable (`rwx`) by the
//!   NanoCloud user; and
//! * in a "sticky" folder (`chmod +t`), only an item's owner may rename or
//!   delete it.
//!
//! [`scan`] walks the storage and reports the items that break these rules
//! for the current process. It only reads: nothing is changed. Used at
//! startup (top level only) and by `nanocloud doctor` (everything).
//!
//! On Linux and macOS the check asks the kernel (`access(2)`), so ACLs and
//! read-only mounts count. A process running as root passes every check.
//! On Windows only what can be told without opening files is checked: the
//! read-only attribute (such files cannot be deleted) and folders that
//! cannot be listed.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::config::INTERNAL_DIR_NAME;

/// What is wrong with an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    /// A folder that cannot be listed (missing `r` or `x`).
    DirNotListable,
    /// A folder whose content cannot be changed (missing `w`).
    DirNotWritable,
    /// A sticky folder owned by someone else: items NanoCloud does not own
    /// cannot be renamed or deleted in it.
    DirSticky,
    /// A file that cannot be read, so not downloaded either.
    FileNotReadable,
    /// Windows: the read-only attribute (the file cannot be deleted).
    FileReadOnly,
}

impl Issue {
    /// What goes wrong, for people.
    pub fn describe(self) -> &'static str {
        match self {
            Self::DirNotListable => "folder cannot be opened",
            Self::DirNotWritable => {
                "folder is read-only for NanoCloud: uploads, new folders, rename, move and \
                 delete inside it fail"
            }
            Self::DirSticky => {
                "sticky folder: only the owner of an item can rename, move or delete it"
            }
            Self::FileNotReadable => "file cannot be read (or downloaded)",
            Self::FileReadOnly => "read-only attribute: the file cannot be deleted",
        }
    }
}

/// One item with an issue.
#[derive(Debug, Clone)]
pub struct Problem {
    /// Relative to the storage root (empty for the root itself).
    pub path: PathBuf,
    pub is_dir: bool,
    pub issue: Issue,
    /// Owner, group and permission bits (Unix).
    pub owner: Option<Owner>,
}

/// The owner and mode of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner {
    pub uid: u32,
    pub gid: u32,
    /// Permission and special bits (`0o7777`).
    pub mode: u32,
}

/// How far [`scan`] goes.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// `Some(0)`: the root and its direct items only.
    pub max_depth: Option<usize>,
    /// Stop after this many items.
    pub max_items: u64,
    /// Keep the details of this many problems (all are counted).
    pub keep: usize,
}

/// The result of [`scan`].
#[derive(Debug, Default)]
pub struct Scan {
    /// Items checked, including the root.
    pub checked: u64,
    /// Total number of problems.
    pub problem_count: u64,
    /// The first [`Limits::keep`] problems.
    pub problems: Vec<Problem>,
    /// `true` if [`Limits::max_items`] stopped the scan early.
    pub truncated: bool,
}

impl Scan {
    fn add(&mut self, limits: &Limits, problem: Problem) {
        self.problem_count += 1;
        if self.problems.len() < limits.keep {
            self.problems.push(problem);
        }
    }
}

/// Checks the storage at `root` for items the current process cannot work
/// with. Symlinks are not followed; NanoCloud's private folder is skipped.
pub fn scan(root: &Path, limits: Limits) -> io::Result<Scan> {
    let mut result = Scan::default();
    let metadata = fs::metadata(root)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!("{} is not a folder", root.display()),
        ));
    }
    // (folder, its path relative to the root, depth of its items)
    let mut pending = vec![(root.to_path_buf(), PathBuf::new(), 0usize)];
    result.checked = 1;
    if !check_dir(root, PathBuf::new(), &metadata, &mut result, &limits) {
        return Ok(result);
    }

    while let Some((dir, relative, depth)) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            // Already reported by check_dir (or it vanished meanwhile).
            continue;
        };
        for entry in entries.flatten() {
            if result.checked >= limits.max_items {
                result.truncated = true;
                return Ok(result);
            }
            let name = entry.file_name();
            if depth == 0 && name == INTERNAL_DIR_NAME {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            let item = relative.join(&name);
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            result.checked += 1;
            if file_type.is_dir() {
                let listable = check_dir(&path, item.clone(), &metadata, &mut result, &limits);
                let deeper = limits.max_depth.is_none_or(|max| depth < max);
                if listable && deeper {
                    pending.push((path, item, depth + 1));
                }
            } else if file_type.is_file() {
                check_file(&path, item, &metadata, &mut result, &limits);
            }
        }
    }
    Ok(result)
}

/// Checks one folder; returns whether it can be listed.
fn check_dir(
    path: &Path,
    relative: PathBuf,
    metadata: &fs::Metadata,
    scan: &mut Scan,
    limits: &Limits,
) -> bool {
    let owner = owner(metadata);
    let problem = |issue| Problem {
        path: relative.clone(),
        is_dir: true,
        issue,
        owner,
    };
    if !imp::dir_listable(path) {
        scan.add(limits, problem(Issue::DirNotListable));
        return false;
    }
    if !imp::dir_writable(path) {
        scan.add(limits, problem(Issue::DirNotWritable));
    } else if imp::sticky_and_not_ours(metadata) {
        scan.add(limits, problem(Issue::DirSticky));
    }
    true
}

fn check_file(
    path: &Path,
    relative: PathBuf,
    metadata: &fs::Metadata,
    scan: &mut Scan,
    limits: &Limits,
) {
    let issue = if !imp::file_readable(path) {
        Issue::FileNotReadable
    } else if cfg!(windows) && metadata.permissions().readonly() {
        Issue::FileReadOnly
    } else {
        return;
    };
    scan.add(
        limits,
        Problem {
            path: relative,
            is_dir: false,
            issue,
            owner: owner(metadata),
        },
    );
}

#[cfg(unix)]
fn owner(metadata: &fs::Metadata) -> Option<Owner> {
    use std::os::unix::fs::MetadataExt;
    Some(Owner {
        uid: metadata.uid(),
        gid: metadata.gid(),
        mode: metadata.mode() & 0o7777,
    })
}

#[cfg(not(unix))]
fn owner(_metadata: &fs::Metadata) -> Option<Owner> {
    None
}

#[cfg(unix)]
mod imp {
    use std::{fs, os::unix::fs::MetadataExt, path::Path};

    use rustix::fs::{Access, access};

    pub fn dir_listable(path: &Path) -> bool {
        access(path, Access::READ_OK | Access::EXEC_OK).is_ok()
    }

    pub fn dir_writable(path: &Path) -> bool {
        access(path, Access::WRITE_OK | Access::EXEC_OK).is_ok()
    }

    pub fn file_readable(path: &Path) -> bool {
        access(path, Access::READ_OK).is_ok()
    }

    /// A sticky folder that belongs to someone else. Root may do anything.
    pub fn sticky_and_not_ours(metadata: &fs::Metadata) -> bool {
        let uid = rustix::process::geteuid();
        metadata.mode() & 0o1000 != 0 && !uid.is_root() && metadata.uid() != uid.as_raw()
    }
}

#[cfg(not(unix))]
mod imp {
    use std::{fs, path::Path};

    pub fn dir_listable(path: &Path) -> bool {
        fs::read_dir(path).is_ok()
    }

    /// ACLs are not evaluated on Windows (that would mean opening the
    /// folder for writing); [`super::scan`] reports what it can see.
    pub fn dir_writable(_path: &Path) -> bool {
        true
    }

    /// Opening every file would be slow and could trigger downloads of
    /// cloud placeholders (OneDrive), so files are not opened.
    pub fn file_readable(_path: &Path) -> bool {
        true
    }

    pub fn sticky_and_not_ours(_metadata: &fs::Metadata) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Limits = Limits {
        max_depth: None,
        max_items: u64::MAX,
        keep: 100,
    };

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b/c")).unwrap();
        fs::create_dir_all(dir.path().join(".nanocloud/uploads")).unwrap();
        fs::write(dir.path().join("a/b/c/file"), "x").unwrap();
        fs::write(dir.path().join("top"), "x").unwrap();
        dir
    }

    #[test]
    fn a_healthy_storage_has_no_problems() {
        let dir = fixture();
        let scan = scan(dir.path(), ALL).unwrap();
        // root, a, a/b, a/b/c, a/b/c/file, top (not .nanocloud)
        assert_eq!(scan.checked, 6);
        assert_eq!(scan.problem_count, 0);
        assert!(!scan.truncated);
    }

    #[test]
    fn permission_scan_stops_at_depth_and_item_limits() {
        let dir = fixture();
        let top = scan(
            dir.path(),
            Limits {
                max_depth: Some(0),
                ..ALL
            },
        )
        .unwrap();
        assert_eq!(top.checked, 3, "root, a and top");

        let few = scan(
            dir.path(),
            Limits {
                max_items: 2,
                ..ALL
            },
        )
        .unwrap();
        assert!(few.truncated);
        assert_eq!(few.checked, 2);
    }

    #[test]
    fn scanning_a_file_or_missing_path_fails() {
        let dir = fixture();
        assert!(scan(&dir.path().join("top"), ALL).is_err());
        assert!(scan(&dir.path().join("missing"), ALL).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn read_only_folders_are_reported() {
        use std::os::unix::fs::PermissionsExt;

        if rustix::process::geteuid().is_root() {
            return; // root passes every check
        }
        let dir = fixture();
        let set = |path: &str, mode| {
            fs::set_permissions(dir.path().join(path), fs::Permissions::from_mode(mode)).unwrap();
        };
        set("a/b", 0o555);
        set("top", 0o200);
        let result = scan(dir.path(), ALL).unwrap();
        set("a/b", 0o755); // so the temp dir can be removed
        let mut issues: Vec<_> = result
            .problems
            .iter()
            .map(|p| (p.path.to_string_lossy().into_owned(), p.issue))
            .collect();
        issues.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            issues,
            [
                ("a/b".to_owned(), Issue::DirNotWritable),
                ("top".to_owned(), Issue::FileNotReadable),
            ]
        );
        assert_eq!(
            result.problems[0].owner.unwrap().uid,
            rustix::process::getuid().as_raw()
        );
    }
}
