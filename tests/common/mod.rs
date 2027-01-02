//! Shared helpers for the integration tests.
//!
//! A [`TestApp`] is a complete NanoCloud instance — real data directory,
//! real database, real router — running in-process on a temporary directory.
//! Requests go straight to the router (no network), so tests are fast and
//! can run in parallel.

// Each test binary uses a different subset of these helpers.
#![allow(dead_code)]

pub mod release_server;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use nanocloud::{
    auth::password,
    bootstrap,
    config::Overrides,
    db::users::{self, NewUser, Role},
    perms::Permissions,
    state::AppState,
    thumbs::{Thumbnailer, ThumbnailerConfig},
    update::{check::UpdateCheck, github::Releases},
    web::{Frontend, Mode},
};
use tower::ServiceExt;

/// TCP peer of test requests that do not choose one ([`TestApp::send_from`]).
/// Loopback, which is a trusted proxy by default.
pub const DEFAULT_PEER: &str = "127.0.0.1:40000";

/// Credentials of the admin created by [`TestApp::with_admin`].
pub const ADMIN_NAME: &str = "admin";
pub const ADMIN_PASSWORD: &str = "admin-password";

pub struct TestApp {
    pub state: AppState,
    router: Router,
    /// The setup token printed at startup (`None` once an admin exists).
    pub setup_token: Option<String>,
    /// Session cookie (`nc_session=…`) sent with every request that has no
    /// `Cookie` header of its own. Set by [`TestApp::with_admin`].
    pub cookie: Option<String>,
    // Deleted when the TestApp is dropped.
    tmp: tempfile::TempDir,
}

/// A response with its body already read.
pub struct TestResponse {
    pub status: StatusCode,
    pub content_type: Option<String>,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl TestApp {
    /// Starts a fresh instance with an empty data directory.
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().expect("create temp dir");
        Self::start(tmp)
    }

    /// Starts an instance on an existing (possibly pre-populated) directory.
    pub fn start(tmp: tempfile::TempDir) -> Self {
        let data_dir = tmp.path().join("data");
        let (state, report) =
            bootstrap::bootstrap(&data_dir, Overrides::default()).expect("bootstrap");
        let router = nanocloud::build_app(state.clone());
        Self {
            state,
            router,
            setup_token: report.setup_token,
            cookie: None,
            tmp,
        }
    }

    /// Stops this instance and starts a new one on the same directory, as
    /// a server restart would. The session cookie is kept.
    pub fn restart(self) -> Self {
        let cookie = self.cookie.clone();
        let Self {
            state, router, tmp, ..
        } = self;
        // Close the database before reopening it.
        drop(router);
        drop(state);
        let mut app = Self::start(tmp);
        app.cookie = cookie;
        app
    }

    /// Stops this instance, applies the restore an admin asked for, and
    /// starts a new one, as `nanocloud serve` does. The session cookie is
    /// kept (the restore has ended its session).
    pub fn restart_with_restore(self) -> Self {
        let (restore, origin) = self
            .state
            .lifecycle
            .take_restore()
            .expect("a restore was asked for");
        let cookie = self.cookie.clone();
        let Self {
            state, router, tmp, ..
        } = self;
        drop(router);
        drop(state);
        let lock = nanocloud::data_dir::lock(&tmp.path().join("data")).unwrap();
        restore.apply(&lock, &origin).expect("the restore applies");
        drop(lock);
        let mut app = Self::start(tmp);
        app.cookie = cookie;
        app
    }

    /// Completes first-run setup and keeps the admin's session cookie for
    /// all further requests.
    pub async fn with_admin(mut self) -> Self {
        let token = self.setup_token.clone().expect("setup is pending");
        let response = self
            .post_json(
                "/api/v1/setup",
                serde_json::json!({
                    "token": token,
                    "username": ADMIN_NAME,
                    "password": ADMIN_PASSWORD,
                }),
            )
            .await;
        assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
        self.cookie = Some(response.session_cookie().expect("setup sets a cookie"));
        self
    }

    /// Creates an account directly in the database.
    pub async fn create_user(&self, name: &str, password: &str, role: Role, perms: Permissions) {
        let hash = password::hash(password.to_owned()).await.unwrap();
        let name = name.to_owned();
        self.state
            .db
            .write(move |tx| {
                users::create(
                    tx,
                    &NewUser {
                        username: &name,
                        password_hash: &hash,
                        role,
                        permissions: perms,
                    },
                )
            })
            .await
            .unwrap();
    }

    /// Logs in and returns the response (the cookie is not kept).
    pub async fn login(&self, name: &str, password: &str) -> TestResponse {
        self.login_from(DEFAULT_PEER, name, password).await
    }

