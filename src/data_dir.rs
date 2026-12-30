//! Creating and checking the on-disk layout:
//!
//! ```text
//! data/
//! ├── config.toml                 generated with commented defaults
//! ├── nanocloud.db                (created by the database layer)
//! ├── nanocloud.lock              held by the running server (see [`lock`])
//! ├── backups/
//! ├── restore/                    only while a backup is being restored
//! └── storage/                    the shared space (can live elsewhere)
//!     └── .nanocloud/uploads/     in-progress uploads
//! ```
//!
//! Every step is idempotent, so running it on every start is safe.

use std::{
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
};

use crate::config::{self, Config};

/// Problems with the data or storage directory, phrased for the person
/// running the server.
///
/// The I/O error is a `cause` field rather than a `source`, because the
/// message already includes it: as a source, `{:#}` would print it twice.
#[derive(Debug, thiserror::Error)]
pub enum DataDirError {
    #[error("cannot create directory {path}: {cause}{hint}", hint = hint(path, cause))]
    Create { path: PathBuf, cause: io::Error },

    #[error("directory {path} is not writable: {cause}{hint}", hint = hint(path, cause))]
    NotWritable { path: PathBuf, cause: io::Error },

    #[error("{path} exists but is not a directory")]
    NotADirectory { path: PathBuf },

    #[error("cannot write {path}: {cause}")]
    WriteFile { path: PathBuf, cause: io::Error },

    #[error("NanoCloud is running on the data directory {}", .0.display())]
    Locked(PathBuf),
}

/// Name of the lock file in the data directory.
const LOCK_FILE_NAME: &str = "nanocloud.lock";

/// Proof that this process has the data directory to itself: no server
/// runs on it, and no restore replaces its files. Released when dropped,
/// or when the process ends, however it ends.
#[derive(Debug)]
pub struct DataLock {
    _file: File,
}

/// Takes the data directory's lock, creating the directory if needed.
/// Fails with [`DataDirError::Locked`] while another process holds it.
pub fn lock(data_dir: &Path) -> Result<DataLock, DataDirError> {
    ensure_dir(data_dir)?;
    let path = data_dir.join(LOCK_FILE_NAME);
    let write_error = |cause| DataDirError::WriteFile {
        path: path.clone(),
        cause,
    };
    let file = match File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
    {
        // Made by another user (`sudo nanocloud restore`): a lock works on
        // a file opened for reading too.
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => File::open(&path),
        opened => opened,
    }
    .map_err(write_error)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(DataDirError::Locked(data_dir.to_path_buf())),
        // Some network filesystems cannot lock; NanoCloud works without.
        Err(TryLockError::Error(err)) if err.kind() == io::ErrorKind::Unsupported => {
            tracing::warn!("cannot lock {}: {err}", path.display());
        }
        Err(TryLockError::Error(err)) => return Err(write_error(err)),
    }
    Ok(DataLock { _file: file })
}

/// What [`prepare`] did, so the startup banner can report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prepared {
    /// `true` if the storage directory did not exist and was created.
    pub storage_created: bool,
}

/// Makes sure the data directory exists and is writable, and writes the
/// config template on first run. Runs before the configuration is loaded.
pub fn init(data_dir: &Path) -> Result<(), DataDirError> {
    ensure_dir(data_dir)?;
    check_writable(data_dir)?;
    config::write_template_if_missing(data_dir).map_err(|cause| DataDirError::WriteFile {
        path: data_dir.join(config::CONFIG_FILE_NAME),
        cause,
    })?;
    Ok(())
}

/// Creates the directories the configuration points at (storage, uploads,
/// backups) and checks that the storage is writable.
pub fn prepare(config: &Config) -> Result<Prepared, DataDirError> {
    let storage_created = ensure_dir(&config.storage_dir)?;
    if storage_created {
        // Only a folder NanoCloud made: an existing one is never changed.
        config.new_items.apply_to_dir(&config.storage_dir);
    }
    check_writable(&config.storage_dir)?;
    ensure_dir(&config.uploads_dir())?;
    ensure_dir(&config.backups_dir())?;
    Ok(Prepared { storage_created })
}

/// Creates `path` (and its parents) if needed. Returns `true` if it was created.
fn ensure_dir(path: &Path) -> Result<bool, DataDirError> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(false),
        Ok(_) => Err(DataDirError::NotADirectory {
            path: path.to_path_buf(),
        }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => std::fs::create_dir_all(path)
            .map(|()| true)
            .map_err(|cause| DataDirError::Create {
                path: path.to_path_buf(),
                cause,
            }),
        Err(cause) => Err(DataDirError::Create {
            path: path.to_path_buf(),
            cause,
        }),
    }
}

