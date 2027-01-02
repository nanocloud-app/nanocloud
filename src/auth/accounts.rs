//! Account management: the rules behind the admin console's Users tab, and
//! behind users changing their own password.
//!
//! Every function runs inside the caller's write transaction and records
//! its audit entry there too, so a change and its log entry are committed
//! together, or neither is. Two rules keep the instance manageable from the
//! browser:
//!
//! * admins cannot disable, demote or delete **themselves** (so nobody
//!   locks themselves out by accident);
//! * at least one **enabled admin** always remains. With the first rule
//!   this cannot be broken from the console, but it is checked after every
//!   change anyway, so a future code path cannot break it either.

use std::net::IpAddr;

use rusqlite::Connection;
use serde_json::json;

use super::{principal::SignedIn, validate_username};
use crate::{
    db::{
        audit::{self, Action, Actor, Entry},
        sessions,
        users::{self, Attributes, NewUser, Role, User, UserError},
    },
    error::{AppError, AppResult},
    perms::Permissions,
};

/// The admin making a change, and from where (for the audit log).
#[derive(Debug, Clone, Copy)]
pub struct Acting<'a> {
    pub admin: &'a User,
    pub ip: Option<IpAddr>,
}

impl Acting<'_> {
    fn record(
        &self,
        conn: &Connection,
        action: Action,
        target: &str,
        detail: serde_json::Value,
    ) -> rusqlite::Result<()> {
        audit::record(
            conn,
            &Entry::new(Actor::of(self.admin), action)
                .ip(self.ip)
                .target(target)
                .detail(detail),
        )
    }
}

/// A new account, as requested by an admin.
#[derive(Debug, Clone)]
pub struct NewAccount<'a> {
    pub username: &'a str,
    pub password_hash: &'a str,
    pub role: Role,
    pub permissions: Permissions,
}

/// Creates an account.
pub fn create(conn: &Connection, by: Acting<'_>, account: &NewAccount<'_>) -> AppResult<User> {
    validate_username(account.username).map_err(AppError::BadRequest)?;
    let id = users::create(
        conn,
        &NewUser {
            username: account.username,
            password_hash: account.password_hash,
            role: account.role,
            permissions: account.permissions,
        },
    )
    .map_err(name_taken_as_conflict)?;
    let user = find(conn, id)?;
    by.record(
        conn,
        Action::UserCreated,
        &user.username,
        json!({ "role": user.role, "permissions": user.permissions }),
    )?;
    Ok(user)
}

/// Changes to an account. `None` leaves that attribute as it is.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub username: Option<String>,
    pub role: Option<Role>,
    pub disabled: Option<bool>,
    pub permissions: Option<Permissions>,
}

/// Applies `changes` to account `id` and returns it as it is now.
///
/// Disabling an account ends its sessions at once. Changed permissions and
/// roles need no such step: every request reads them afresh.
pub fn update(conn: &Connection, by: Acting<'_>, id: i64, changes: &Changes) -> AppResult<User> {
    let before = find(conn, id)?;
    if id == by.admin.id {
        if changes.role == Some(Role::User) {
            return Err(AppError::Forbidden(
                "You cannot remove your own administrator role. Ask another administrator.".into(),
            ));
        }
        if changes.disabled == Some(true) {
            return Err(AppError::Forbidden(
                "You cannot disable your own account.".into(),
            ));
        }
    }

    if let Some(name) = &changes.username
        && *name != before.username
    {
        validate_username(name).map_err(AppError::BadRequest)?;
        users::rename(conn, id, name).map_err(name_taken_as_conflict)?;
    }
    let attributes = Attributes {
        role: changes.role.unwrap_or(before.role),
        disabled: changes.disabled.unwrap_or(before.disabled),
        permissions: changes.permissions.unwrap_or(before.permissions),
    };
    if attributes != before.attributes() {
        users::update(conn, id, &attributes)?;
    }
    ensure_an_admin_remains(conn)?;
    if attributes.disabled && !before.disabled {
        sessions::delete_for_user(conn, id)?;
    }

    let after = find(conn, id)?;
    if after != before {
        by.record(
            conn,
            Action::UserUpdated,
            &before.username,
            describe_changes(&before, &after),
        )?;
    }
    Ok(after)
}

