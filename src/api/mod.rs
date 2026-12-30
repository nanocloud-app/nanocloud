//! HTTP layer: routes and thin request handlers.
//!
//! Handlers translate HTTP into calls to the service modules and back. They
//! contain no business logic of their own.

mod admin;
mod auth;
mod extract;
mod files;
mod fs;
mod health;
mod info;
mod me;
mod security;
mod setup;
mod uploads;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    routing::{delete, get, post, put},
};

use crate::{auth::csrf, error::AppError, state::AppState, web};

/// Largest JSON request body accepted by API endpoints. The upload
/// endpoints that take file data stream it and lift the limit.
const API_BODY_LIMIT: usize = 1024 * 1024;

/// Assembles every route served by NanoCloud.
///
/// Middleware (outermost first): security headers on every response, then
/// the CSRF check on every state-changing request.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health::healthz))
        .nest("/api/v1", api_v1())
        .merge(web::routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            csrf::middleware,
        ))
        .layer(middleware::map_response(security::add_headers))
        .with_state(state)
}

/// The JSON API, mounted under `/api/v1`.
fn api_v1() -> Router<AppState> {
    Router::new()
        .route("/info", get(info::info))
        .route("/info/update", get(info::update))
        .route("/setup", post(setup::setup))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/me", get(auth::me))
        .route(
            "/me/preferences",
            get(me::preferences).put(me::update_preferences),
        )
        .route("/me/password", post(me::change_password))
        .route(
            "/me/sessions",
            get(me::sessions).delete(me::revoke_other_sessions),
        )
        .route("/me/sessions/{id}", delete(me::revoke_session))
        .nest("/admin", admin::routes())
        .route("/fs/list", get(fs::list))
        .route("/fs/search", get(fs::search))
        .route("/fs/mkdir", post(fs::mkdir))
        .route("/fs/rename", post(fs::rename))
        .route("/fs/move", post(fs::move_items))
        .route("/fs/delete", post(fs::delete))
        // `get` also answers HEAD (headers only).
        .route("/files/content", get(files::content))
        .route("/files/thumbnail", get(files::thumbnail))
        .route("/uploads", post(uploads::open))
        .route(
            "/uploads/file",
            post(uploads::whole).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/uploads/{id}",
            get(uploads::status).delete(uploads::cancel),
        )
        .route(
            "/uploads/{id}/chunks/{index}",
            put(uploads::chunk).layer(DefaultBodyLimit::disable()),
        )
        .route("/uploads/{id}/complete", post(uploads::complete))
        // Unknown API paths get a JSON error (not an HTML page), so API
        // clients can always parse the response.
        .fallback(|| async { AppError::NotFound("No such API endpoint".into()) })
        .layer(DefaultBodyLimit::max(API_BODY_LIMIT))
}