/// Checks write access by creating and removing a probe file. Permission bits
/// alone are not enough (read-only mounts, ACLs, Windows), so we just try.
fn check_writable(dir: &Path) -> Result<(), DataDirError> {
    let probe = dir.join(format!(".nanocloud-write-test-{}", std::process::id()));
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe);

    match result {
        Ok(file) => {
            drop(file);
            // Failing to remove the probe is harmless; don't fail startup.
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(cause) => Err(DataDirError::NotWritable {
            path: dir.to_path_buf(),
            cause,
        }),
    }
}

/// `true` if `dir` holds a NanoCloud: a `config.toml` or a database.
pub fn holds_nanocloud(dir: &Path) -> bool {
    dir.join(config::CONFIG_FILE_NAME).is_file() || config::db_file(dir).is_file()
}

/// `true` if both paths name the same directory.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Extra advice for the most common causes of failure.
fn hint(path: &Path, err: &io::Error) -> String {
    // systemd sets INVOCATION_ID for every unit it starts.
    let under_systemd = std::env::var_os("INVOCATION_ID").is_some();
    match err.kind() {
        // The unit's ProtectSystem=strict: everything outside its
        // ReadWritePaths= is read-only, whatever the permissions say.
        io::ErrorKind::ReadOnlyFilesystem if under_systemd => format!(
            "\n  hint: the systemd service may write only to the folders in ReadWritePaths= of \
             its unit.\n{}",
            systemd_allow_advice(path, "  ")
        ),
        // ProtectHome=yes hides /home, /root and /run/user from the service.
        io::ErrorKind::PermissionDenied if under_systemd && under_home(path) => format!(
            "\n  hint: the systemd service cannot see the folders in /home unless its unit allows \
             it.\n{}",
            systemd_allow_advice(path, "  ")
        ),
        io::ErrorKind::PermissionDenied => "\n  hint: check the owner and permissions of the \
             directory; with Docker, make sure the mounted volume is writable by the container \
             user"
            .to_owned(),
        _ => String::new(),
    }
}

/// `true` for a path in the folders systemd's `ProtectHome=` hides.
pub fn under_home(path: &Path) -> bool {
    ["/home", "/root", "/run/user"]
        .iter()
        .any(|home| path.starts_with(home))
}

/// How to let the `nanocloud` systemd service write to `dir`, each line
/// starting with `indent`.
pub fn systemd_allow_advice(dir: &Path, indent: &str) -> String {
    let mut lines = vec![
        "To allow it, run `sudo systemctl edit nanocloud` and add:".to_owned(),
        "    [Service]".to_owned(),
        format!("    ReadWritePaths={}", dir.display()),
    ];
    if under_home(dir) {
        lines.push("    ProtectHome=read-only".to_owned());
    }
    if !dir.exists() {
        lines.push(
            "Create the folder first (as the service's user): systemd allows only existing \
             folders."
                .to_owned(),
        );
    }
    lines.push("Then restart it: `sudo systemctl restart nanocloud`".to_owned());
    lines
        .iter()
        .map(|line| format!("{indent}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Overrides;

    #[test]
    fn preparing_the_data_dir_again_keeps_existing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");

        init(&data).unwrap();
        assert!(data.join(config::CONFIG_FILE_NAME).is_file());
        let config = Config::load(&data, Overrides::default()).unwrap();
        assert!(prepare(&config).unwrap().storage_created);
        assert!(config.uploads_dir().is_dir());
        assert!(config.backups_dir().is_dir());

        // A user's edits to config.toml survive a restart.
        std::fs::write(config.config_file(), "port = 9000\n").unwrap();
        init(&data).unwrap();
        assert_eq!(
            std::fs::read_to_string(config.config_file()).unwrap(),
            "port = 9000\n"
        );
        assert!(!prepare(&config).unwrap().storage_created);

        // No probe files left behind.
        let leftovers = std::fs::read_dir(&data)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains("write-test"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn systemd_advice_names_the_folder_to_allow() {
        let tmp = tempfile::tempdir().unwrap();
        let advice = systemd_allow_advice(tmp.path(), "  ");
        assert!(advice.contains(&format!("ReadWritePaths={}", tmp.path().display())));
        assert!(!advice.contains("ProtectHome"));
        assert!(!advice.contains("Create the folder first"));
        assert!(advice.lines().all(|line| line.starts_with("  ")));

        let advice = systemd_allow_advice(Path::new("/home/nobody/no-such-folder"), "");
        assert!(advice.contains("ProtectHome=read-only"));
        assert!(advice.contains("Create the folder first"));
    }

    #[test]
    fn data_dir_can_be_locked_only_once() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");

        let held = lock(&data).unwrap();
        assert!(matches!(lock(&data), Err(DataDirError::Locked(_))));
        drop(held);
        lock(&data).unwrap();
    }

    #[test]
    fn file_in_place_of_directory_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::write(&data, "not a dir").unwrap();
        assert!(matches!(
            init(&data),
            Err(DataDirError::NotADirectory { .. })
        ));
    }
}
