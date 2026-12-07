//! Permission checks. A single function decides whether a principal
//! (admin, user or the public visitor) may perform an operation.
//!
//! The checks themselves are implemented in milestone M4 (see plan.md);
//! M3 only defines the permission flags.

use serde::{Deserialize, Serialize};

/// Write permissions on the shared storage. Viewing, streaming and
/// downloading need no flag: every principal may do them.
///
/// Admins implicitly have every permission, whatever is stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    /// Upload files and create folders.
    pub upload: bool,
    pub rename: bool,
    /// Move items to another folder (`move` is a Rust keyword).
    #[serde(rename = "move")]
    pub move_: bool,
    pub delete: bool,
}

impl Permissions {
    /// Every permission.
    pub const ALL: Self = Self {
        upload: true,
        rename: true,
        move_: true,
        delete: true,
    };
}
