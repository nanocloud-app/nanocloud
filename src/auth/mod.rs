//! Authentication: first-run setup token, password hashing (Argon2id),
//! sessions and secure cookies, the per-request [`Principal`], CSRF
//! protection and login throttling.
//!
//! Account rules shared by setup, the CLI and (later) the admin console are
//! defined here too, so every entry point validates names the same way.

pub mod accounts;
pub mod csrf;
pub mod password;
pub mod principal;
pub mod session;
pub mod setup;
pub mod throttle;
pub mod token;

pub use principal::Principal;

/// Longest allowed username, in characters.
pub const USERNAME_MAX_LEN: usize = 32;

/// Checks that a username is acceptable for a new account.
///
/// Usernames are 1–32 characters from `A–Z a–z 0–9 . _ -`, starting with a
/// letter or digit. Uniqueness ignores case (`Alice` and `alice` are the
/// same account), which the database enforces.
pub fn validate_username(name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().count() > USERNAME_MAX_LEN {
        return Err(format!(
            "The username must be 1 to {USERNAME_MAX_LEN} characters long."
        ));
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if !name.chars().all(allowed) {
        return Err("The username may only contain letters, digits, '.', '_' and '-'.".into());
    }
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return Err("The username must start with a letter or digit.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_are_validated() {
        for good in ["admin", "Alice", "bob.smith", "user_2", "a", "x-1"] {
            assert!(validate_username(good).is_ok(), "{good:?}");
        }
        for bad in [
            "",
            " admin",
            "al ice",
            "../x",
            "-x",
            ".hidden",
            "ä",
            &"a".repeat(33),
        ] {
            assert!(validate_username(bad).is_err(), "{bad:?}");
        }
    }
}
