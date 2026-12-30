//! Password hashing with Argon2id.
//!
//! Parameters are the OWASP recommendation (m = 19 MiB, t = 2, p = 1),
//! which are also the `argon2` crate's defaults. One hash takes about
//! 100–200 ms on a Raspberry Pi 4. Hashes are stored as PHC strings
//! (`$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>`), which carry their own
//! parameters, so the parameters can be raised later without invalidating
//! existing passwords.
//!
//! Hashing is CPU- and memory-heavy, so it runs on the blocking thread pool
//! and at most [`MAX_CONCURRENT`] hashes run at once. A burst of login
//! attempts then queues instead of exhausting a small device's RAM.

use std::sync::OnceLock;

use anyhow::anyhow;
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use tokio::sync::Semaphore;

use crate::auth::token;

/// Shortest accepted new password.
pub const MIN_LEN: usize = 8;
/// Longest accepted password, in bytes. Argon2 accepts any length, but there
/// is no reason to spend effort on megabytes of input.
pub const MAX_LEN: usize = 1024;

/// Argon2 computations allowed at the same time (each needs 19 MiB).
const MAX_CONCURRENT: usize = 2;
static SLOTS: Semaphore = Semaphore::const_new(MAX_CONCURRENT);

/// Checks a new password against the length rules.
pub fn validate_new(password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_LEN {
        return Err(format!(
            "The password must be at least {MIN_LEN} characters long."
        ));
    }
    if password.len() > MAX_LEN {
        return Err(format!(
            "The password must be at most {MAX_LEN} bytes long."
        ));
    }
    Ok(())
}

/// Hashes a password (blocking; use [`hash`] from async code).
pub fn hash_blocking(password: &str) -> anyhow::Result<String> {
    let hash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|err| anyhow!("password hashing failed: {err}"))?;
    Ok(hash.to_string())
}

/// Checks a password against a stored PHC string (blocking).
///
/// An unparsable stored hash counts as "wrong password" (and is logged):
/// it must never let anyone in.
pub fn verify_blocking(password: &str, stored: &str) -> bool {
    let parsed = match PasswordHash::new(stored) {
        Ok(parsed) => parsed,
        Err(err) => {
            tracing::error!("a stored password hash is invalid: {err}");
            return false;
        }
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Hashes a password on the blocking pool.
pub async fn hash(password: String) -> anyhow::Result<String> {
    let _slot = SLOTS.acquire().await.expect("semaphore is never closed");
    tokio::task::spawn_blocking(move || hash_blocking(&password)).await?
}

/// Checks a password on the blocking pool.
///
/// With `stored = None` (no such user) a dummy hash is verified instead, so
/// the response takes as long as for a real account and does not reveal
/// which usernames exist.
pub async fn verify(password: String, stored: Option<String>) -> bool {
    let _slot = SLOTS.acquire().await.expect("semaphore is never closed");
    let result = tokio::task::spawn_blocking(move || match stored {
        Some(stored) => verify_blocking(&password, &stored),
        None => {
            verify_blocking(&password, dummy_hash());
            false
        }
    })
    .await;
    result.unwrap_or(false)
}

/// A hash of a random password nobody knows, computed once.
fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| {
        hash_blocking(&token::generate(16)).expect("hashing a random password cannot fail")
    })
}

/// A random password for accounts created or reset from the command line
/// (22 characters, 128 bits).
pub fn generate() -> String {
    token::generate(16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hashes_are_argon2id_and_verify() {
        let stored = hash_blocking("correct horse").unwrap();
        assert!(
            stored.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{stored}"
        );
        assert!(verify_blocking("correct horse", &stored));
        assert!(!verify_blocking("wrong horse", &stored));
        assert!(!verify_blocking("correct horse", "not a phc string"));
    }

    #[tokio::test]
    async fn verify_without_a_stored_hash_fails() {
        let stored = hash("secret-pass".into()).await.unwrap();
        assert!(verify("secret-pass".into(), Some(stored)).await);
        assert!(!verify("secret-pass".into(), None).await);
    }

    #[test]
    fn new_and_generated_passwords_have_valid_lengths() {
        assert!(validate_new("1234567").is_err());
        assert!(validate_new("12345678").is_ok());
        assert!(validate_new(&"x".repeat(MAX_LEN + 1)).is_err());
        assert_eq!(generate().len(), 22);
    }
}
