//! Conditional requests (RFC 9110 §13): `ETag`, `Last-Modified`,
//! `If-None-Match`, `If-Modified-Since` and `If-Range`.
//!
//! They make revisits cheap (a `304` instead of the file) and keep resumed
//! downloads correct: a download that continues with a `Range` sends
//! `If-Range`, and if the file has changed since, it gets the whole new
//! file instead of the tail of the new one glued to the head of the old one.
//!
//! The validators come from the file's size and modification time, which
//! is cheap and changes whenever the content is rewritten.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::{HeaderMap, HeaderValue, header};

/// The validators of one version of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validators {
    /// A strong entity tag, quotes included: `"<size>-<mtime>"` in hex.
    etag: String,
    /// The modification time in whole seconds (HTTP dates have no
    /// fractions), if the OS reports one.
    last_modified: Option<SystemTime>,
}

impl Validators {
    pub fn new(size: u64, modified: Option<SystemTime>) -> Self {
        let since_epoch = modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        Self {
            etag: format!("\"{size:x}-{:x}\"", since_epoch.as_nanos()),
            last_modified: modified
                .map(|_| UNIX_EPOCH + Duration::from_secs(since_epoch.as_secs())),
        }
    }

    /// The `ETag` header value.
    pub fn etag(&self) -> HeaderValue {
        HeaderValue::from_str(&self.etag).expect("hex digits and quotes are a valid header value")
    }

    /// The `Last-Modified` header value, if the time is known.
    pub fn last_modified(&self) -> Option<HeaderValue> {
        self.last_modified.map(|time| {
            HeaderValue::from_str(&httpdate::fmt_http_date(time))
                .expect("an HTTP date is a valid header value")
        })
    }

    /// Whether a `GET`/`HEAD` can be answered with `304 Not Modified`: the
    /// client's cached copy is this version.
    ///
    /// `If-None-Match` decides when present (weak comparison, as RFC 9110
    /// requires). Only without it is `If-Modified-Since` consulted.
    pub fn not_modified(&self, headers: &HeaderMap) -> bool {
        if headers.contains_key(header::IF_NONE_MATCH) {
            return header_values(headers, header::IF_NONE_MATCH)
                .flat_map(|value| value.split(','))
                .map(str::trim)
                .any(|tag| tag == "*" || opaque(tag) == opaque(&self.etag));
        }
        match (
            self.last_modified,
            header_date(headers, header::IF_MODIFIED_SINCE),
        ) {
            (Some(modified), Some(since)) => modified <= since,
            _ => false,
        }
    }

    /// Whether a `Range` may be honoured. Without `If-Range` it may. With
    /// it, only if the client's copy is exactly this version: an entity tag
    /// must match strongly, a date must equal `Last-Modified`. Otherwise
    /// the whole file is sent.
    pub fn range_allowed(&self, headers: &HeaderMap) -> bool {
        let Some(value) = headers.get(header::IF_RANGE) else {
            return true;
        };
        let Ok(value) = value.to_str() else {
            return false;
        };
        let value = value.trim();
        if value.starts_with('"') || value.starts_with("W/") {
            // A weak tag never matches here: weak means "not byte-identical".
            return value == self.etag;
        }
        match (self.last_modified, httpdate::parse_http_date(value)) {
            (Some(modified), Ok(date)) => modified == date,
            _ => false,
        }
    }
}

/// An entity tag without its weakness marker.
fn opaque(tag: &str) -> &str {
    tag.strip_prefix("W/").unwrap_or(tag)
}

fn header_values(headers: &HeaderMap, name: header::HeaderName) -> impl Iterator<Item = &str> {
    headers
        .get_all(name)
        .into_iter()
        .filter_map(|value| value.to_str().ok())
}

/// A date header; a malformed date is ignored (RFC 9110 §13.1.3).
fn header_date(headers: &HeaderMap, name: header::HeaderName) -> Option<SystemTime> {
    let value = headers.get(name)?.to_str().ok()?;
    httpdate::parse_http_date(value.trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2024-05-01 12:00:00.5 UTC
    fn modified() -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(1_714_564_800_500)
    }

    fn validators() -> Validators {
        Validators::new(1000, Some(modified()))
    }

    fn headers(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(name.clone(), HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn etag_changes_with_file_size_or_time() {
        let v = validators();
        assert_eq!(v.last_modified().unwrap(), "Wed, 01 May 2024 12:00:00 GMT");
        assert_ne!(v.etag(), Validators::new(1001, Some(modified())).etag());
        // Sub-second changes still change the tag.
        let later = modified() + Duration::from_millis(1);
        assert_ne!(v.etag(), Validators::new(1000, Some(later)).etag());
        assert_eq!(Validators::new(5, None).last_modified(), None);
    }

    #[test]
    fn matching_validators_mean_not_modified() {
        let v = validators();
        let etag = v.etag();
        let etag = etag.to_str().unwrap();
        let weak = format!("W/{etag}");
        let list = format!("\"other\", {etag}");
        let ims = header::IF_MODIFIED_SINCE;
        let inm = header::IF_NONE_MATCH;

        let cases: &[(&[(header::HeaderName, &str)], bool)] = &[
            (&[], false),
            (&[(inm.clone(), etag)], true),
            (&[(inm.clone(), &weak)], true),
            (&[(inm.clone(), &list)], true),
            (&[(inm.clone(), "*")], true),
            (&[(inm.clone(), "\"other\"")], false),
            // The exact second, and later: not modified.
            (&[(ims.clone(), "Wed, 01 May 2024 12:00:00 GMT")], true),
            (&[(ims.clone(), "Thu, 02 May 2024 00:00:00 GMT")], true),
            // Earlier: modified since.
            (&[(ims.clone(), "Wed, 01 May 2024 11:59:59 GMT")], false),
            // Obsolete date formats are accepted, garbage is ignored.
            (&[(ims.clone(), "Wednesday, 01-May-24 12:00:00 GMT")], true),
            (&[(ims.clone(), "yesterday")], false),
            // If-None-Match wins over If-Modified-Since.
            (
                &[
                    (inm.clone(), "\"other\""),
                    (ims.clone(), "Thu, 02 May 2024 00:00:00 GMT"),
                ],
                false,
            ),
        ];
        for (pairs, expected) in cases {
            assert_eq!(v.not_modified(&headers(pairs)), *expected, "{pairs:?}");
        }
    }

    #[test]
    fn if_range_decides_whether_a_range_is_honoured() {
        let v = validators();
        let etag = v.etag();
        let etag = etag.to_str().unwrap();
        let weak = format!("W/{etag}");
        let ir = header::IF_RANGE;

        let cases: &[(&[(header::HeaderName, &str)], bool)] = &[
            (&[], true),
            (&[(ir.clone(), etag)], true),
            (&[(ir.clone(), &weak)], false),
            (&[(ir.clone(), "\"other\"")], false),
            (&[(ir.clone(), "Wed, 01 May 2024 12:00:00 GMT")], true),
            (&[(ir.clone(), "Thu, 02 May 2024 00:00:00 GMT")], false),
            (&[(ir.clone(), "not a date")], false),
        ];
        for (pairs, expected) in cases {
            assert_eq!(v.range_allowed(&headers(pairs)), *expected, "{pairs:?}");
        }
    }
}
