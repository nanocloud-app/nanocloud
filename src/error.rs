//! The error type returned by HTTP handlers.
//!
//! Every API error is sent to the client as JSON in one shape:
//!
//! ```json
//! { "error": { "code": "not_found", "message": "No such API endpoint" } }
//! ```
//!
//! `code` is stable and meant for programs; `message` is for people.
//! Internal errors are logged in full on the server, but the client only
//! sees a generic message so no paths or SQL leak out.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

/// Convenient result alias for handlers.
pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// The request is malformed or a value is invalid (400).
    #[error("{0}")]
    BadRequest(String),

    /// Not logged in, or the session has expired (401).
    #[error("authentication required")]
    Unauthorized,

    /// Logged in (or public), but not allowed to do this (403).
    #[error("{0}")]
    Forbidden(String),

    /// The resource does not exist (404).
    #[error("{0}")]
    NotFound(String),

    /// The request conflicts with the current state, e.g. a name is taken (409).
    #[error("{0}")]
    Conflict(String),

    /// Anything unexpected (500). The details are logged, not sent.
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl AppError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// Stable, machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "bad_request",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden(_) => "forbidden",
            Self::NotFound(_) => "not_found",
            Self::Conflict(_) => "conflict",
            Self::Internal(_) => "internal",
        }
    }
}

/// Database errors are always unexpected at the HTTP level; expected cases
/// (such as "no such user") are mapped to specific variants by the caller.
impl From<crate::web::FrontendError> for AppError {
    fn from(err: crate::web::FrontendError) -> Self {
        Self::Internal(err.into())
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Internal(err.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let message = match &self {
            Self::Internal(err) => {
                // `{:#}` prints the whole cause chain on one line.
                tracing::error!("internal error: {err:#}");
                "Internal server error".to_owned()
            }
            other => other.to_string(),
        };
        let body = json!({ "error": { "code": self.code(), "message": message } });
        (self.status(), Json(body)).into_response()
    }
}
