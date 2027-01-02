//! User accounts.

use rusqlite::{Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::{clock, perms::Permissions};

/// What a user may do beyond their permission flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Every permission, plus the admin console.
    Admin,
    User,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::User => "user",
        }
    }

    fn from_db(text: &str) -> rusqlite::Result<Self> {
        match text {
            "admin" => Ok(Role::Admin),
            "user" => Ok(Role::User),
            // The CHECK constraint makes this unreachable short of manual edits.
            other => Err(rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                format!("unknown role {other:?}").into(),
            )),
        }
    }
}

/// A user account (without the password hash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: i64,
    pub username: String,
    pub role: Role,
    pub disabled: bool,
    /// The stored flags. For admins use [`User::effective_permissions`].
    pub permissions: Permissions,
    pub created_at: i64,
    pub last_login_at: Option<i64>,
}

impl User {
    /// What the user may actually do: admins may do everything.
    pub fn effective_permissions(&self) -> Permissions {
        match self.role {
            Role::Admin => Permissions::ALL,
            Role::User => self.permissions,
        }
    }
}

/// Columns read by [`user_from_row`], for use in `SELECT` statements.
/// `u` is the alias the queries give the `users` table.
pub(crate) const USER_COLUMNS: &str = "u.id, u.username, u.role, u.disabled, u.perm_upload, \
     u.perm_rename, u.perm_move, u.perm_delete, u.created_at, u.last_login_at";

/// Reads a [`User`] from the first columns of `row` (see [`USER_COLUMNS`]).
pub(crate) fn user_from_row(row: &Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        id: row.get(0)?,
        username: row.get(1)?,
        role: Role::from_db(&row.get::<_, String>(2)?)?,
        disabled: row.get(3)?,
        permissions: Permissions {
            upload: row.get(4)?,
            rename: row.get(5)?,
            move_: row.get(6)?,
            delete: row.get(7)?,
        },
        created_at: row.get(8)?,
        last_login_at: row.get(9)?,
    })
}

/// A new account.
pub struct NewUser<'a> {
    pub username: &'a str,
    pub password_hash: &'a str,
    pub role: Role,
    pub permissions: Permissions,
}

/// Errors that callers are expected to handle.
#[derive(Debug, thiserror::Error)]
pub enum UserError {
    #[error("the username is already taken")]
    UsernameTaken,

    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

/// Whether at least one admin account exists (i.e. first-run setup is done).
pub fn admin_exists(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM users WHERE role = 'admin')",
        [],
        |row| row.get(0),
    )
}

/// Creates an account and returns its id.
pub fn create(conn: &Connection, user: &NewUser<'_>) -> Result<i64, UserError> {
    let now = clock::now_unix();
    let result = conn.execute(
        "INSERT INTO users (username, password_hash, role, perm_upload, perm_rename,
                            perm_move, perm_delete, created_at, updated_at, password_changed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?8)",
        (
            user.username,
            user.password_hash,
            user.role.as_str(),
            user.permissions.upload,
            user.permissions.rename,
            user.permissions.move_,
            user.permissions.delete,
            now,
        ),
    );
    match result {
        Ok(_) => Ok(conn.last_insert_rowid()),
        Err(err) => Err(unique_violation_as_taken(err)),
    }
}

/// The only unique column is the username, so a uniqueness violation
/// means the name is taken.
fn unique_violation_as_taken(err: rusqlite::Error) -> UserError {
    match err {
        rusqlite::Error::SqliteFailure(ref failure, _)
            if failure.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
        {
            UserError::UsernameTaken
        }
        other => other.into(),
    }
}

/// Looks up an account by name (case-insensitive), with its password hash.
pub fn find_for_login(
    conn: &Connection,
    username: &str,
) -> rusqlite::Result<Option<(User, String)>> {
    conn.query_row(
        &format!("SELECT {USER_COLUMNS}, u.password_hash FROM users u WHERE u.username = ?1"),
        [username],
        |row| Ok((user_from_row(row)?, row.get(10)?)),
    )
    .optional()
}

