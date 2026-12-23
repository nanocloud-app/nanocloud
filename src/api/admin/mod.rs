//! The admin console's API, under `/api/v1/admin`.
//!
//! Every handler takes the [`Admin`](crate::auth::principal::Admin)
//! extractor, so a request without an admin session never reaches one:
//! `401` without a session, `403` for other users and the public visitor.
//!
//! * [`users`]: accounts (create, edit, disable, delete, passwords);
//! * [`sessions`]: everyone's sessions;
//! * [`settings`]: runtime settings (public access, limits, ...);
//! * [`overview`]: the status page and the audit log;
//! * [`backup`]: backups, and restoring one.

mod backup;
mod overview;
mod sessions;
mod settings;
mod users;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{delete, get, patch, post},
};

use crate::state::AppState;

/// The `/api/v1/admin` routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/users", get(users::list).post(users::create))
        .route("/users/{id}", patch(users::update).delete(users::delete))
        .route("/users/{id}/password", post(users::reset_password))
        .route("/users/{id}/sessions", delete(users::revoke_sessions))
        .route("/sessions", get(sessions::list))
        .route("/sessions/{id}", delete(sessions::revoke))
        .route("/settings", get(settings::get).patch(settings::update))
        .route("/overview", get(overview::overview))
        .route("/audit", get(overview::audit))
        .route("/backup", get(backup::download))
        // The backup is the body, received to a file.
        .route(
            "/restore",
            post(backup::restore).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/restore/check",
            post(backup::check).layer(DefaultBodyLimit::disable()),
        )
}
