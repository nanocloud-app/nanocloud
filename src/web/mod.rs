//! The embedded frontend: HTML pages, CSS, JavaScript and images from `web/`.
//!
//! In **release** builds every file under `web/` is compiled into the binary,
//! so NanoCloud ships as a single file. In **debug** builds `rust-embed`
//! reads the files from disk instead, and pages are re-rendered on every
//! request: editing JS/CSS during development needs no rebuild.
//!
//! # Caching
//!
//! | Response                              | `Cache-Control`                       |
//! |---------------------------------------|---------------------------------------|
//! | HTML page                             | `no-cache` (always revalidated)       |
//! | Asset requested with `?v=<this build>`| `public, max-age=31536000, immutable` |
//! | Asset without / with an old `?v=`     | `no-cache`                            |
//!
//! Every response carries an `ETag`, so revalidation costs a `304` and no
//! body. Because pages are always revalidated and reference assets with the
//! current build ID, a browser picks up a new release on the next page load
//! without a hard refresh. See [`render`] for how the build ID and import map
//! are produced.
//!
//! # Pages and access
//!
//! | Page       | Shown when                              | Otherwise redirects to   |
//! |------------|-----------------------------------------|--------------------------|
//! | `/setup`   | no admin exists yet                     | `./`                     |
//! | `/login`   | setup is done and not logged in         | `setup` or `./`          |
//! | `/`        | logged in, or public access is enabled  | `setup` or `login`       |
//! | `/account` | logged in                               | `setup` or `login`       |
//! | `/admin`   | logged in as an admin                   | `setup`, `login` or `./` |
//!
//! Redirect targets are relative, so NanoCloud also works behind a reverse
//! proxy that serves it under a sub-path.
//!
//! # Content Security Policy
//!
//! Each page gets a CSP that allows scripts only from NanoCloud itself plus
//! the page's own inline scripts (the import map and the theme snippet),
//! identified by their SHA-256. Injected markup can therefore never run
//! script.

pub mod render;

use std::{borrow::Cow, collections::HashMap, sync::Arc};

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use rust_embed::RustEmbed;
use serde::Deserialize;

use crate::{
    auth::{Principal, principal::CurrentSession},
    error::AppError,
    hash,
    state::AppState,
    version,
};

pub use render::TemplateError;

/// Every file under `web/`, embedded at compile time (release builds).
#[derive(RustEmbed)]
#[folder = "web/"]
struct WebFiles;

/// `Cache-Control` for assets whose URL pins the current build.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// `Cache-Control` for everything else: the browser may store the response
/// but must revalidate it (cheaply, via `ETag`) before each use.
const NO_CACHE: &str = "no-cache";

/// How pages are produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Render every page once at startup (release builds).
    Cached,
    /// Re-read and re-render on every request (debug builds), so edits in
    /// `web/` show up on reload. Assets are then never marked `immutable`.
    Live,
}

impl Mode {
    /// `Live` in debug builds, `Cached` in release builds.
    pub fn for_this_build() -> Self {
        if cfg!(debug_assertions) {
            Self::Live
        } else {
            Self::Cached
        }
    }
}

/// A template in `web/` could not be rendered.
#[derive(Debug, thiserror::Error)]
pub enum FrontendError {
    #[error("web/{file}: {source}")]
    Template { file: String, source: TemplateError },

    #[error("web/{file} is not valid UTF-8")]
    NotUtf8 { file: String },
}

/// The frontend served by this process.
pub struct Frontend {
    mode: Mode,
    /// Rendered at construction. In `Live` mode only used to validate the
    /// templates at startup; requests render a fresh snapshot.
    snapshot: Arc<Snapshot>,
}

/// Everything derived from one version of the `web/` files.
struct Snapshot {
    /// Content hash of all files; see [`render::build_id`].
    build: String,
    /// Rendered pages, keyed by template file name (`index.html`).
    pages: HashMap<String, Page>,
}

/// A rendered HTML page.
struct Page {
    html: Bytes,
    etag: HeaderValue,
    /// `Content-Security-Policy` allowing exactly this page's inline scripts.
    csp: HeaderValue,
}

