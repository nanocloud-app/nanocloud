//! The shared storage space: safe path handling and file operations.
//!
//! The filesystem is the source of truth (nothing about the tree is kept in
//! the database), so files copied in over SSH or SMB show up immediately.
//!
//! * [`resolver`]: client paths → absolute paths, the only way in;
//! * [`sanitize`]: what a file or folder may be called;
//! * [`ops`]: list, create, rename, move, delete;
//! * [`search`]: recursive name search;
//! * [`disk`]: the storage meter;
//! * [`modes`]: the permissions of new files and folders;
//! * [`access`]: whether NanoCloud can work with the existing items;
//! * [`platform`]: OS-specific primitives (no-overwrite rename, space
//!   reservation, folder fsync).
//!
//! Everything here is blocking; the API runs it on Tokio's blocking pool.

pub mod access;
pub mod disk;
pub mod modes;
pub mod ops;
pub mod platform;
pub mod resolver;
pub mod sanitize;
pub mod search;

use std::io;

pub use resolver::{RelPath, Storage};

use crate::error::AppError;

/// Why a file operation failed. The messages are shown to users.
#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("{0}")]
    InvalidPath(String),

    #[error(transparent)]
    InvalidName(#[from] sanitize::NameError),

    #[error("No such file or folder.")]
    NotFound,

    #[error("\"{0}\" is not a folder.")]
    NotAFolder(RelPath),

    #[error("An item named \"{0}\" already exists there.")]
    AlreadyExists(String),

    #[error("A folder cannot be moved into itself.")]
    IntoItself,

    #[error("Moving between different disks is not supported yet.")]
    CrossDevice,

    #[error("The server's file permissions do not allow this.")]
    PermissionDenied,

    #[error("There is not enough free space on the disk.")]
    NoSpace,

    #[error("I/O error")]
    Io(#[source] io::Error),
}

impl FsError {
    /// Classifies an I/O error that happened while working on `path`.
    pub fn from_io(err: io::Error, path: &RelPath) -> Self {
        match err.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            // A path segment that is a file (`a.txt/b`): nothing is there.
            io::ErrorKind::NotADirectory => Self::NotFound,
            io::ErrorKind::AlreadyExists => {
                Self::AlreadyExists(path.name().unwrap_or_default().to_owned())
            }
            io::ErrorKind::CrossesDevices => Self::CrossDevice,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                Self::PermissionDenied
            }
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::NoSpace,
            io::ErrorKind::InvalidFilename => {
                Self::InvalidPath("The filesystem does not accept this name.".into())
            }
            _ => Self::Io(err),
        }
    }

    /// Stable error code, the same one the API uses for this error (see
    /// [`AppError::code`]). Used in per-item results of batch operations.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidPath(_)
            | Self::InvalidName(_)
            | Self::NotAFolder(_)
            | Self::IntoItself => "bad_request",
            Self::NotFound => "not_found",
            Self::AlreadyExists(_) | Self::CrossDevice => "conflict",
            Self::PermissionDenied => "forbidden",
            Self::NoSpace => "insufficient_storage",
            Self::Io(_) => "internal",
        }
    }
}

impl From<FsError> for AppError {
    fn from(err: FsError) -> Self {
        match err {
            FsError::InvalidPath(_)
            | FsError::InvalidName(_)
            | FsError::NotAFolder(_)
            | FsError::IntoItself => AppError::BadRequest(err.to_string()),
            FsError::NotFound => AppError::NotFound(err.to_string()),
            FsError::AlreadyExists(_) | FsError::CrossDevice => AppError::Conflict(err.to_string()),
            FsError::PermissionDenied => AppError::Forbidden(err.to_string()),
            FsError::NoSpace => AppError::InsufficientStorage(err.to_string()),
            FsError::Io(source) => {
                AppError::Internal(anyhow::Error::new(source).context("file operation failed"))
            }
        }
    }
}