    /// [`TestApp::login`] as if from `peer` (`ip:port`).
    pub async fn login_from(&self, peer: &str, name: &str, password: &str) -> TestResponse {
        let body = serde_json::json!({ "username": name, "password": password });
        let request = json_request("/api/v1/auth/login")
            // An explicit (empty) cookie: do not send the stored session.
            .header(header::COOKIE, "")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.send_from(peer, request).await
    }

    /// Serves the frontend the way a release build does (pages rendered
    /// once, `immutable` assets). Debug builds default to `Mode::Live`.
    pub fn with_cached_frontend(mut self) -> Self {
        self.state.web = Arc::new(Frontend::new(Mode::Cached).expect("frontend renders"));
        self.router = nanocloud::build_app(self.state.clone());
        self
    }

    /// Looks for releases at `api_url` (a [`release_server::ReleaseServer`])
    /// instead of GitHub.
    pub fn with_releases(mut self, api_url: &str) -> Self {
        self.state.updates = Arc::new(UpdateCheck::new(Releases::new(api_url, false)));
        self.router = nanocloud::build_app(self.state.clone());
        self
    }

    /// Makes thumbnails as `config` says. Tests that need them must call
    /// this: the server's default starts the running program, which here is
    /// the test itself.
    pub fn with_thumbnails(mut self, config: ThumbnailerConfig) -> Self {
        self.state.thumbnails = Arc::new(Thumbnailer::new(config));
        self.router = nanocloud::build_app(self.state.clone());
        self
    }

    pub fn data_dir(&self) -> PathBuf {
        self.tmp.path().join("data")
    }

    pub fn root(&self) -> &Path {
        self.tmp.path()
    }

    /// Sends a GET request.
    pub async fn get(&self, uri: &str) -> TestResponse {
        let request = Request::get(uri).body(Body::empty()).unwrap();
        self.send(request).await
    }

    /// Sends a JSON `POST` request.
    pub async fn post_json(&self, uri: &str, body: serde_json::Value) -> TestResponse {
        let request = json_request(uri)
            .body(Body::from(body.to_string()))
            .unwrap();
        self.send(request).await
    }

    /// Sends a request with any method and an optional JSON body. With
    /// `cookie` set it replaces the stored session (`Some("")` sends none).
    pub async fn call(
        &self,
        method: &str,
        uri: &str,
        body: Option<serde_json::Value>,
        cookie: Option<&str>,
    ) -> TestResponse {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, cookie);
        }
        let request = match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())),
            None => builder.body(Body::empty()),
        }
        .unwrap();
        self.send(request).await
    }

    /// Creates an account and logs it in; returns its session cookie.
    pub async fn user_session(&self, name: &str, role: Role, perms: Permissions) -> String {
        let password = format!("{name}-password");
        self.create_user(name, &password, role, perms).await;
        let response = self.login(name, &password).await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text());
        response.session_cookie().expect("login sets a cookie")
    }

    /// Sends any request, from [`DEFAULT_PEER`].
    pub async fn send(&self, request: Request<Body>) -> TestResponse {
        self.send_from(DEFAULT_PEER, request).await
    }

    /// Sends a request as if it arrived over TCP from `peer` (`ip:port`).
    pub async fn send_from(&self, peer: &str, mut request: Request<Body>) -> TestResponse {
        let peer: SocketAddr = peer.parse().expect("peer is ip:port");
        request.extensions_mut().insert(ConnectInfo(peer));
        if let Some(cookie) = &self.cookie
            && !request.headers().contains_key(header::COOKIE)
        {
            request
                .headers_mut()
                .insert(header::COOKIE, cookie.parse().unwrap());
        }
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let content_type = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        TestResponse {
            status,
            content_type,
            headers,
            body,
        }
    }
}

impl TestResponse {
    /// Parses the body as JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("response body is JSON")
    }

    /// The body as text.
    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.body).expect("response body is UTF-8")
    }

    /// A response header as a string.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// The `nc_session=…` pair from `Set-Cookie`, ready for a `Cookie`
    /// header. `None` if no session cookie was set (or it was cleared).
    pub fn session_cookie(&self) -> Option<String> {
        let set_cookie = self.header("set-cookie")?;
        let pair = set_cookie.split(';').next()?.trim();
        (pair.starts_with("nc_session=") && pair.len() > "nc_session=".len())
            .then(|| pair.to_owned())
    }
}

/// A `POST` request builder with a JSON content type.
pub fn json_request(uri: &str) -> axum::http::request::Builder {
    Request::post(uri).header(header::CONTENT_TYPE, "application/json")
}