impl Frontend {
    /// Renders all pages. Fails if a template is broken, so a bad template
    /// stops startup instead of producing broken pages.
    pub fn new(mode: Mode) -> Result<Self, FrontendError> {
        Ok(Self {
            mode,
            snapshot: Arc::new(Snapshot::load()?),
        })
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The build ID of the frontend currently being served.
    pub fn build(&self) -> Result<String, FrontendError> {
        Ok(self.snapshot()?.build.clone())
    }

    fn snapshot(&self) -> Result<Arc<Snapshot>, FrontendError> {
        match self.mode {
            Mode::Cached => Ok(Arc::clone(&self.snapshot)),
            Mode::Live => Snapshot::load().map(Arc::new),
        }
    }
}

impl Snapshot {
    /// Hashes every file and renders every page template.
    fn load() -> Result<Self, FrontendError> {
        let mut digests = Vec::new();
        let mut js_paths = Vec::new();
        let mut templates = Vec::new();

        for path in WebFiles::iter() {
            let Some(file) = WebFiles::get(&path) else {
                // Only possible in debug builds, if a file is deleted while
                // the directory is being listed.
                continue;
            };
            if path.starts_with("assets/js/") && path.ends_with(".js") {
                js_paths.push(path.clone());
            }
            if is_page_template(&path) {
                templates.push((path.clone(), file.data.clone()));
            }
            digests.push((path, file.metadata.sha256_hash()));
        }

        let build = render::build_id(digests.iter().map(|(p, d)| (p.as_ref(), *d)));
        let import_map = render::import_map(js_paths.iter().map(AsRef::as_ref), &build);
        let vars = [
            ("BUILD", build.as_str()),
            ("IMPORTMAP", import_map.as_str()),
            ("VERSION", version::VERSION),
        ];

        let mut pages = HashMap::new();
        for (file, bytes) in templates {
            let page = render_page(&file, &bytes, &vars)?;
            pages.insert(file.into_owned(), page);
        }
        Ok(Self { build, pages })
    }
}

/// Top-level `.html` files are page templates; everything else is an asset.
fn is_page_template(path: &str) -> bool {
    !path.contains('/') && path.ends_with(".html")
}

fn render_page(file: &str, bytes: &[u8], vars: &[(&str, &str)]) -> Result<Page, FrontendError> {
    let template = std::str::from_utf8(bytes).map_err(|_| FrontendError::NotUtf8 {
        file: file.to_owned(),
    })?;
    let html = render::render(template, vars).map_err(|source| FrontendError::Template {
        file: file.to_owned(),
        source,
    })?;
    let etag = etag_for(&hash::sha256(html.as_bytes()));
    let csp = page_csp(&render::inline_scripts(&html));
    Ok(Page {
        html: Bytes::from(html),
        etag,
        csp,
    })
}

/// The CSP for a page with the given inline scripts.
///
/// Styles may be inline (`'unsafe-inline'`): the existing UI sets element
/// styles from JavaScript, and CSS cannot execute code. Images and media
/// may also come from `data:`/`blob:` URLs (thumbnails, previews).
fn page_csp(inline_scripts: &[&str]) -> HeaderValue {
    let hashes: String = inline_scripts
        .iter()
        .map(|script| {
            format!(
                " 'sha256-{}'",
                BASE64.encode(hash::sha256(script.as_bytes()))
            )
        })
        .collect();
    let csp = format!(
        "default-src 'self'; script-src 'self'{hashes}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self'; \
         object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'"
    );
    HeaderValue::from_str(&csp).expect("the CSP is plain ASCII")
}

/// Routes that serve the frontend.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(index_page))
        .route("/login", get(login_page))
        .route("/setup", get(setup_page))
        .route("/account", get(account_page))
        .route("/admin", get(admin_page))
        .route("/assets/{*path}", get(asset))
        // Bookmarks from v3, where the app lived at /index.php or under
        // /public/. Relative targets keep working behind a sub-path proxy.
        .route("/index.php", get(|| async { Redirect::to("./") }))
        .route("/public", get(|| async { Redirect::to("./") }))
        .route("/public/", get(|| async { Redirect::to("../") }))
        .route("/public/index.php", get(|| async { Redirect::to("../") }))
        // v3's download and share links.
        .route("/download.php", get(|query| v3_download(query, "")))
        .route(
            "/public/download.php",
            get(|query| v3_download(query, "../")),
        )
}

/// The query of a v3 download link: `download.php?path=<folder>&file=<name>`.
#[derive(Debug, Deserialize)]
struct V3DownloadQuery {
    #[serde(default)]
    path: String,
    #[serde(default)]
    file: String,
}

/// Sends a v3 download link (`up` leads from it to the app's root) to the
/// same file in v4. The usual checks apply there: whether the visitor may
/// see it, and whether the path is valid at all.
async fn v3_download(Query(query): Query<V3DownloadQuery>, up: &str) -> Redirect {
    let folder = query.path.trim_matches('/');
    let path = if folder.is_empty() {
        query.file
    } else {
        format!("{folder}/{}", query.file)
    };
    Redirect::to(&format!(
        "{up}api/v1/files/content?path={}",
        percent_encode(&path)
    ))
}

