//! The embedded frontend: page rendering, cache busting and cache headers.

mod common;

use std::collections::BTreeSet;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use common::{TestApp, TestResponse};

const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// The build ID the server reports.
async fn build_of(app: &TestApp) -> String {
    app.get("/api/v1/info").await.json()["build"]
        .as_str()
        .expect("build is a string")
        .to_owned()
}

/// Every embedded JS module, as the page-relative URL used in the import map.
fn js_modules_on_disk() -> BTreeSet<String> {
    fn walk(dir: &std::path::Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "js") {
                let rel = path.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap();
                let rel = rel.strip_prefix("web").unwrap();
                out.insert(format!("./{}", rel.to_string_lossy().replace('\\', "/")));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web/assets/js"),
        &mut out,
    );
    out
}

/// Extracts the JSON inside `<script type="importmap">…</script>`.
fn import_map(html: &str) -> serde_json::Value {
    let start = html
        .find(r#"<script type="importmap">"#)
        .expect("import map present");
    let rest = &html[start..];
    let json_start = rest.find('>').unwrap() + 1;
    let json_end = rest.find("</script>").unwrap();
    serde_json::from_str(&rest[json_start..json_end]).expect("import map is valid JSON")
}

/// Every local `href="…"` / `src="…"` value in the page.
fn local_urls(html: &str) -> Vec<&str> {
    let mut urls = Vec::new();
    for attr in ["href=\"", "src=\""] {
        let mut rest = html;
        while let Some(pos) = rest.find(attr) {
            rest = &rest[pos + attr.len()..];
            let end = rest.find('"').unwrap();
            // A `#fragment` (an icon in the sprite) is not part of the request.
            let url = rest[..end].split('#').next().unwrap();
            if url.starts_with("assets/") {
                urls.push(url);
            }
            rest = &rest[end..];
        }
    }
    urls
}

#[tokio::test]
async fn index_page_is_rendered_with_versioned_urls() {
    let app = TestApp::new().with_cached_frontend().with_admin().await;
    let build = build_of(&app).await;

    let page = app.get("/").await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(
        page.content_type.as_deref(),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(page.header("cache-control"), Some("no-cache"));

    let html = page.text();
    assert!(
        !html.contains("{{"),
        "unrendered placeholder left in the page"
    );
    assert!(html.contains(&format!(
        r#"<meta name="nanocloud-build" content="{build}">"#
    )));

    let urls = local_urls(html);
    assert!(
        urls.len() >= 8,
        "expected the CSS, JS and image links: {urls:?}"
    );
    for url in urls {
        assert!(
            url.ends_with(&format!("?v={build}")),
            "{url} is not versioned"
        );
        // ...and every referenced asset exists.
        let response = app.get(&format!("/{url}")).await;
        assert_eq!(response.status, StatusCode::OK, "{url}");
    }
}

#[tokio::test]
async fn import_map_covers_every_js_module() {
    let app = TestApp::new().with_cached_frontend().with_admin().await;
    let build = build_of(&app).await;
    let page = app.get("/").await;
    let map = import_map(page.text());
    let imports = map["imports"].as_object().unwrap();

    let mapped: BTreeSet<String> = imports.keys().cloned().collect();
    assert_eq!(mapped, js_modules_on_disk());
    for (from, to) in imports {
        assert_eq!(to.as_str().unwrap(), format!("{from}?v={build}"));
    }
}

#[tokio::test]
async fn asset_cache_headers_depend_on_the_build_stamp() {
    let app = TestApp::new().with_cached_frontend().with_admin().await;
    let build = build_of(&app).await;

    let current = app.get(&format!("/assets/css/base.css?v={build}")).await;
    assert_eq!(current.status, StatusCode::OK);
    assert_eq!(current.header("cache-control"), Some(IMMUTABLE));
    assert_eq!(
        current.content_type.as_deref(),
        Some("text/css; charset=utf-8")
    );
    assert_eq!(current.header("x-content-type-options"), Some("nosniff"));
    assert!(current.header("etag").is_some());

    // An old stamp (a page from before an update) or none: revalidate.
    for uri in ["/assets/css/base.css?v=0ld", "/assets/css/base.css"] {
        let response = app.get(uri).await;
        assert_eq!(response.status, StatusCode::OK, "{uri}");
        assert_eq!(response.header("cache-control"), Some("no-cache"), "{uri}");
    }
}

#[tokio::test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "Live mode is the default only in debug builds"
)]
async fn live_mode_never_marks_assets_immutable() {
    // Debug builds (which run the tests) default to Live mode.
    let app = TestApp::new().with_admin().await;
    let build = build_of(&app).await;
    let response = app.get(&format!("/assets/js/main.js?v={build}")).await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.header("cache-control"), Some("no-cache"));
    assert_eq!(
        response.content_type.as_deref(),
        Some("text/javascript; charset=utf-8")
    );
}

