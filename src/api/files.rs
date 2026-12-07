//! `/api/v1/files/*`: file contents.
//!
//! | Endpoint                  | Needs | Does                              |
//! |---------------------------|-------|-----------------------------------|
//! | `GET/HEAD /files/content` | –     | a file, for viewing or download   |
//!
//! `?path=Videos/film.mp4` shows the file in the browser when that is safe
//! (images, playable media, PDF, text) and downloads it otherwise;
//! `&download=1` always downloads. Range and conditional requests are
//! supported (see [`crate::stream`]), so videos can be seeked and
//! downloads resumed.
//!
//! Like listing, this needs no permission flag: anyone who may browse may
//! open files. Hidden files exist only for admins.

use axum::{
    extract::State,
    http::{HeaderMap, Method},
    response::Response,
};
use serde::Deserialize;

use super::{
    extract::Query,
    fs::{blocking, flag, visible_path},
};
use crate::{
    auth::Principal,
    db::settings,
    error::{AppError, AppResult},
    fs::FsError,
    state::AppState,
    stream::{self, Outgoing},
};

#[derive(Deserialize)]
pub struct ContentParams {
    #[serde(default)]
    path: String,
    /// Save the file instead of showing it.
    #[serde(default, deserialize_with = "flag")]
    download: bool,
}

/// `GET /api/v1/files/content?path=Videos/film.mp4[&download=1]`
pub async fn content(
    State(state): State<AppState>,
    principal: Principal,
    method: Method,
    headers: HeaderMap,
    Query(params): Query<ContentParams>,
) -> AppResult<Response> {
    let path = visible_path(&principal, &params.path)?;
    let Some(name) = path.name().map(str::to_owned) else {
        return Err(not_a_file());
    };

    // Resolve and check the type before opening: opening a FIFO or device
    // could block forever.
    let storage = state.storage.clone();
    let lookup = path.clone();
    let absolute = blocking(move || {
        let absolute = storage.existing(&lookup)?;
        let metadata =
            std::fs::metadata(&absolute).map_err(|err| FsError::from_io(err, &lookup))?;
        if metadata.is_file() {
            Ok(Some(absolute))
        } else {
            Ok(None)
        }
    })
    .await?
    .ok_or_else(not_a_file)?;

    let file = tokio::fs::File::open(&absolute)
        .await
        .map_err(|err| FsError::from_io(err, &path))?;

    let (total, per_download) = state
        .db
        .read(|conn| {
            Ok::<_, AppError>((
                settings::DOWNLOAD_RATE_LIMIT.get(conn)?,
                settings::DOWNLOAD_RATE_LIMIT_PER_DOWNLOAD.get(conn)?,
            ))
        })
        .await?;

    let outgoing = Outgoing {
        file,
        name,
        download: params.download,
        head_only: method == Method::HEAD,
        limits: state.downloads.buckets(total, per_download),
    };
    stream::respond(outgoing, &headers)
        .await
        .map_err(|err| FsError::from_io(err, &path).into())
}

fn not_a_file() -> AppError {
    AppError::BadRequest("Only files can be opened, not folders.".into())
}
