//! Creating and checking the on-disk layout:
//!
//! ```text
//! data/
//! ├── config.toml                 generated with commented defaults
//! ├── nanocloud.db                (created by the database layer)
//! ├── backups/
//! └── storage/                    the shared space (can live elsewhere)
//!     └── .nanocloud/uploads/     in-progress uploads
//! ```
//!
//! Every step is idempotent, so running it on every start is safe.

use std::{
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
    #[error("cannot create directory {path}: {cause}{hint}", hint = hint(cause))]
    Create { path: PathBuf, cause: io::Error },

    #[error("directory {path} is not writable: {cause}{hint}", hint = hint(cause))]
    NotWritable { path: PathBuf, cause: io::Error },

    #[error("{path} exists but is not a directory")]
    NotADirectory { path: PathBuf },

    #[error("cannot write {path}: {cause}")]
    WriteFile { path: PathBuf, cause: io::Error },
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

/// Extra advice for the most common cause of failure.
fn hint(err: &io::Error) -> &'static str {
    if err.kind() == io::ErrorKind::PermissionDenied {
        "\n  hint: check the owner and permissions of the directory; with Docker, \
         make sure the mounted volume is writable by the container user"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Overrides;

    #[test]
    fn init_and_prepare_are_idempotent() {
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
