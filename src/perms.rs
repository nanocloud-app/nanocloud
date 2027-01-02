//! Permission checks. One place decides whether a principal (admin, user
//! or the public visitor) may change the shared storage.
//!
//! Reading (listing, searching, streaming, downloading) needs no
//! permission: anyone who gets past authentication may do it. Every write
//! needs one [`Perm`], and the global read-only switch turns all writes off
//! for everyone except admins.

use serde::{Deserialize, Serialize};

use crate::{
    auth::{Principal, principal::Caller},
    db::settings,
    error::AppError,
    fs::{FsError, RelPath, sanitize},
    state::AppState,
};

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

    /// No permission at all.
    pub const NONE: Self = Self {
        upload: false,
        rename: false,
        move_: false,
        delete: false,
    };

    /// Whether the flag for `perm` is set.
    pub fn allows(self, perm: Perm) -> bool {
        match perm {
            Perm::Upload => self.upload,
            Perm::Rename => self.rename,
            Perm::Move => self.move_,
            Perm::Delete => self.delete,
        }
    }
}

/// A write operation on the shared storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Perm {
    /// Upload files and create folders.
    Upload,
    Rename,
    Move,
    Delete,
}

impl Perm {
    /// What the operation is called in messages ("You may not *rename*").
    fn verb(self) -> &'static str {
        match self {
            Perm::Upload => "upload or create folders",
            Perm::Rename => "rename items",
            Perm::Move => "move items",
            Perm::Delete => "delete items",
        }
    }
}

/// What a principal may actually do right now: its own permissions, or
/// none while the storage is read-only (admins are exempt).
pub fn effective(principal: &Principal, read_only: bool) -> Permissions {
    if read_only && !principal.is_admin() {
        Permissions::NONE
    } else {
        principal.permissions()
    }
}

/// Decides whether `principal` may perform `perm`. Pure, so the whole
/// matrix is unit-tested; handlers use [`require`].
pub fn check(principal: &Principal, read_only: bool, perm: Perm) -> Result<(), AppError> {
    if effective(principal, read_only).allows(perm) {
        return Ok(());
    }
    let message = if read_only && !principal.is_admin() {
        "The storage is in read-only mode.".to_owned()
    } else if matches!(principal, Principal::Public(_)) {
        format!("Log in to {}.", perm.verb())
    } else {
        format!("You are not allowed to {}.", perm.verb())
    };
    Err(AppError::Forbidden(message))
}

/// [`check`] for the caller as they are now, with the current read-only
/// setting: call it when the request's body has arrived. Returns who acts;
/// fails with `401` or `403`.
pub async fn require(state: &AppState, caller: Caller, perm: Perm) -> Result<Principal, AppError> {
    state
        .db
        .read(move |conn| {
            let principal = caller.current(conn)?;
            check(&principal, settings::READ_ONLY.get(conn)?, perm)?;
            Ok(principal)
        })
        .await
}

/// The global read-only switch.
pub async fn read_only(state: &AppState) -> Result<bool, AppError> {
    let read_only = state.db.read(|conn| settings::READ_ONLY.get(conn)).await?;
    Ok(read_only)
}

/// Hidden items (dot-files such as `.git`) exist only for admins: for
/// everyone else they are not found, so their names do not leak.
pub fn check_visible(principal: &Principal, path: &RelPath) -> Result<(), FsError> {
    if path.is_hidden() && !principal.is_admin() {
        return Err(FsError::NotFound);
    }
    Ok(())
}

/// Only admins may give items hidden names (which would make them vanish
/// for everyone else).
pub fn check_new_name_visible(principal: &Principal, name: &str) -> Result<(), AppError> {
    if sanitize::is_hidden_name(name) && !principal.is_admin() {
        return Err(AppError::BadRequest(
            "Names starting with a dot are reserved for admins.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::users::{Role, User};

    fn user(role: Role, permissions: Permissions) -> Principal {
        Principal::from_user(User {
            id: 1,
            username: "u".into(),
            role,
            disabled: false,
            permissions,
            created_at: 0,
            last_login_at: None,
        })
    }

    const RENAME_ONLY: Permissions = Permissions {
        rename: true,
        ..Permissions::NONE
    };
    const PERMS: [Perm; 4] = [Perm::Upload, Perm::Rename, Perm::Move, Perm::Delete];

    #[test]
    fn permissions_by_role_and_read_only_mode() {
        let admin = user(Role::Admin, Permissions::NONE);
        let limited = user(Role::User, RENAME_ONLY);
        let public = Principal::Public(RENAME_ONLY);
        for read_only in [false, true] {
            for perm in PERMS {
                assert!(
                    check(&admin, read_only, perm).is_ok(),
                    "admins may do everything"
                );
                let granted = perm == Perm::Rename && !read_only;
                assert_eq!(
                    check(&limited, read_only, perm).is_ok(),
                    granted,
                    "{perm:?}"
                );
                assert_eq!(check(&public, read_only, perm).is_ok(), granted, "{perm:?}");
            }
        }
        assert_eq!(effective(&limited, true), Permissions::NONE);
        assert_eq!(effective(&admin, true), Permissions::ALL);
    }

    #[test]
    fn refusal_messages_explain_why() {
        let message = |principal: &Principal, read_only| {
            check(principal, read_only, Perm::Delete)
                .unwrap_err()
                .to_string()
        };
        let public = Principal::Public(Permissions::NONE);
        let limited = user(Role::User, RENAME_ONLY);
        assert_eq!(message(&public, false), "Log in to delete items.");
        assert_eq!(
            message(&limited, false),
            "You are not allowed to delete items."
        );
        assert_eq!(message(&limited, true), "The storage is in read-only mode.");
    }

    #[test]
    fn only_admins_can_see_hidden_items() {
        let admin = user(Role::Admin, Permissions::NONE);
        let limited = user(Role::User, Permissions::ALL);
        let hidden = RelPath::parse("a/.git/config").unwrap();
        assert!(check_visible(&admin, &hidden).is_ok());
        assert!(matches!(
            check_visible(&limited, &hidden),
            Err(FsError::NotFound)
        ));
        assert!(check_visible(&limited, &RelPath::parse("a/b").unwrap()).is_ok());
        assert!(check_new_name_visible(&admin, ".env").is_ok());
        assert!(check_new_name_visible(&limited, ".env").is_err());
    }
}