/// `text` for a URL query: every byte but letters, digits, `-._~` and `/`
/// as `%XX`.
fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// `GET /`: the file manager.
async fn index_page(
    State(state): State<AppState>,
    principal: Result<Principal, AppError>,
    headers: HeaderMap,
) -> Response {
    match state.setup.is_done(&state.db).await {
        Ok(true) => {}
        Ok(false) => return Redirect::to("setup").into_response(),
        Err(err) => return AppError::from(err).into_response(),
    }
    match principal {
        Ok(_) => serve_page(&state, "index.html", &headers),
        Err(AppError::Unauthorized) => Redirect::to("login").into_response(),
        Err(err) => err.into_response(),
    }
}

/// `GET /login`
async fn login_page(
    State(state): State<AppState>,
    CurrentSession(session): CurrentSession,
    headers: HeaderMap,
) -> Response {
    match state.setup.is_done(&state.db).await {
        Ok(true) if session.is_some() => Redirect::to("./").into_response(),
        Ok(true) => serve_page(&state, "login.html", &headers),
        Ok(false) => Redirect::to("setup").into_response(),
        Err(err) => AppError::from(err).into_response(),
    }
}

/// `GET /account`: the signed-in user's password and sessions.
async fn account_page(
    State(state): State<AppState>,
    principal: Result<Principal, AppError>,
    headers: HeaderMap,
) -> Response {
    gate_page(&state, principal, &headers, "account.html", |principal| {
        principal.user().is_some()
    })
    .await
}

/// `GET /admin`: the admin console. Other signed-in users go home.
async fn admin_page(
    State(state): State<AppState>,
    principal: Result<Principal, AppError>,
    headers: HeaderMap,
) -> Response {
    gate_page(
        &state,
        principal,
        &headers,
        "admin.html",
        Principal::is_admin,
    )
    .await
}

/// Serves page `name` to a signed-in visitor that `allowed` accepts.
///
/// Before setup everyone goes to `setup`; visitors without an account
/// (anonymous or public) go to `login`; signed-in users the page is not for
/// go home.
async fn gate_page(
    state: &AppState,
    principal: Result<Principal, AppError>,
    headers: &HeaderMap,
    name: &str,
    allowed: impl Fn(&Principal) -> bool,
) -> Response {
    match state.setup.is_done(&state.db).await {
        Ok(true) => {}
        Ok(false) => return Redirect::to("setup").into_response(),
        Err(err) => return AppError::from(err).into_response(),
    }
    match principal {
        Ok(principal) if principal.user().is_none() => Redirect::to("login").into_response(),
        Ok(principal) if allowed(&principal) => serve_page(state, name, headers),
        Ok(_) => Redirect::to("./").into_response(),
        Err(AppError::Unauthorized) => Redirect::to("login").into_response(),
        Err(err) => err.into_response(),
    }
}

/// `GET /setup`: only reachable until the first admin exists.
async fn setup_page(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match state.setup.is_done(&state.db).await {
        Ok(true) => Redirect::to("./").into_response(),
        Ok(false) => serve_page(&state, "setup.html", &headers),
        Err(err) => AppError::from(err).into_response(),
    }
}

/// Serves a rendered page (or `304` if the browser's copy is current).
fn serve_page(state: &AppState, name: &str, headers: &HeaderMap) -> Response {
    let snapshot = match state.web.snapshot() {
        Ok(snapshot) => snapshot,
        Err(err) => return AppError::Internal(err.into()).into_response(),
    };
    let Some(page) = snapshot.pages.get(name) else {
        return AppError::Internal(anyhow::anyhow!("page template web/{name} is missing"))
            .into_response();
    };

    if etag_matches(headers, &page.etag) {
        // The page's own policy again: browsers copy a 304's headers onto
        // the cached page, and this repairs copies that an older version
        // stored with the wrong one (see `api::security`).
        let mut response = not_modified(&page.etag, NO_CACHE);
        response
            .headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, page.csp.clone());
        return response;
    }
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static(NO_CACHE)),
            (header::ETAG, page.etag.clone()),
            (header::CONTENT_SECURITY_POLICY, page.csp.clone()),
        ],
        page.html.clone(),
    )
        .into_response()
}

/// Query string of an asset URL.
#[derive(Deserialize)]
struct AssetQuery {
    /// The build ID the referencing page was rendered with.
    v: Option<String>,
}

