//! Basic routing: liveness probe and error responses.

mod common;

use axum::http::StatusCode;
use common::TestApp;

#[tokio::test]
async fn healthz_returns_ok() {
    let app = TestApp::new();
    let response = app.get("/healthz").await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(&response.body[..], b"ok");
}

#[tokio::test]
async fn unknown_route_returns_404() {
    let app = TestApp::new();
    let response = app.get("/does-not-exist").await;
    assert_eq!(response.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unknown_api_endpoint_returns_json_error() {
    let app = TestApp::new();
    let response = app.get("/api/v1/does-not-exist").await;

    assert_eq!(response.status, StatusCode::NOT_FOUND);
    assert_eq!(response.content_type.as_deref(), Some("application/json"));
    let json = response.json();
    assert_eq!(json["error"]["code"], "not_found");
    assert!(json["error"]["message"].is_string());
}