/// Deletes account `id` and returns what it was.
pub fn delete(conn: &Connection, by: Acting<'_>, id: i64) -> AppResult<User> {
    if id == by.admin.id {
        return Err(AppError::Forbidden(
            "You cannot delete your own account.".into(),
        ));
    }
    let user = find(conn, id)?;
    users::delete(conn, id)?;
    ensure_an_admin_remains(conn)?;
    by.record(
        conn,
        Action::UserDeleted,
        &user.username,
        json!({ "role": user.role }),
    )?;
    Ok(user)
}

/// Sets a new password for account `id` and ends its sessions (all of
/// them, except the admin's own current one when resetting their own).
pub fn reset_password(
    conn: &Connection,
    by: Acting<'_>,
    id: i64,
    password_hash: &str,
    current_session: &[u8; 32],
) -> AppResult<User> {
    let user = find(conn, id)?;
    users::set_password(conn, id, password_hash)?;
    let revoked = if id == by.admin.id {
        sessions::delete_others(conn, id, current_session)?
    } else {
        sessions::delete_for_user(conn, id)?
    };
    by.record(
        conn,
        Action::PasswordReset,
        &user.username,
        json!({ "sessionsRevoked": revoked }),
    )?;
    Ok(user)
}

/// Stores a user's own new password and ends their other sessions.
///
/// `confirmed` is the stored hash the current password was checked against.
/// Checking and hashing take a while, so this happens only if the session is
/// still valid (`401` otherwise) and `confirmed` still is the password:
/// `false`, and nothing written, if the password has been changed meanwhile.
pub fn change_own_password(
    conn: &Connection,
    signed_in: &SignedIn,
    ip: Option<IpAddr>,
    confirmed: &str,
    password_hash: &str,
) -> AppResult<bool> {
    let user = signed_in.recheck(conn)?;
    if !users::replace_password(conn, user.id, confirmed, password_hash)? {
        tracing::debug!(
            "password change for {} dropped: the password changed meanwhile",
            user.username
        );
        return Ok(false);
    }
    let revoked = sessions::delete_others(conn, user.id, &signed_in.token_hash)?;
    audit::record(
        conn,
        &Entry::new(Actor::of(&user), Action::PasswordChanged)
            .ip(ip)
            .detail(json!({ "sessionsRevoked": revoked })),
    )?;
    Ok(true)
}

/// Ends every session of account `id`. Returns how many there were.
pub fn revoke_sessions(
    conn: &Connection,
    by: Acting<'_>,
    id: i64,
    current_session: &[u8; 32],
) -> AppResult<usize> {
    let user = find(conn, id)?;
    // An admin signing out their own devices stays signed in here.
    let revoked = if id == by.admin.id {
        sessions::delete_others(conn, id, current_session)?
    } else {
        sessions::delete_for_user(conn, id)?
    };
    by.record(
        conn,
        Action::SessionsRevoked,
        &user.username,
        json!({ "count": revoked }),
    )?;
    Ok(revoked)
}

/// Account `id`, or `404`.
pub fn find(conn: &Connection, id: i64) -> AppResult<User> {
    users::find(conn, id)?.ok_or_else(|| AppError::NotFound("No such user.".into()))
}

/// Fails (so the transaction rolls back) if no enabled admin is left.
fn ensure_an_admin_remains(conn: &Connection) -> AppResult<()> {
    if users::count_enabled_admins(conn)? == 0 {
        return Err(AppError::Conflict(
            "At least one enabled administrator must remain.".into(),
        ));
    }
    Ok(())
}

fn name_taken_as_conflict(err: UserError) -> AppError {
    match err {
        UserError::UsernameTaken => AppError::Conflict("That username is already taken.".into()),
        UserError::Sqlite(err) => err.into(),
    }
}