/// `GET /assets/{*path}`: a static file from `web/assets/`.
async fn asset(
    State(state): State<AppState>,
    Path(path): Path<String>,
    Query(query): Query<AssetQuery>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_asset_path(&path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(file) = WebFiles::get(&format!("assets/{path}")) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    // Only a URL carrying the *current* build ID may be cached forever: its
    // content can never change. In Live mode files change under our feet,
    // so nothing is immutable there.
    let cache_control = match (&query.v, state.web.mode()) {
        (Some(v), Mode::Cached) if *v == state.web.snapshot.build => IMMUTABLE,
        _ => NO_CACHE,
    };

    let etag = etag_for(&file.metadata.sha256_hash());
    if etag_matches(&headers, &etag) {
        return not_modified(&etag, cache_control);
    }

    let body = match file.data {
        Cow::Borrowed(bytes) => Body::from(bytes),
        Cow::Owned(bytes) => Body::from(bytes),
    };
    (
        [
            (header::CONTENT_TYPE, content_type(&path)),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static(cache_control),
            ),
            (header::ETAG, etag),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        body,
    )
        .into_response()
}

/// Rejects anything that is not a plain relative path inside `assets/`.
///
/// Embedded lookups cannot escape `web/` anyway, but in debug builds files
/// come from disk, so this is checked explicitly rather than relied upon.
fn is_safe_asset_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

/// `Content-Type` from the file extension. Text formats declare UTF-8 so the
/// browser never has to guess.
fn content_type(path: &str) -> HeaderValue {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let is_text = mime.type_() == mime_guess::mime::TEXT
        || mime.subtype() == mime_guess::mime::JAVASCRIPT
        || mime.subtype() == mime_guess::mime::JSON;
    let value = if is_text && mime.get_param(mime_guess::mime::CHARSET).is_none() {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_string()
    };
    HeaderValue::from_str(&value)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
}

/// A strong `ETag` from the first 64 bits of a SHA-256 digest.
fn etag_for(digest: &[u8; 32]) -> HeaderValue {
    let tag = format!("\"{}\"", hash::to_hex(&digest[..8]));
    HeaderValue::from_str(&tag).expect("hex digits are a valid header value")
}

/// Whether `If-None-Match` names `etag` (or is `*`).
///
/// Weak comparison is used, as RFC 9110 requires for `If-None-Match`:
/// `W/"x"` matches `"x"`.
fn etag_matches(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let Some(etag) = etag.to_str().ok() else {
        return false;
    };
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|candidate| candidate.trim())
        .any(|candidate| candidate == "*" || candidate.trim_start_matches("W/") == etag)
}

fn not_modified(etag: &HeaderValue, cache_control: &'static str) -> Response {
    (
        StatusCode::NOT_MODIFIED,
        [
            (header::ETAG, etag.clone()),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static(cache_control),
            ),
        ],
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_paths_are_validated() {
        assert!(is_safe_asset_path("css/base.css"));
        assert!(is_safe_asset_path("js/ui/list.js"));
        for bad in [
            "",
            "/etc/passwd",
            "../Cargo.toml",
            "js/../../x",
            "js//x.js",
            "./x",
            "a\\b",
        ] {
            assert!(!is_safe_asset_path(bad), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn text_types_declare_utf8() {
        assert_eq!(content_type("a.css"), "text/css; charset=utf-8");
        assert_eq!(content_type("a.js"), "text/javascript; charset=utf-8");
        assert_eq!(content_type("a.png"), "image/png");
        assert_eq!(content_type("a.unknown"), "application/octet-stream");
    }

    #[test]
    fn if_none_match_parsing() {
        let etag = HeaderValue::from_static("\"abc\"");
        let with = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static(value));
            etag_matches(&headers, &etag)
        };
        assert!(with("\"abc\""));
        assert!(with("W/\"abc\""));
        assert!(with("\"x\", \"abc\""));
        assert!(with("*"));
        assert!(!with("\"abcd\""));
        assert!(!etag_matches(&HeaderMap::new(), &etag));
    }

    #[test]
    fn page_csp_lists_inline_script_hashes() {
        let csp = page_csp(&["alert(1)"]);
        let csp = csp.to_str().unwrap();
        // echo -n 'alert(1)' | openssl dgst -sha256 -binary | base64
        assert!(
            csp.contains("script-src 'self' 'sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI='"),
            "{csp}"
        );
        assert!(csp.contains("frame-ancestors 'none'"));
    }

    #[test]
    fn embedded_templates_render() {
        let snapshot = Snapshot::load().expect("templates in web/ render");
        for page in [
            "index.html",
            "login.html",
            "setup.html",
            "account.html",
            "admin.html",
        ] {
            assert!(snapshot.pages.contains_key(page), "missing {page}");
        }
    }
}