/// GET with `If-None-Match`.
async fn revalidate(app: &TestApp, uri: &str, etag: &str) -> TestResponse {
    let request = Request::get(uri)
        .header("if-none-match", etag)
        .body(Body::empty())
        .unwrap();
    app.send(request).await
}

#[tokio::test]
async fn pages_and_assets_revalidate_by_etag() {
    let app = TestApp::new().with_cached_frontend().with_admin().await;

    for uri in ["/", "/assets/js/main.js"] {
        let first = app.get(uri).await;
        let etag = first.header("etag").expect("etag").to_owned();

        let again = revalidate(&app, uri, &etag).await;
        assert_eq!(again.status, StatusCode::NOT_MODIFIED, "{uri}");
        assert!(again.body.is_empty());
        assert_eq!(again.header("etag"), Some(etag.as_str()));
        // Browsers copy a 304's headers onto the cached copy, so a 304
        // must not carry a policy other than the page's own. (It used to
        // get the strict default CSP, which blocked every script and
        // stylesheet from the second visit on.)
        assert_eq!(
            again.header("content-security-policy"),
            first
                .header("content-security-policy")
                .filter(|_| uri == "/"),
            "{uri}"
        );
        assert_eq!(again.header("x-frame-options"), None, "{uri}");

        let other = revalidate(&app, uri, "\"something-else\"").await;
        assert_eq!(other.status, StatusCode::OK, "{uri}");
    }
}

#[tokio::test]
async fn missing_and_unsafe_asset_paths_are_404() {
    let app = TestApp::new();
    for uri in [
        "/assets/nope.css",
        "/assets/../Cargo.toml",
        "/assets/%2e%2e/Cargo.toml",
        "/assets/css/%2e%2e/%2e%2e/index.html",
        "/assets/css//base.css",
    ] {
        let response = app.get(uri).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn v3_bookmarks_redirect_to_the_app() {
    let app = TestApp::new();
    for (uri, target) in [
        ("/index.php", "./"),
        ("/public", "./"),
        ("/public/", "../"),
        ("/public/index.php", "../"),
    ] {
        let response = app.get(uri).await;
        assert!(response.status.is_redirection(), "{uri}");
        assert_eq!(response.header("location"), Some(target), "{uri}");
    }
}

#[tokio::test]
async fn v3_download_links_lead_to_the_same_file() {
    let app = TestApp::new().with_admin().await;
    let storage = app.data_dir().join("storage");
    std::fs::create_dir_all(storage.join("Photos/2024")).unwrap();
    std::fs::write(storage.join("Photos/2024/a b&c.jpg"), b"jpeg").unwrap();

    for (uri, target) in [
        (
            "/download.php?path=Photos%2F2024&file=a%20b%26c.jpg",
            "api/v1/files/content?path=Photos/2024/a%20b%26c.jpg",
        ),
        (
            "/public/download.php?path=Photos/2024/&file=a+b%26c.jpg",
            "../api/v1/files/content?path=Photos/2024/a%20b%26c.jpg",
        ),
        // v3 linked files in the top folder without `path`.
        (
            "/download.php?file=top.txt",
            "api/v1/files/content?path=top.txt",
        ),
    ] {
        let response = app.get(uri).await;
        assert!(response.status.is_redirection(), "{uri}");
        assert_eq!(response.header("location"), Some(target), "{uri}");
    }

    // Following the link gives the file.
    let response = app
        .get("/api/v1/files/content?path=Photos/2024/a%20b%26c.jpg")
        .await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.body, &b"jpeg"[..]);
}

#[tokio::test]
async fn info_api_reports_version_and_build() {
    let app = TestApp::new();
    let response = app.get("/api/v1/info").await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.header("cache-control"), Some("no-store"));

    let info = response.json();
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(info["build"].as_str().unwrap().len(), 12);
    assert!(matches!(
        info["installType"].as_str(),
        Some("binary" | "docker")
    ));
    assert!(info["platform"].as_str().unwrap().contains('-'));
    assert!(info["capabilities"]["thumbnails"].is_boolean());
    assert!(info["capabilities"].get("tls").is_none());
}
