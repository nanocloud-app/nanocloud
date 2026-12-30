//! File contents: `GET/HEAD /api/v1/files/content` with ranges,
//! conditional requests, content types and the inline/attachment policy.

mod common;

use std::{
    fs,
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use common::{TestApp, TestResponse};
use nanocloud::{
    db::{settings, users::Role},
    perms::Permissions,
};

/// 1000 bytes: `0123456789` repeated, so any slice is easy to check.
fn video_bytes() -> Vec<u8> {
    (0..1000).map(|i| b'0' + (i % 10) as u8).collect()
}

/// An admin session and a few files:
///
/// ```text
/// Videos/film.mp4 (1000 bytes)   page.html   drawing.svg   README
/// Grüße 2024.txt                 .hidden.txt empty.bin     photo (a PNG)
/// ```
async fn app() -> TestApp {
    let app = TestApp::new().with_admin().await;
    let root = app.state.storage.root();
    fs::create_dir_all(root.join("Videos")).unwrap();
    fs::write(root.join("Videos/film.mp4"), video_bytes()).unwrap();
    fs::write(root.join("page.html"), "<script>alert(1)</script>").unwrap();
    fs::write(root.join("drawing.svg"), "<svg onload=alert(1)/>").unwrap();
    fs::write(root.join("README"), "Read me first.\n").unwrap();
    fs::write(root.join("Grüße 2024.txt"), "hallo").unwrap();
    fs::write(root.join(".hidden.txt"), "secret").unwrap();
    fs::write(root.join("empty.bin"), "").unwrap();
    fs::write(root.join("photo"), b"\x89PNG\r\n\x1a\n rest of image").unwrap();
    app
}

const FILM: &str = "/api/v1/files/content?path=Videos/film.mp4";

/// A GET with extra request headers.
async fn get_with(
    app: &TestApp,
    uri: &str,
    headers: &[(header::HeaderName, &str)],
) -> TestResponse {
    let mut request = Request::get(uri);
    for (name, value) in headers {
        request = request.header(name, *value);
    }
    app.send(request.body(Body::empty()).unwrap()).await
}

fn content_url(path: &str) -> String {
    let mut url = String::from("/api/v1/files/content?path=");
    url.extend(form_urlencoded(path));
    url
}

/// Minimal query-value encoding for the test file names.
fn form_urlencoded(text: &str) -> impl Iterator<Item = String> + '_ {
    text.bytes().map(|byte| {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            (byte as char).to_string()
        } else {
            format!("%{byte:02X}")
        }
    })
}

// ---------------------------------------------------------------- basics

#[tokio::test]
async fn full_download_has_etag_and_last_modified() {
    let app = app().await;
    let response = app.get(FILM).await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.body.as_ref(), video_bytes().as_slice());
    assert_eq!(response.content_type.as_deref(), Some("video/mp4"));
    assert_eq!(response.header("content-length"), Some("1000"));
    assert_eq!(response.header("accept-ranges"), Some("bytes"));
    assert_eq!(response.header("cache-control"), Some("private, no-cache"));
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
    assert!(response.header("etag").unwrap().starts_with('"'));
    assert!(response.header("last-modified").unwrap().ends_with("GMT"));
    assert_eq!(
        response.header("content-disposition"),
        Some("inline; filename=\"film.mp4\"; filename*=UTF-8''film.mp4")
    );
}

#[tokio::test]
async fn head_request_returns_headers_without_body() {
    let app = app().await;
    let request = Request::head(FILM).body(Body::empty()).unwrap();
    let response = app.send(request).await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(response.body.is_empty());
    assert_eq!(response.header("content-length"), Some("1000"));
    assert_eq!(response.content_type.as_deref(), Some("video/mp4"));
}

#[tokio::test]
async fn empty_files_download_correctly() {
    let app = app().await;
    let response = app.get(&content_url("empty.bin")).await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(response.body.is_empty());
    assert_eq!(response.header("content-length"), Some("0"));
}

#[tokio::test]
async fn downloading_folders_missing_files_or_bad_paths_fails() {
    let app = app().await;
    let cases = [
        ("Videos", StatusCode::BAD_REQUEST),
        ("", StatusCode::BAD_REQUEST),
        ("Videos/missing.mp4", StatusCode::NOT_FOUND),
        ("../etc/passwd", StatusCode::BAD_REQUEST),
        (".nanocloud/nanocloud.db", StatusCode::NOT_FOUND),
    ];
    for (path, status) in cases {
        let response = app.get(&content_url(path)).await;
        assert_eq!(response.status, status, "{path}: {}", response.text());
        assert!(response.json()["error"]["code"].is_string(), "{path}");
    }
}

