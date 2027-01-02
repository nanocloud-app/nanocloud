//! Request extractors shared by the API handlers.

use std::time::Duration;

use axum::{
    extract::{FromRequest, FromRequestParts, Request, rejection::JsonRejection},
    http::{HeaderMap, header, request::Parts},
};
use serde::de::DeserializeOwned;

use crate::error::AppError;

/// How long a JSON body may take to arrive. They are small, and a request
/// that has been let in should not be kept open for as long as its sender
/// likes. Uploads are not affected.
const JSON_BODY_TIMEOUT: Duration = Duration::from_secs(30);

/// Like [`axum::Json`], but a malformed body produces the API's standard
/// JSON error (`400 bad_request`) instead of a plain-text response, and the
/// body has [`JSON_BODY_TIMEOUT`] to arrive (`408 request_timeout`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Json<T>(pub T);

impl<S, T> FromRequest<S> for Json<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(request: Request, state: &S) -> Result<Self, AppError> {
        let body = axum::Json::<T>::from_request(request, state);
        match tokio::time::timeout(JSON_BODY_TIMEOUT, body).await {
            Ok(Ok(axum::Json(value))) => Ok(Self(value)),
            Ok(Err(rejection)) => Err(AppError::BadRequest(describe(&rejection))),
            Err(_) => {
                tracing::debug!("gave up waiting for a JSON body");
                Err(AppError::RequestTimeout)
            }
        }
    }
}

fn describe(rejection: &JsonRejection) -> String {
    match rejection {
        JsonRejection::MissingJsonContentType(_) => {
            "Expected a JSON body (Content-Type: application/json).".into()
        }
        other => format!("Invalid request body: {}", other.body_text()),
    }
}

/// Like [`axum::extract::Query`], but a malformed query string produces the
/// API's standard JSON error.
#[derive(Debug, Clone, Copy, Default)]
pub struct Query<T>(pub T);

impl<S, T> FromRequestParts<S> for Query<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AppError> {
        match axum::extract::Query::<T>::from_request_parts(parts, state).await {
            Ok(axum::extract::Query(value)) => Ok(Self(value)),
            Err(rejection) => Err(AppError::BadRequest(format!(
                "Invalid query string: {}",
                rejection.body_text()
            ))),
        }
    }
}

/// The request's `User-Agent`, if readable.
pub fn user_agent(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
}

/// Like [`axum::extract::Path`], but a malformed path parameter (say, a
/// user ID that is not a number) produces the API's standard JSON error.
#[derive(Debug, Clone, Copy, Default)]
pub struct Path<T>(pub T);

impl<S, T> FromRequestParts<S> for Path<T>
where
    T: DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AppError> {
        match axum::extract::Path::<T>::from_request_parts(parts, state).await {
            Ok(axum::extract::Path(value)) => Ok(Self(value)),
            Err(rejection) => Err(AppError::NotFound(format!(
                "Not found: {}",
                rejection.body_text()
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{Body, Bytes},
        http::StatusCode,
    };

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_json_body_has_to_arrive_in_time() {
        let never = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
        let request = axum::http::Request::post("/")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from_stream(never))
            .unwrap();
        let err = Json::<serde_json::Value>::from_request(request, &())
            .await
            .unwrap_err();
        assert_eq!(err.status(), StatusCode::REQUEST_TIMEOUT);
    }
}
