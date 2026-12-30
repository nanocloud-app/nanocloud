//! First-run setup: creating the first administrator.
//!
//! While no admin exists, anyone who can reach the server could claim it.
//! To prevent a LAN neighbour from doing so, setup requires a one-time
//! **setup token** that is only shown to whoever can see the server's
//! console (or run `nanocloud admin setup-token` on the host).
//!
//! * A fresh token is issued on every start while no admin exists, and by
//!   `nanocloud admin setup-token`. Each issue replaces the previous one.
//! * Only the token's hash is stored (setting `setup_token_hash`).
//! * The token is deleted in the same transaction that creates the admin,
//!   so it works exactly once.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::Connection;

use super::token;
use crate::{
    db::{Db, settings, users},
    hash,
};

/// Bytes of randomness in a setup token (128 bits, 22 characters).
const SETUP_TOKEN_BYTES: usize = 16;

/// Issues a new setup token, replacing any previous one, and returns it.
pub fn issue(conn: &Connection) -> rusqlite::Result<String> {
    let token = token::generate(SETUP_TOKEN_BYTES);
    settings::SETUP_TOKEN_HASH.set(conn, &Some(hash::to_hex(&token::hash(&token))))?;
    Ok(token)
}

/// Issues a token if setup is still pending (no admin exists).
pub fn issue_if_pending(conn: &Connection) -> rusqlite::Result<Option<String>> {
    if users::admin_exists(conn)? {
        return Ok(None);
    }
    issue(conn).map(Some)
}

/// Whether `token` is the current setup token.
///
/// Comparing hashes (not the tokens themselves) means the comparison's
/// timing reveals nothing useful about the real token.
pub fn token_matches(conn: &Connection, token: &str) -> rusqlite::Result<bool> {
    let Some(stored) = settings::SETUP_TOKEN_HASH.get(conn)? else {
        return Ok(false);
    };
    Ok(token::looks_valid(token, SETUP_TOKEN_BYTES) && hash::to_hex(&token::hash(token)) == stored)
}

/// Invalidates the setup token (called when the admin is created).
pub fn consume(conn: &Connection) -> rusqlite::Result<()> {
    settings::SETUP_TOKEN_HASH.set(conn, &None)
}

/// Remembers whether setup is done, so the page gate does not query the
/// database on every request.
///
/// Once an admin exists it is never undone (the last admin cannot be
/// deleted), so only `false` needs re-checking: an admin may have been
/// created meanwhile, possibly by `nanocloud admin create` in another
/// process.
#[derive(Debug, Default)]
pub struct SetupStatus {
    done: AtomicBool,
}

impl SetupStatus {
    pub fn new(done: bool) -> Self {
        Self {
            done: AtomicBool::new(done),
        }
    }

    pub async fn is_done(&self, db: &Db) -> rusqlite::Result<bool> {
        if self.done.load(Ordering::Relaxed) {
            return Ok(true);
        }
        let done = db.read(users::admin_exists).await?;
        if done {
            self.mark_done();
        }
        Ok(done)
    }

    pub fn mark_done(&self) {
        self.done.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate;

    #[test]
    fn setup_token_works_until_reissued_or_consumed() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate::run_in_memory(&mut conn);

        assert!(!token_matches(&conn, "anything").unwrap());
        let first = issue_if_pending(&conn).unwrap().expect("no admin yet");
        assert!(token_matches(&conn, &first).unwrap());

        // Re-issuing invalidates the previous token.
        let second = issue(&conn).unwrap();
        assert!(!token_matches(&conn, &first).unwrap());
        assert!(token_matches(&conn, &second).unwrap());

        consume(&conn).unwrap();
        assert!(!token_matches(&conn, &second).unwrap());
    }
}
