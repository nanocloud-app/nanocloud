//! Cross-site request forgery (CSRF) protection.
//!
//! A malicious page in the user's browser can make it send requests to
//! NanoCloud *with the user's cookie*. `SameSite=Lax` already stops cookies
//! on cross-site `POST`s in modern browsers; this check is the second layer,
//! and also covers same-*site* attackers (another app on a sibling
//! subdomain) and older browsers.
//!
//! For state-changing methods (anything but `GET`, `HEAD`, `OPTIONS`):
//!
//! 1. If the browser sent `Sec-Fetch-Site` (all current browsers do), it
//!    must be `same-origin` or `none` (typed into the address bar / a
//!    bookmark).
//! 2. Otherwise, if it sent `Origin`, that origin's host must be the host
//!    the request was addressed to.
//! 3. A request with neither header did not come from a browser page (for
//!    example `curl` or a script), so cookie-riding is not possible: allowed.

use std::net::SocketAddr;

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, Method, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::{error::AppError, net, state::AppState};

/// Middleware that rejects cross-site state-changing requests with `403`.
pub async fn middleware(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if is_safe_method(request.method()) {
        return next.run(request).await;
    }
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip());
    let behind_proxy = peer.is_some_and(|ip| net::is_trusted(ip, &state.config.trusted_proxies));

    match check(request.headers(), behind_proxy) {
        Ok(()) => next.run(request).await,
        Err(reason) => {
            tracing::warn!(
                "blocked a cross-site {} {}: {reason}",
                request.method(),
                request.uri().path()
            );
            AppError::Forbidden("Cross-site requests are not allowed.".into()).into_response()
        }
    }
}

fn is_safe_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Decides whether a state-changing request may proceed. `behind_proxy`
/// says whether `X-Forwarded-Host` may be believed.
fn check(headers: &HeaderMap, behind_proxy: bool) -> Result<(), &'static str> {
    if let Some(site) = headers.get("sec-fetch-site") {
        return match site.as_bytes() {
            b"same-origin" | b"none" => Ok(()),
            _ => Err("Sec-Fetch-Site is not same-origin"),
        };
    }

    let Some(origin) = headers.get(header::ORIGIN) else {
        return Ok(()); // not sent by a web page
    };
    let origin = origin.to_str().map_err(|_| "unreadable Origin")?;
    // "null" is sent by sandboxed frames and some redirects: never trusted.
    let origin_host = origin
        .split_once("://")
        .map(|(_, host)| host)
        .ok_or("opaque Origin")?;

    let forwarded_host = behind_proxy
        .then(|| headers.get("x-forwarded-host"))
        .flatten();
    let request_host = forwarded_host
        .or_else(|| headers.get(header::HOST))
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .ok_or("no Host header")?;

    if origin_host.eq_ignore_ascii_case(request_host) {
        Ok(())
    } else {
        Err("Origin does not match Host")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn sec_fetch_site_overrides_a_matching_origin() {
        assert!(check(&headers(&[("sec-fetch-site", "same-origin")]), false).is_ok());
        assert!(check(&headers(&[("sec-fetch-site", "none")]), false).is_ok());
        assert!(check(&headers(&[("sec-fetch-site", "same-site")]), false).is_err());
        assert!(check(&headers(&[("sec-fetch-site", "cross-site")]), false).is_err());
        // Even with a matching Origin.
        let cross = headers(&[
            ("sec-fetch-site", "cross-site"),
            ("origin", "http://nas:8080"),
            ("host", "nas:8080"),
        ]);
        assert!(check(&cross, false).is_err());
    }

    #[test]
    fn a_foreign_origin_is_refused() {
        let same = headers(&[("origin", "http://nas:8080"), ("host", "nas:8080")]);
        assert!(check(&same, false).is_ok());
        let other = headers(&[("origin", "http://evil.example"), ("host", "nas:8080")]);
        assert!(check(&other, false).is_err());
        let port = headers(&[("origin", "http://nas:9999"), ("host", "nas:8080")]);
        assert!(check(&port, false).is_err());
        let null = headers(&[("origin", "null"), ("host", "nas:8080")]);
        assert!(check(&null, false).is_err());
    }

    #[test]
    fn forwarded_host_is_used_only_from_a_trusted_proxy() {
        let proxied = headers(&[
            ("origin", "https://cloud.example.com"),
            ("host", "127.0.0.1:8080"),
            ("x-forwarded-host", "cloud.example.com"),
        ]);
        assert!(check(&proxied, true).is_ok());
        assert!(check(&proxied, false).is_err());
    }

    #[test]
    fn requests_without_browser_headers_are_allowed() {
        assert!(check(&HeaderMap::new(), false).is_ok());
    }
}
