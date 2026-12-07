//! Security headers added to every response.
//!
//! Handlers may set their own value first (pages send a CSP tailored to
//! their inline scripts, see `web`); these are only defaults.
//!
//! `304 Not Modified` responses get none of them. A browser copies the
//! headers of a 304 onto its cached copy, so a default here would replace
//! the page's or file's own policy, and the cached page would then load
//! under `default-src 'none'`. A 304 has no body, so it needs no
//! protection of its own.

use axum::{
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::Response,
};

/// For responses that are not pages (JSON, files): nothing may be loaded or
/// executed from them, even if a browser is tricked into rendering one.
const DEFAULT_CSP: &str = "default-src 'none'; frame-ancestors 'none'";

const DEFAULTS: &[(HeaderName, &str)] = &[
    // Never guess a content type (e.g. run a text file as a script).
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    // Full URLs (paths of private files) never leak to other sites.
    (header::REFERRER_POLICY, "same-origin"),
    // No framing by other sites (clickjacking). CSP frame-ancestors is the
    // modern equivalent; this covers older browsers.
    (header::X_FRAME_OPTIONS, "DENY"),
    (header::CONTENT_SECURITY_POLICY, DEFAULT_CSP),
];

/// Adds each default header that the response does not already have
/// (except on a `304`, see above).
pub async fn add_headers(mut response: Response) -> Response {
    if response.status() == StatusCode::NOT_MODIFIED {
        return response;
    }
    let headers = response.headers_mut();
    for (name, value) in DEFAULTS {
        if !headers.contains_key(name) {
            headers.insert(name.clone(), HeaderValue::from_static(value));
        }
    }
    response
}