/// The audit detail of an update: each changed attribute, old and new.
fn describe_changes(before: &User, after: &User) -> serde_json::Value {
    let mut detail = serde_json::Map::new();
    if before.username != after.username {
        detail.insert("username".into(), json!([before.username, after.username]));
    }
    if before.role != after.role {
        detail.insert("role".into(), json!([before.role, after.role]));
    }
    if before.disabled != after.disabled {
        detail.insert("disabled".into(), json!(after.disabled));
    }
    if before.permissions != after.permissions {
        detail.insert(
            "permissions".into(),
            json!([before.permissions, after.permissions]),
        );
    }
    detail.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate;

    fn conn() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate::run_in_memory(&mut conn);
        conn
    }

    fn account(conn: &Connection, by: Acting<'_>, name: &str, role: Role) -> User {
        create(
            conn,
            by,
            &NewAccount {
                username: name,
                password_hash: "x",
                role,
                permissions: Permissions::NONE,
            },
        )
        .unwrap()
    }

    /// The first admin, created as setup would.
    fn root(conn: &Connection) -> User {
        let id = users::create(
            conn,
            &NewUser {
                username: "root",
                password_hash: "x",
                role: Role::Admin,
                permissions: Permissions::ALL,
            },
        )
        .unwrap();
        users::find(conn, id).unwrap().unwrap()
    }

    #[test]
    fn admins_cannot_demote_disable_or_delete_themselves() {
        let conn = conn();
        let root = root(&conn);
        let by = Acting {
            admin: &root,
            ip: None,
        };
        for changes in [
            Changes {
                role: Some(Role::User),
                ..Changes::default()
            },
            Changes {
                disabled: Some(true),
                ..Changes::default()
            },
        ] {
            let err = update(&conn, by, root.id, &changes).unwrap_err();
            assert!(matches!(err, AppError::Forbidden(_)), "{err}");
        }
        assert!(matches!(
            delete(&conn, by, root.id).unwrap_err(),
            AppError::Forbidden(_)
        ));
        // Renaming oneself is fine.
        let renamed = update(
            &conn,
            by,
            root.id,
            &Changes {
                username: Some("boss".into()),
                ..Changes::default()
            },
        )
        .unwrap();
        assert_eq!(renamed.username, "boss");
    }

    #[test]
    fn the_last_enabled_admin_cannot_be_removed() {
        let conn = conn();
        let root = root(&conn);
        let by = Acting {
            admin: &root,
            ip: None,
        };
        // A second admin acting on root: allowed while another admin is left.
        let other = account(&conn, by, "other", Role::Admin);
        let by_other = Acting {
            admin: &other,
            ip: None,
        };
        update(
            &conn,
            by_other,
            root.id,
            &Changes {
                disabled: Some(true),
                ..Changes::default()
            },
        )
        .unwrap();
        // Now `other` is the only enabled admin; root is disabled. Making
        // root an ordinary user is still fine (`other` remains).
        update(
            &conn,
            by_other,
            root.id,
            &Changes {
                role: Some(Role::User),
                ..Changes::default()
            },
        )
        .unwrap();
        // The guard itself, as if `other` were demoted by someone else.
        users::update(
            &conn,
            other.id,
            &Attributes {
                role: Role::User,
                ..other.attributes()
            },
        )
        .unwrap();
        assert!(matches!(
            ensure_an_admin_remains(&conn).unwrap_err(),
            AppError::Conflict(_)
        ));
    }

    #[test]
    fn disabling_ends_sessions_and_changes_are_audited() {
        let conn = conn();
        let root = root(&conn);
        let by = Acting {
            admin: &root,
            ip: None,
        };
        let alice = account(&conn, by, "alice", Role::User);
        sessions::insert(
            &conn,
            &sessions::NewSession {
                token_hash: &[7u8; 32],
                user_id: alice.id,
                now: 1,
                expires_at: i64::MAX,
                ip: None,
                user_agent: None,
            },
        )
        .unwrap();

        let after = update(
            &conn,
            by,
            alice.id,
            &Changes {
                disabled: Some(true),
                permissions: Some(Permissions::ALL),
                ..Changes::default()
            },
        )
        .unwrap();
        assert!(after.disabled && after.permissions == Permissions::ALL);
        assert_eq!(
            sessions::delete_for_user(&conn, alice.id).unwrap(),
            0,
            "already gone"
        );

        let log = audit::query(
            &conn,
            &audit::Filter {
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(log[0].action, "user.update");
        assert_eq!(log[0].target.as_deref(), Some("alice"));
        assert_eq!(log[1].action, "user.create");

        // A taken name is a conflict; an invalid one a bad request.
        let rename = |name: &str| {
            update(
                &conn,
                by,
                alice.id,
                &Changes {
                    username: Some(name.into()),
                    ..Changes::default()
                },
            )
        };
        assert!(matches!(rename("ROOT").unwrap_err(), AppError::Conflict(_)));
        assert!(matches!(
            rename("bad name").unwrap_err(),
            AppError::BadRequest(_)
        ));
        assert!(matches!(
            find(&conn, 999).unwrap_err(),
            AppError::NotFound(_)
        ));
    }
}
