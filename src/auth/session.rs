//! Login sessions and the session cookie.
//!
//! A session is a random 256-bit token sent to the browser as the
//! `nc_session` cookie. The database stores only the token's SHA-256 (see
//! [`super::token`]). A session ends when any of these happens:
//!
//! * it has not been used for [`IDLE_TIMEOUT`] (sliding expiry),
//! * it is older than [`MAX_LIFETIME`] (absolute expiry, even if active),
//! * the user logs out, their password is reset, or the account is disabled.
//!
//! The cookie is `HttpOnly` (scripts cannot read it), `SameSite=Lax` (not
//! sent on cross-site form posts) and `Secure` when the browser connected
//! over HTTPS (see [`cookie_is_secure`]).

use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, header};
use rusqlite::Connection;

use super::token;
use crate::{
    clock,
    config::{Config, CookieSecure},
    db::{
        Db,
        sessions::{self, ActiveSession, NewSession},
        users::{self, User},
    },
    net::Client,
};

/// Name of the session cookie.
pub const COOKIE_NAME: &str = "nc_session";

/// A session unused for this long expires.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// No session lives longer than this, however active.
pub const MAX_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// `last_seen_at` is only updated when it is older than this, so browsing
/// does not cause a database write on every request.
const TOUCH_INTERVAL: i64 = 60;

/// Longest stored `User-Agent`; it is only shown in session lists.
const MAX_USER_AGENT_LEN: usize = 256;

/// A newly created session: the token goes into the cookie.
#[derive(Debug, Clone)]
pub struct Issued {
    pub token: String,
    pub expires_at: i64,
}

/// A request's valid session.
#[derive(Debug, Clone)]
pub struct Current {
    pub session: ActiveSession,
    pub token_hash: [u8; 32],
}

/// Creates a session for `user_id`, inside the caller's transaction (so it
/// commits together with the login or setup that caused it).
pub fn create(
    conn: &Connection,
    user_id: i64,
    client: &Client,
    user_agent: Option<&str>,
) -> rusqlite::Result<Issued> {
    let token = token::generate(token::SESSION_TOKEN_BYTES);
    let now = clock::now_unix();
    let expires_at = now + secs(MAX_LIFETIME);
    let ip = client.ip.map(|ip| ip.to_string());
    let user_agent = user_agent.map(|ua| truncate(ua, MAX_USER_AGENT_LEN));

    sessions::insert(
        conn,
        &NewSession {
            token_hash: &token::hash(&token),
            user_id,
            now,
            expires_at,
            ip: ip.as_deref(),
            user_agent,
        },
    )?;
    Ok(Issued { token, expires_at })
}

/// [`create`] for a login, whose password check took a while: only if the
/// account still exists, is enabled and has the password that was checked
/// (`checked_hash`). Otherwise `None` and no session, so a login under way
/// while the password is reset or the account disabled does not outlive it.
pub fn create_for_login(
    conn: &Connection,
    user_id: i64,
    checked_hash: &str,
    client: &Client,
    user_agent: Option<&str>,
) -> rusqlite::Result<Option<(User, Issued)>> {
    let found = users::find_with_password(conn, user_id, checked_hash)?;
    let Some(user) = found.filter(|user| !user.disabled) else {
        tracing::debug!("no session for account {user_id}: it changed during the login");
        return Ok(None);
    };
    let issued = create(conn, user_id, client, user_agent)?;
    Ok(Some((user, issued)))
}

/// The session with this token hash, if it is valid now: not expired, not
/// idle for too long, and its account enabled.
pub fn find_valid(
    conn: &Connection,
    token_hash: &[u8; 32],
) -> rusqlite::Result<Option<ActiveSession>> {
    let now = clock::now_unix();
    sessions::find_active(conn, token_hash, now, now - secs(IDLE_TIMEOUT))
}

/// Looks up the session named by the request's cookie, if it is valid.
///
/// Also slides the idle timeout forward (at most once per minute).
pub async fn authenticate(db: &Db, headers: &HeaderMap) -> rusqlite::Result<Option<Current>> {
    let Some(token) = token_from_headers(headers) else {
        return Ok(None);
    };
    let token_hash = token::hash(token);

    let found = db.read(move |conn| find_valid(conn, &token_hash)).await?;
    let Some(session) = found else {
        return Ok(None);
    };

    let now = clock::now_unix();
    if now - session.last_seen_at >= TOUCH_INTERVAL {
        db.write(move |tx| sessions::touch(tx, &token_hash, now))
            .await?;
    }
    Ok(Some(Current {
        session,
        token_hash,
    }))
}

/// The session token from the `Cookie` header(s), if it is well-formed.
pub fn token_from_headers(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .map(|(_, value)| value.trim_matches('"'))
        .filter(|value| token::looks_valid(value, token::SESSION_TOKEN_BYTES))
}

/// Whether the session cookie gets the `Secure` attribute.
///
/// `auto` (the default) follows the connection: HTTPS through a trusted
/// reverse proxy → `Secure`. Over plain HTTP the attribute must be
/// left off, or the browser would drop the cookie and login would fail.
pub fn cookie_is_secure(config: &Config, client: &Client) -> bool {
    match config.cookie_secure {
        CookieSecure::Always => true,
        CookieSecure::Never => false,
        CookieSecure::Auto => client.https,
    }
}

/// `Set-Cookie` value that stores a session in the browser until it expires.
pub fn set_cookie(issued: &Issued, secure: bool) -> HeaderValue {
    let max_age = (issued.expires_at - clock::now_unix()).max(0);
    cookie_header(&issued.token, max_age, secure)
}

/// `Set-Cookie` value that removes the session cookie.
pub fn clear_cookie(secure: bool) -> HeaderValue {
    cookie_header("", 0, secure)
}

fn cookie_header(value: &str, max_age: i64, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    let cookie =
        format!("{COOKIE_NAME}={value}; Max-Age={max_age}; Path=/; HttpOnly; SameSite=Lax{secure}");
    HeaderValue::from_str(&cookie).expect("tokens are URL-safe base64")
}

fn secs(duration: Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}

/// Cuts `text` to at most `max` bytes, on a character boundary.
fn truncate(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie_headers(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_static(value));
        headers
    }

    #[test]
    fn session_token_is_found_among_other_cookies() {
        let token = "A".repeat(43);
        let header = format!("theme=dark; {COOKIE_NAME}={token}; other=1");
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(&header).unwrap());
        assert_eq!(token_from_headers(&headers), Some(token.as_str()));

        assert_eq!(
            token_from_headers(&cookie_headers("nc_session=short")),
            None
        );
        assert_eq!(
            token_from_headers(&cookie_headers("x_nc_session=AAAA")),
            None
        );
        assert_eq!(token_from_headers(&HeaderMap::new()), None);
    }

    #[test]
    fn session_cookie_has_the_right_attributes() {
        let issued = Issued {
            token: "tok".into(),
            expires_at: clock::now_unix() + 100,
        };
        let plain = set_cookie(&issued, false);
        let plain = plain.to_str().unwrap();
        assert!(plain.starts_with("nc_session=tok; Max-Age="), "{plain}");
        assert!(plain.contains("HttpOnly") && plain.contains("SameSite=Lax"));
        assert!(!plain.contains("Secure"));
        assert!(
            set_cookie(&issued, true)
                .to_str()
                .unwrap()
                .ends_with("; Secure")
        );
        assert!(clear_cookie(false).to_str().unwrap().contains("Max-Age=0"));
    }

    #[test]
    fn long_text_is_truncated_without_splitting_a_character() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("aé", 2), "a");
    }
}
