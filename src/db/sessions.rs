//! Login sessions, keyed by the SHA-256 of the cookie token.
//!
//! Timeouts are decided by the caller ([`crate::auth::session`]); this module
//! only stores and queries rows.

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::{
    db::users::{USER_COLUMNS, User, user_from_row},
    hash,
};

/// A new session row.
pub struct NewSession<'a> {
    pub token_hash: &'a [u8; 32],
    pub user_id: i64,
    pub now: i64,
    pub expires_at: i64,
    pub ip: Option<&'a str>,
    pub user_agent: Option<&'a str>,
}

/// A live session together with its (enabled) user.
#[derive(Debug, Clone)]
pub struct ActiveSession {
    pub user: User,
    pub last_seen_at: i64,
    pub expires_at: i64,
}

pub fn insert(conn: &Connection, session: &NewSession<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO sessions (token_hash, user_id, created_at, last_seen_at, expires_at, ip, user_agent)
         VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6)",
        (
            &session.token_hash[..],
            session.user_id,
            session.now,
            session.expires_at,
            session.ip,
            session.user_agent,
        ),
    )?;
    Ok(())
}

/// Finds the session for `token_hash` if it is still valid at `now`: not past
/// its absolute expiry, used since `idle_cutoff`, and its user not disabled.
pub fn find_active(
    conn: &Connection,
    token_hash: &[u8; 32],
    now: i64,
    idle_cutoff: i64,
) -> rusqlite::Result<Option<ActiveSession>> {
    conn.query_row(
        &format!(
            "SELECT {USER_COLUMNS}, s.last_seen_at, s.expires_at
             FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND s.last_seen_at > ?3
               AND u.disabled = 0"
        ),
        (&token_hash[..], now, idle_cutoff),
        |row| {
            Ok(ActiveSession {
                user: user_from_row(row)?,
                last_seen_at: row.get(10)?,
                expires_at: row.get(11)?,
            })
        },
    )
    .optional()
}

/// A session as shown in session lists ("signed in on these devices").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// The token hash in hex: identifies the session in revoke requests.
    /// It cannot be turned back into the token, so it grants no access.
    pub id: String,
    pub user_id: i64,
    pub username: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub expires_at: i64,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

/// Which sessions [`list_active`] returns.
#[derive(Debug, Clone, Copy)]
pub enum Whose {
    Everyone,
    User(i64),
}

/// Sessions still valid at `now` (see [`find_active`]), most recently used
/// first.
pub fn list_active(
    conn: &Connection,
    whose: Whose,
    now: i64,
    idle_cutoff: i64,
) -> rusqlite::Result<Vec<SessionInfo>> {
    let user_id = match whose {
        Whose::Everyone => None,
        Whose::User(id) => Some(id),
    };
    let mut stmt = conn.prepare(
        "SELECT s.token_hash, s.user_id, u.username, s.created_at, s.last_seen_at,
                s.expires_at, s.ip, s.user_agent
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.expires_at > ?1 AND s.last_seen_at > ?2 AND u.disabled = 0
           AND (?3 IS NULL OR s.user_id = ?3)
         ORDER BY s.last_seen_at DESC",
    )?;
    stmt.query_map((now, idle_cutoff, user_id), |row| {
        Ok(SessionInfo {
            id: hash::to_hex(&row.get::<_, Vec<u8>>(0)?),
            user_id: row.get(1)?,
            username: row.get(2)?,
            created_at: row.get(3)?,
            last_seen_at: row.get(4)?,
            expires_at: row.get(5)?,
            ip: row.get(6)?,
            user_agent: row.get(7)?,
        })
    })?
    .collect()
}

/// Marks the session as used at `now` (drives the idle timeout).
pub fn touch(conn: &Connection, token_hash: &[u8; 32], now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET last_seen_at = ?2 WHERE token_hash = ?1",
        (&token_hash[..], now),
    )?;
    Ok(())
}

/// Deletes one session. Returns `false` if it did not exist.
pub fn delete(conn: &Connection, token_hash: &[u8; 32]) -> rusqlite::Result<bool> {
    let deleted = conn.execute(
        "DELETE FROM sessions WHERE token_hash = ?1",
        [&token_hash[..]],
    )?;
    Ok(deleted > 0)
}

/// Deletes one session (an admin revoking it) and returns whose it was, or
/// `None` if it did not exist.
pub fn revoke(conn: &Connection, token_hash: &[u8; 32]) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "DELETE FROM sessions WHERE token_hash = ?1 RETURNING user_id",
        [&token_hash[..]],
        |row| row.get(0),
    )
    .optional()
}

/// Deletes one session if it belongs to `user_id` (revoking one's own
/// session). Returns `false` if there is no such session of that user.
pub fn delete_own(
    conn: &Connection,
    token_hash: &[u8; 32],
    user_id: i64,
) -> rusqlite::Result<bool> {
    let deleted = conn.execute(
        "DELETE FROM sessions WHERE token_hash = ?1 AND user_id = ?2",
        (&token_hash[..], user_id),
    )?;
    Ok(deleted > 0)
}

/// Deletes every session of a user but `keep` (after a password change,
/// the device that made it stays signed in). Returns how many.
pub fn delete_others(conn: &Connection, user_id: i64, keep: &[u8; 32]) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND token_hash != ?2",
        (user_id, &keep[..]),
    )
}

