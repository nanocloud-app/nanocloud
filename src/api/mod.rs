//! HTTP layer: routes and thin request handlers.
//!
//! Handlers translate HTTP into calls to the service modules and back. They
//! contain no business logic of their own.

mod health;

use axum::{Router, routing::get};

/// Assembles every route served by NanoCloud.
pub fn router() -> Router {
    Router::new().route("/healthz", get(health::healthz))
}
