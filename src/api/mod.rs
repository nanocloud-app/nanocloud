//! HTTP layer: routes and thin request handlers.
//!
//! Handlers translate HTTP into calls to the service modules and back. They
//! contain no business logic of their own.

mod health;
mod info;

use axum::{Router, extract::DefaultBodyLimit, routing::get};

use crate::{error::AppError, state::AppState, web};

/// Largest JSON request body accepted by API endpoints. Uploads use their
/// own streaming endpoint (M6) and are not affected.
const API_BODY_LIMIT: usize = 1024 * 1024;

/// Assembles every route served by NanoCloud.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health::healthz))
        .nest("/api/v1", api_v1())
        .merge(web::routes())
        .with_state(state)
}

/// The JSON API. Endpoints are added milestone by milestone.
fn api_v1() -> Router<AppState> {
    Router::new()
        .route("/info", get(info::info))
        // Unknown API paths get a JSON error (not an HTML page), so API
        // clients can always parse the response.
        .fallback(|| async { AppError::NotFound("No such API endpoint".into()) })
        .layer(DefaultBodyLimit::max(API_BODY_LIMIT))
}