// ---------------------------------------------------------------- ranges

#[tokio::test]
async fn byte_range_requests_return_partial_content() {
    let app = app().await;
    let bytes = video_bytes();
    // (Range header, expected Content-Range, expected slice)
    let cases = [
        ("bytes=0-99", "bytes 0-99/1000", 0..100),
        ("bytes=500-", "bytes 500-999/1000", 500..1000),
        // Suffix range: the last 100 bytes (unsupported in v3).
        ("bytes=-100", "bytes 900-999/1000", 900..1000),
        // The end is clamped to the file (v3 sent a wrong Content-Length).
        ("bytes=990-999999999", "bytes 990-999/1000", 990..1000),
    ];
    for (range, content_range, slice) in cases {
        let response = get_with(&app, FILM, &[(header::RANGE, range)]).await;
        assert_eq!(response.status, StatusCode::PARTIAL_CONTENT, "{range}");
        assert_eq!(
            response.header("content-range"),
            Some(content_range),
            "{range}"
        );
        let length = slice.len().to_string();
        assert_eq!(
            response.header("content-length"),
            Some(length.as_str()),
            "{range}"
        );
        assert_eq!(response.body.as_ref(), &bytes[slice], "{range}");
    }
}

#[tokio::test]
async fn range_past_the_end_returns_416() {
    let app = app().await;
    for range in ["bytes=1000-", "bytes=5000-6000", "bytes=-0"] {
        let response = get_with(&app, FILM, &[(header::RANGE, range)]).await;
        assert_eq!(
            response.status,
            StatusCode::RANGE_NOT_SATISFIABLE,
            "{range}"
        );
        assert_eq!(
            response.header("content-range"),
            Some("bytes */1000"),
            "{range}"
        );
        assert_eq!(response.json()["error"]["code"], "range_not_satisfiable");
    }
}

#[tokio::test]
async fn invalid_or_multiple_ranges_return_the_whole_file() {
    let app = app().await;
    for range in ["bytes=0-1,5-6", "bytes=9-3", "lines=1-2", "garbage"] {
        let response = get_with(&app, FILM, &[(header::RANGE, range)]).await;
        assert_eq!(response.status, StatusCode::OK, "{range}");
        assert_eq!(response.body.len(), 1000, "{range}");
        assert!(response.header("content-range").is_none(), "{range}");
    }
}

// ---------------------------------------------------------------- conditional

#[tokio::test]
async fn unchanged_file_revalidates_with_304() {
    let app = app().await;
    let first = app.get(FILM).await;
    let etag = first.header("etag").unwrap().to_owned();
    let last_modified = first.header("last-modified").unwrap().to_owned();
    assert!(first.header("content-security-policy").is_some(), "inline");

    for (name, value) in [
        (header::IF_NONE_MATCH, etag.as_str()),
        (header::IF_MODIFIED_SINCE, last_modified.as_str()),
    ] {
        let response = get_with(&app, FILM, &[(name.clone(), value)]).await;
        assert_eq!(response.status, StatusCode::NOT_MODIFIED, "{name}");
        assert!(response.body.is_empty());
        assert_eq!(response.header("etag"), Some(etag.as_str()));
        assert_eq!(response.header("cache-control"), Some("private, no-cache"));
        // The 304 repeats the file's own policy and framing rule, never
        // the strict defaults (see `api::security`).
        for name in ["content-security-policy", "x-frame-options", "content-type"] {
            assert_eq!(response.header(name), first.header(name), "{name}");
        }
    }

    // Another version is sent in full.
    let response = get_with(&app, FILM, &[(header::IF_NONE_MATCH, "\"other\"")]).await;
    assert_eq!(response.status, StatusCode::OK);
    let response = get_with(
        &app,
        FILM,
        &[(header::IF_MODIFIED_SINCE, "Thu, 01 Jan 2004 00:00:00 GMT")],
    )
    .await;
    assert_eq!(response.status, StatusCode::OK);
}

#[tokio::test]
async fn resuming_a_changed_file_sends_the_new_file_in_full() {
    let app = app().await;
    let old_etag = app.get(FILM).await.header("etag").unwrap().to_owned();

    // Resuming the current version: the range is honoured.
    let response = get_with(
        &app,
        FILM,
        &[(header::RANGE, "bytes=500-"), (header::IF_RANGE, &old_etag)],
    )
    .await;
    assert_eq!(response.status, StatusCode::PARTIAL_CONTENT);

    // The file is replaced; resuming the old version sends the new file whole.
    fs::write(
        app.state.storage.root().join("Videos/film.mp4"),
        "new content",
    )
    .unwrap();
    let response = get_with(
        &app,
        FILM,
        &[(header::RANGE, "bytes=500-"), (header::IF_RANGE, &old_etag)],
    )
    .await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.text(), "new content");
    assert_ne!(response.header("etag"), Some(old_etag.as_str()));
}

