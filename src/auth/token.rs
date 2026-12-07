//! Random secret tokens (session cookies, setup token) and how they are
//! stored: only a SHA-256 of a token is ever written to the database, so a
//! leaked database or backup does not reveal usable tokens.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

use crate::hash;

/// Bytes of randomness in a session token (256 bits).
pub const SESSION_TOKEN_BYTES: usize = 32;

/// Returns `bytes` random bytes from the operating system, as URL-safe
/// base64 without padding (safe in cookies and URLs as-is).
pub fn generate(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    // Without an OS random source nothing secure can be done; this only
    // fails on badly broken systems.
    getrandom::fill(&mut buf).expect("the operating system's random number generator failed");
    URL_SAFE_NO_PAD.encode(buf)
}

/// The at-rest form of a token.
pub fn hash(token: &str) -> [u8; 32] {
    hash::sha256(token.as_bytes())
}

/// Length of the text form of a token with `bytes` bytes of randomness.
pub const fn encoded_len(bytes: usize) -> usize {
    (bytes * 4).div_ceil(3)
}

/// Whether `text` could be a token of `bytes` bytes. Used to reject junk
/// cookies without a database lookup.
pub fn looks_valid(text: &str, bytes: usize) -> bool {
    text.len() == encoded_len(bytes)
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_well_formed() {
        let a = generate(SESSION_TOKEN_BYTES);
        let b = generate(SESSION_TOKEN_BYTES);
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert!(looks_valid(&a, SESSION_TOKEN_BYTES));
        assert!(!looks_valid("short", SESSION_TOKEN_BYTES));
        assert!(!looks_valid(&format!("{}!", &a[..42]), SESSION_TOKEN_BYTES));
        assert_ne!(hash(&a), hash(&b));
    }
}
