//! Shared helpers for the integration tests.
//!
//! A [`TestApp`] is a complete NanoCloud instance — real data directory,
//! real database, real router — running in-process on a temporary directory.
//! Requests go straight to the router (no network), so tests are fast and
//! can run in parallel.

// Each test binary uses a different subset of these helpers.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use axum::{
    Router,
    body::{Body, Bytes},
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use nanocloud::{bootstrap, config::Overrides, state::AppState};
use tower::ServiceExt;

pub struct TestApp {
    pub state: AppState,
    router: Router,
    // Deleted when the TestApp is dropped.
    tmp: tempfile::TempDir,
}

/// A response with its body already read.
pub struct TestResponse {
    pub status: StatusCode,
    pub content_type: Option<String>,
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
        let (state, _report) =
            bootstrap::bootstrap(&data_dir, Overrides::default()).expect("bootstrap");
        let router = nanocloud::build_app(state.clone());
        Self { state, router, tmp }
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

    /// Sends any request.
    pub async fn send(&self, request: Request<Body>) -> TestResponse {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        TestResponse {
            status,
            content_type,
            body,
        }
    }
}

impl TestResponse {
    /// Parses the body as JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("response body is JSON")
    }
}