// ---------------------------------------------------------------- types & disposition

#[tokio::test]
async fn html_and_svg_files_are_never_shown_inline() {
    let app = app().await;
    for (path, mime) in [
        ("page.html", "text/html; charset=utf-8"),
        ("drawing.svg", "image/svg+xml"),
    ] {
        let response = app.get(&content_url(path)).await;
        assert_eq!(response.status, StatusCode::OK, "{path}");
        assert_eq!(response.content_type.as_deref(), Some(mime), "{path}");
        let disposition = response.header("content-disposition").unwrap();
        assert!(
            disposition.starts_with("attachment;"),
            "{path}: {disposition}"
        );
        // Even if a browser rendered it, nothing could run.
        let csp = response.header("content-security-policy").unwrap();
        assert!(csp.starts_with("default-src 'none'"), "{path}: {csp}");
        assert!(!csp.contains("script-src"), "{path}: {csp}");
    }
}

#[tokio::test]
async fn download_flag_forces_attachment() {
    let app = app().await;
    let response = app.get(&format!("{FILM}&download=1")).await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(
        response
            .header("content-disposition")
            .unwrap()
            .starts_with("attachment;")
    );
}

#[tokio::test]
async fn download_type_is_sniffed_for_unknown_extensions() {
    let app = app().await;
    let readme = app.get(&content_url("README")).await;
    assert_eq!(
        readme.content_type.as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert!(
        readme
            .header("content-disposition")
            .unwrap()
            .starts_with("inline;")
    );
    // Sniffing reads the start of the file; the whole file is still sent.
    assert_eq!(readme.text(), "Read me first.\n");

    let photo = app.get(&content_url("photo")).await;
    assert_eq!(photo.content_type.as_deref(), Some("image/png"));
}

#[tokio::test]
async fn non_ascii_download_names_are_encoded() {
    let app = app().await;
    let response = app.get(&content_url("Grüße 2024.txt")).await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(
        response.header("content-disposition"),
        Some("inline; filename=\"Gr__e 2024.txt\"; filename*=UTF-8''Gr%C3%BC%C3%9Fe%202024.txt")
    );
}

// ---------------------------------------------------------------- access

#[tokio::test]
async fn only_admins_can_download_hidden_files() {
    let app = app().await;
    assert_eq!(
        app.get(&content_url(".hidden.txt")).await.status,
        StatusCode::OK
    );

    app.create_user("bob", "user-password", Role::User, Permissions::default())
        .await;
    let cookie = app
        .login("bob", "user-password")
        .await
        .session_cookie()
        .unwrap();
    let response = get_with(
        &app,
        &content_url(".hidden.txt"),
        &[(header::COOKIE, &cookie)],
    )
    .await;
    assert_eq!(response.status, StatusCode::NOT_FOUND);
    // A user without any permission flag can still open ordinary files.
    let response = get_with(&app, FILM, &[(header::COOKIE, &cookie)]).await;
    assert_eq!(response.status, StatusCode::OK);
}

#[tokio::test]
async fn visitors_can_download_only_with_public_access() {
    let app = app().await;
    let anonymous = [(header::COOKIE, "")];
    let response = get_with(&app, FILM, &anonymous).await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);

    app.state
        .db
        .write(|tx| settings::PUBLIC_ENABLED.set(tx, &true))
        .await
        .unwrap();
    let response = get_with(&app, FILM, &anonymous).await;
    assert_eq!(response.status, StatusCode::OK);
}

#[tokio::test]
async fn rate_limited_downloads_are_slowed_and_arrive_complete() {
    let app = app().await;
    // One second of the per-download rate is sent at once, so the 1000-byte
    // film has to wait about a second for its other half.
    app.state
        .db
        .write(|tx| {
            settings::DOWNLOAD_RATE_LIMIT.set(tx, &10_000)?;
            settings::DOWNLOAD_RATE_LIMIT_PER_DOWNLOAD.set(tx, &500)
        })
        .await
        .unwrap();
    let started = Instant::now();
    let response = app.get(FILM).await;
    let took = started.elapsed();
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.body.as_ref(), video_bytes().as_slice());
    assert!(took >= Duration::from_millis(900), "not slowed: {took:?}");
}