pub fn find_by_name(conn: &Connection, username: &str) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        &format!("SELECT {USER_COLUMNS} FROM users u WHERE u.username = ?1"),
        [username],
        user_from_row,
    )
    .optional()
}

/// The account `user_id`, if its stored password hash is `password_hash`.
pub fn find_with_password(
    conn: &Connection,
    user_id: i64,
    password_hash: &str,
) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        &format!("SELECT {USER_COLUMNS} FROM users u WHERE u.id = ?1 AND u.password_hash = ?2"),
        (user_id, password_hash),
        user_from_row,
    )
    .optional()
}

pub fn find(conn: &Connection, user_id: i64) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        &format!("SELECT {USER_COLUMNS} FROM users u WHERE u.id = ?1"),
        [user_id],
        user_from_row,
    )
    .optional()
}

/// All accounts, admins first, then by name.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<User>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {USER_COLUMNS} FROM users u
         ORDER BY u.role = 'admin' DESC, u.username COLLATE NOCASE"
    ))?;
    stmt.query_map([], user_from_row)?.collect()
}

/// All admin accounts.
pub fn admins(conn: &Connection) -> rusqlite::Result<Vec<User>> {
    Ok(list(conn)?
        .into_iter()
        .filter(|user| user.role == Role::Admin)
        .collect())
}

/// How many admins can log in. The admin console never lets this drop to
/// zero, so the instance can always be administered from the browser.
pub fn count_enabled_admins(conn: &Connection) -> rusqlite::Result<u32> {
    conn.query_row(
        "SELECT count(*) FROM users WHERE role = 'admin' AND disabled = 0",
        [],
        |row| row.get(0),
    )
}

/// The editable attributes of an account (everything but its name and
/// password).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attributes {
    pub role: Role,
    pub disabled: bool,
    pub permissions: Permissions,
}

impl User {
    pub fn attributes(&self) -> Attributes {
        Attributes {
            role: self.role,
            disabled: self.disabled,
            permissions: self.permissions,
        }
    }
}

/// Replaces an account's role, disabled flag and permissions. Returns
/// `false` if there is no such user.
pub fn update(conn: &Connection, user_id: i64, attrs: &Attributes) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE users SET role = ?2, disabled = ?3, perm_upload = ?4, perm_rename = ?5,
                          perm_move = ?6, perm_delete = ?7, updated_at = ?8
         WHERE id = ?1",
        (
            user_id,
            attrs.role.as_str(),
            attrs.disabled,
            attrs.permissions.upload,
            attrs.permissions.rename,
            attrs.permissions.move_,
            attrs.permissions.delete,
            clock::now_unix(),
        ),
    )?;
    Ok(changed > 0)
}

/// Renames an account. Returns `false` if there is no such user.
pub fn rename(conn: &Connection, user_id: i64, username: &str) -> Result<bool, UserError> {
    let result = conn.execute(
        "UPDATE users SET username = ?2, updated_at = ?3 WHERE id = ?1",
        (user_id, username, clock::now_unix()),
    );
    match result {
        Ok(changed) => Ok(changed > 0),
        Err(err) => Err(unique_violation_as_taken(err)),
    }
}

/// Deletes an account. Its sessions, preferences and unfinished uploads go
/// with it (foreign keys); audit entries keep the name it had. Returns
/// `false` if there is no such user.
pub fn delete(conn: &Connection, user_id: i64) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM users WHERE id = ?1", [user_id])? > 0)
}

/// Replaces a user's password hash. Returns `false` if there is no such user.
pub fn set_password(
    conn: &Connection,
    user_id: i64,
    password_hash: &str,
) -> rusqlite::Result<bool> {
    let now = clock::now_unix();
    let changed = conn.execute(
        "UPDATE users SET password_hash = ?2, password_changed_at = ?3, updated_at = ?3
         WHERE id = ?1",
        (user_id, password_hash, now),
    )?;
    Ok(changed > 0)
}

