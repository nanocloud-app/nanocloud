//! `manifest.json`: what a backup contains and where it came from.
//!
//! The manifest is what a restore checks before it changes anything: the
//! format and schema versions decide whether this binary can use the
//! backup, the directories show whether it comes from another place or
//! machine, and the checksums catch a damaged file.

use serde::{Deserialize, Serialize};

use crate::{
    clock,
    config::Config,
    version::{self, InstallType},
};

/// The archive layout this version writes and reads. Raised only when an
/// older NanoCloud could no longer read a new backup correctly.
pub const FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    /// The archive layout, [`FORMAT`] when written by this version.
    pub format: u32,
    /// The NanoCloud version that made the backup.
    pub version: String,
    /// The database's schema version.
    pub schema: u32,
    /// The platform of the NanoCloud that made it, e.g. `linux-arm64`.
    pub platform: String,
    pub install: InstallType,
    /// Unix time (seconds, UTC).
    pub created_at: i64,
    pub origin: Origin,
    /// The data directory, as an absolute path on the machine that made it.
    pub data_dir: String,
    /// The storage directory, as an absolute path on that machine.
    pub storage_dir: String,
    /// The files in the archive, besides the manifest.
    pub files: Vec<FileEntry>,
}

/// Who made the backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "lowercase")]
pub enum Origin {
    /// `nanocloud backup` on the host.
    Cli,
    /// An admin, through the API.
    Admin { user: String },
}

/// One file in the archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// The entry name, which is also the file name in the data directory.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// SHA-256 of the content, lowercase hex.
    pub sha256: String,
}

impl Manifest {
    /// The manifest of a backup made now, by this binary, of the
    /// installation `config` describes. `files` is filled in as they are
    /// written.
    pub fn new(config: &Config, schema: u32, origin: Origin) -> Self {
        let absolute = |path: &std::path::Path| {
            std::path::absolute(path)
                .unwrap_or_else(|_| path.to_path_buf())
                .to_string_lossy()
                .into_owned()
        };
        Self {
            format: FORMAT,
            version: version::VERSION.to_owned(),
            schema,
            platform: version::platform(),
            install: version::install_type(),
            created_at: clock::now_unix(),
            origin,
            data_dir: absolute(&config.data_dir),
            storage_dir: absolute(&config.storage_dir),
            files: Vec::new(),
        }
    }

    /// The entry for the file `name`, if the backup contains it.
    pub fn file(&self, name: &str) -> Option<&FileEntry> {
        self.files.iter().find(|file| file.name == name)
    }
}
