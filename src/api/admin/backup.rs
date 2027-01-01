//! `/api/v1/admin/backup` and `/api/v1/admin/restore`: the backups of
//! `nanocloud backup`, and restoring one (see [`crate::backup`]).
//!
//! A restore needs the server stopped. Once the backup has passed every
//! check, `POST /restore` answers `202`, the server stops (finishing the
//! requests in flight), the restore is applied, and the server starts
//! again in the same process.
//!
//! A restore replaces the accounts and `config.toml`, so over HTTP the
//! admin's password is asked for again: a session alone is not enough.
//! `nanocloud restore` asks for none, as whoever runs it already has
//! access to the data directory.

use axum::{
    body::Body,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;
use tokio_util::io::ReaderStream;

use crate::{
    api::me,
    auth::principal::Admin,
    backup::{
        self, BackupError, Origin,
        restore::{Options, Restore, Summary, Upload},
    },
    clock,
    db::audit::{self, Action, Actor, Entry},
    error::{AppError, AppResult},
    net::Client,
    state::AppState,
    upload::writer::{self, WriteError},
};

/// The largest backup accepted (a real one is a few MiB).
const MAX_BACKUP_SIZE: u64 = 1024 * 1024 * 1024;

/// Carries the admin's password with a restore (the body is the backup), in
/// base64: a plain header value cannot hold every password unchanged.
const PASSWORD_HEADER: &str = "x-current-password";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreParams {
    /// Restore the database only, keeping the current `config.toml`.
    #[serde(default)]
    keep_config: bool,
}

/// `GET /api/v1/admin/backup` → the backup, as a `.zip` download.
pub async fn download(
    State(state): State<AppState>,
    client: Client,
    Admin(admin): Admin,
) -> AppResult<Response> {
    let config = state.config.clone();
    let origin = Origin::Admin {
        user: admin.username.clone(),
    };
    let (file, _) = state
        .db
        .snapshot(move |conn| backup::create_unnamed(conn, &config, origin))
        .await
        .map_err(|err| AppError::Internal(anyhow::Error::new(err).context("backup failed")))?;
    let name = backup::file_name(clock::now_unix());
    state
        .db
        .write({
            let name = name.clone();
            move |tx| {
                audit::record(
                    tx,
                    &Entry::new(Actor::of(&admin), Action::BackupCreated)
                        .target(&name)
                        .ip(client.ip),
                )
            }
        })
        .await?;

    let file = tokio::fs::File::from_std(file);
    let length = file.metadata().await.map_err(anyhow::Error::new)?.len();
    let disposition = format!("attachment; filename=\"{name}\"");
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/zip"),
        ),
        (header::CONTENT_LENGTH, HeaderValue::from(length)),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (
            header::CONTENT_DISPOSITION,
            HeaderValue::try_from(disposition).map_err(anyhow::Error::new)?,
        ),
    ];
    Ok((headers, Body::from_stream(ReaderStream::new(file))).into_response())
}

/// `POST /api/v1/admin/restore/check[?keepConfig=true]` with the backup as
/// the raw body → `200` with what a restore would do. Changes nothing.
pub async fn check(
    State(state): State<AppState>,
    _: Admin,
    Query(params): Query<RestoreParams>,
    headers: HeaderMap,
    body: Body,
) -> AppResult<axum::Json<Summary>> {
    let restore = receive(&state, &params, &headers, body).await?;
    Ok(axum::Json(restore.summary().clone()))
}

/// `POST /api/v1/admin/restore[?keepConfig=true]` with the backup as the
/// raw body and the admin's password in [`PASSWORD_HEADER`] → `202` with
/// what the restore does; then the server restarts to apply it. `409`
/// while another restore is waiting.
pub async fn restore(
    State(state): State<AppState>,
    client: Client,
    Admin(admin): Admin,
    Query(params): Query<RestoreParams>,
    headers: HeaderMap,
    body: Body,
) -> AppResult<(StatusCode, axum::Json<Summary>)> {
    // Before receiving anything; checked again when it is handed over.
    if state.lifecycle.is_restoring() {
        return Err(already_restoring());
    }
    // Also before receiving anything.
    let password = password_from(&headers)?;
    me::confirm_password(&state, &client, &admin, password).await?;
    let restore = receive(&state, &params, &headers, body).await?;
    let summary = restore.summary().clone();
    let origin = Origin::Admin {
        user: admin.username.clone(),
    };
    if !state.lifecycle.restart_with(restore, origin) {
        return Err(already_restoring());
    }
    tracing::info!(
        "{} asked to restore a backup; restarting to apply it",
        admin.username
    );
    Ok((StatusCode::ACCEPTED, axum::Json(summary)))
}

/// The password in [`PASSWORD_HEADER`].
fn password_from(headers: &HeaderMap) -> AppResult<String> {
    let value = headers.get(PASSWORD_HEADER).ok_or_else(|| {
        AppError::BadRequest(
            "Restoring a backup needs your password, in the X-Current-Password header.".into(),
        )
    })?;
    BASE64
        .decode(value.as_bytes())
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| {
            AppError::BadRequest(
                "The X-Current-Password header must be the password in base64.".into(),
            )
        })
}

fn already_restoring() -> AppError {
    AppError::Conflict("A restore is already under way.".into())
}

/// Receives the backup in the body and runs every check on it.
async fn receive(
    state: &AppState,
    params: &RestoreParams,
    headers: &HeaderMap,
    body: Body,
) -> AppResult<Restore> {
    let length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
        .ok_or_else(|| {
            AppError::BadRequest("The backup must be sent with a Content-Length header.".into())
        })?;
    if length > MAX_BACKUP_SIZE {
        return Err(AppError::PayloadTooLarge(format!(
            "A backup may be at most {} MiB large.",
            MAX_BACKUP_SIZE / (1024 * 1024)
        )));
    }

    let data_dir = state.config.data_dir.clone();
    let upload = blocking(move || Upload::create(&data_dir).map_err(BackupError::from)).await?;
    writer::write_new(&upload.path(), length, body.into_data_stream())
        .await
        .map_err(|err| match err {
            WriteError::Io(err) => AppError::Internal(err.into()),
            other => AppError::BadRequest(other.to_string()),
        })?;
    let options = Options {
        keep_config: params.keep_config,
    };
    blocking(move || upload.prepare(options)).await
}

/// Runs `work` on a blocking thread. A backup that cannot be restored is
/// the client's error (`400`); anything else is this server's.
async fn blocking<T, F>(work: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, BackupError> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) if err.is_the_backups() => Err(AppError::BadRequest(sentence(&err))),
        Ok(Err(err)) => Err(AppError::Internal(err.into())),
        Err(join) => Err(AppError::Internal(
            anyhow::Error::new(join).context("the restore check crashed"),
        )),
    }
}

/// `err` as a sentence: capitalized, like every other API message.
fn sentence(err: &BackupError) -> String {
    let text = err.to_string();
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}