/// [`set_password`], but only while the stored hash is still `expected`:
/// `false`, and nothing changed, if it is not (or there is no such user).
pub fn replace_password(
    conn: &Connection,
    user_id: i64,
    expected: &str,
    password_hash: &str,
) -> rusqlite::Result<bool> {
    let now = clock::now_unix();
    let changed = conn.execute(
        "UPDATE users SET password_hash = ?3, password_changed_at = ?4, updated_at = ?4
         WHERE id = ?1 AND password_hash = ?2",
        (user_id, expected, password_hash, now),
    )?;
    Ok(changed > 0)
}

/// Records a successful login.
pub fn record_login(conn: &Connection, user_id: i64, at: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE users SET last_login_at = ?2 WHERE id = ?1",
        (user_id, at),
    )?;
    Ok(())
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

    fn new_user<'a>(username: &'a str, role: Role) -> NewUser<'a> {
        NewUser {
            username,
            password_hash: "hash",
            role,
            permissions: Permissions {
                upload: true,
                ..Permissions::default()
            },
        }
    }

    #[test]
    fn a_created_user_can_be_found_for_login() {
        let conn = conn();
        assert!(!admin_exists(&conn).unwrap());

        let id = create(&conn, &new_user("Alice", Role::Admin)).unwrap();
        assert!(admin_exists(&conn).unwrap());

        // Lookup is case-insensitive.
        let (user, hash) = find_for_login(&conn, "alice").unwrap().unwrap();
        assert_eq!(user.id, id);
        assert_eq!(user.username, "Alice");
        assert_eq!(user.role, Role::Admin);
        assert!(user.permissions.upload && !user.permissions.delete);
        assert_eq!(user.effective_permissions(), Permissions::ALL);
        assert_eq!(hash, "hash");

        assert!(find_by_name(&conn, "bob").unwrap().is_none());
    }

    #[test]
    fn usernames_are_unique_ignoring_case() {
        let conn = conn();
        create(&conn, &new_user("alice", Role::User)).unwrap();
        let err = create(&conn, &new_user("ALICE", Role::User)).unwrap_err();
        assert!(matches!(err, UserError::UsernameTaken), "{err}");
    }

    #[test]
    fn list_puts_admins_first() {
        let conn = conn();
        create(&conn, &new_user("zed", Role::User)).unwrap();
        create(&conn, &new_user("root", Role::Admin)).unwrap();
        create(&conn, &new_user("amy", Role::User)).unwrap();
        let names: Vec<String> = list(&conn)
            .unwrap()
            .into_iter()
            .map(|u| u.username)
            .collect();
        assert_eq!(names, ["root", "amy", "zed"]);
        assert_eq!(admins(&conn).unwrap().len(), 1);
    }

    #[test]
    fn changing_a_password_replaces_the_stored_hash() {
        let conn = conn();
        let id = create(&conn, &new_user("alice", Role::User)).unwrap();
        assert!(set_password(&conn, id, "new").unwrap());
        assert_eq!(find_for_login(&conn, "alice").unwrap().unwrap().1, "new");
        assert!(!set_password(&conn, 999, "x").unwrap());
    }

    #[test]
    fn users_can_be_updated_and_deleted() {
        let conn = conn();
        let id = create(&conn, &new_user("alice", Role::User)).unwrap();
        create(&conn, &new_user("root", Role::Admin)).unwrap();
        assert_eq!(count_enabled_admins(&conn).unwrap(), 1);

        let attrs = Attributes {
            role: Role::Admin,
            disabled: true,
            permissions: Permissions::ALL,
        };
        assert!(update(&conn, id, &attrs).unwrap());
        let alice = find(&conn, id).unwrap().unwrap();
        assert_eq!(alice.attributes(), attrs);
        // A disabled admin cannot log in, so it does not count.
        assert_eq!(count_enabled_admins(&conn).unwrap(), 1);

        assert!(rename(&conn, id, "alicia").unwrap());
        assert_eq!(find(&conn, id).unwrap().unwrap().username, "alicia");
        assert!(matches!(
            rename(&conn, id, "ROOT").unwrap_err(),
            UserError::UsernameTaken
        ));

        assert!(delete(&conn, id).unwrap());
        assert!(find(&conn, id).unwrap().is_none());
        assert!(!delete(&conn, id).unwrap());
        assert!(!update(&conn, id, &attrs).unwrap());
    }
}