/// Deletes every session of a user (password reset, account disabled).
/// Returns how many were deleted.
pub fn delete_for_user(conn: &Connection, user_id: i64) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM sessions WHERE user_id = ?1", [user_id])
}

/// Deletes sessions that can no longer be used. Returns how many.
pub fn purge_expired(conn: &Connection, now: i64, idle_cutoff: i64) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM sessions WHERE expires_at <= ?1 OR last_seen_at <= ?2",
        (now, idle_cutoff),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::{
            migrate,
            users::{self, NewUser, Role},
        },
        perms::Permissions,
    };

    fn setup() -> (Connection, i64) {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate::run_in_memory(&mut conn);
        let id = users::create(
            &conn,
            &NewUser {
                username: "alice",
                password_hash: "x",
                role: Role::User,
                permissions: Permissions::default(),
            },
        )
        .unwrap();
        (conn, id)
    }

    fn session(token_hash: &[u8; 32], user_id: i64) -> NewSession<'_> {
        NewSession {
            token_hash,
            user_id,
            now: 1000,
            expires_at: 2000,
            ip: Some("10.0.0.1"),
            user_agent: None,
        }
    }

    #[test]
    fn sessions_stay_active_until_they_expire() {
        let (conn, user_id) = setup();
        let token = [7u8; 32];
        insert(&conn, &session(&token, user_id)).unwrap();

        // Valid while within both limits.
        let active = find_active(&conn, &token, 1500, 900).unwrap().unwrap();
        assert_eq!(active.user.username, "alice");
        assert_eq!(active.last_seen_at, 1000);

        // Idle too long, or past the absolute expiry.
        assert!(find_active(&conn, &token, 1500, 1000).unwrap().is_none());
        assert!(find_active(&conn, &token, 2000, 0).unwrap().is_none());

        // Touching extends the idle window.
        touch(&conn, &token, 1400).unwrap();
        assert!(find_active(&conn, &token, 1500, 1000).unwrap().is_some());

        assert!(delete(&conn, &token).unwrap());
        assert!(!delete(&conn, &token).unwrap());
    }

    #[test]
    fn sessions_of_disabled_users_are_not_accepted() {
        let (conn, user_id) = setup();
        let token = [1u8; 32];
        insert(&conn, &session(&token, user_id)).unwrap();
        conn.execute("UPDATE users SET disabled = 1", []).unwrap();
        assert!(find_active(&conn, &token, 1500, 0).unwrap().is_none());
    }

    #[test]
    fn expired_sessions_are_purged_and_a_users_sessions_deleted() {
        let (conn, user_id) = setup();
        insert(&conn, &session(&[1u8; 32], user_id)).unwrap();
        insert(&conn, &session(&[2u8; 32], user_id)).unwrap();
        touch(&conn, &[2u8; 32], 1900).unwrap();

        // Only session 1 has been idle since before 1500.
        assert_eq!(purge_expired(&conn, 1600, 1500).unwrap(), 1);
        assert_eq!(delete_for_user(&conn, user_id).unwrap(), 1);
    }

    #[test]
    fn sessions_can_be_listed_and_revoked_per_user() {
        let (conn, alice) = setup();
        let bob = users::create(
            &conn,
            &NewUser {
                username: "bob",
                password_hash: "x",
                role: Role::User,
                permissions: Permissions::default(),
            },
        )
        .unwrap();
        insert(&conn, &session(&[1u8; 32], alice)).unwrap();
        insert(&conn, &session(&[2u8; 32], alice)).unwrap();
        insert(&conn, &session(&[3u8; 32], bob)).unwrap();
        touch(&conn, &[2u8; 32], 1200).unwrap();

        let all = list_active(&conn, Whose::Everyone, 1500, 0).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].id, hash::to_hex(&[2u8; 32]), "most recent first");
        let mine = list_active(&conn, Whose::User(alice), 1500, 0).unwrap();
        assert!(mine.iter().all(|s| s.username == "alice") && mine.len() == 2);
        // Expired sessions are not listed.
        assert!(
            list_active(&conn, Whose::Everyone, 2500, 0)
                .unwrap()
                .is_empty()
        );

        // Someone else's session cannot be revoked as one's own.
        assert!(!delete_own(&conn, &[3u8; 32], alice).unwrap());
        assert!(delete_own(&conn, &[1u8; 32], alice).unwrap());

        insert(&conn, &session(&[4u8; 32], alice)).unwrap();
        assert_eq!(delete_others(&conn, alice, &[2u8; 32]).unwrap(), 1);
        let left = list_active(&conn, Whose::User(alice), 1500, 0).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, hash::to_hex(&[2u8; 32]));

        assert_eq!(revoke(&conn, &[3u8; 32]).unwrap(), Some(bob));
        assert_eq!(revoke(&conn, &[3u8; 32]).unwrap(), None);
    }

    #[test]
    fn deleting_a_user_deletes_their_sessions() {
        let (conn, user_id) = setup();
        insert(&conn, &session(&[1u8; 32], user_id)).unwrap();
        conn.execute("DELETE FROM users WHERE id = ?1", [user_id])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT count(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }
}
