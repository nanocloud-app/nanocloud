//! `/api/v1/files/*`: file contents.
//!
//! | Endpoint                    | Needs | Does                              |
//! |-----------------------------|-------|-----------------------------------|
//! | `GET/HEAD /files/content`   | –     | a file, for viewing or download   |
//! | `GET/HEAD /files/thumbnail` | –     | a small preview of a photo        |
//!
//! `?path=Videos/film.mp4` shows the file in the browser when that is safe
//! (images, playable media, PDF, text) and downloads it otherwise;
//! `&download=1` always downloads. Range and conditional requests are
//! supported (see [`crate::stream`]), so videos can be seeked and
//! downloads resumed.
//!
//! `/files/thumbnail?path=Photos/beach.jpg&v=…` answers with a small square
//! JPEG (PNG if the picture has see-through parts), see [`crate::thumbs`].
//! `v` is the version of the file the caller saw in a listing,
//! `<size>-<mtime>-<revision>`: when it is right, the browser may keep the
//! answer for good.
//!
//! Like listing, these need no permission flag: anyone who may browse may
//! open files. Hidden files exist only for admins.

use std::{fs::Metadata, path::PathBuf};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use super::{
    extract::Query,
    fs::{blocking, flag, visible_path},
};
use crate::{
    auth::Principal,
    db::settings,
    error::{AppError, AppResult},
    fs::{FsError, RelPath},
    state::AppState,
    stream::{self, Outgoing},
    thumbs::{self, Key, Outcome, render::Kind},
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
    let (absolute, _) = regular_file(&state, &path).await?;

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

/// Where the file at `path` is. It is checked to be a regular file before
/// anyone opens it: opening a FIFO or device could block forever.
async fn regular_file(state: &AppState, path: &RelPath) -> AppResult<(PathBuf, Metadata)> {
    let storage = state.storage.clone();
    let lookup = path.clone();
    blocking(move || {
        let absolute = storage.existing(&lookup)?;
        let metadata =
            std::fs::metadata(&absolute).map_err(|err| FsError::from_io(err, &lookup))?;
        Ok(metadata.is_file().then_some((absolute, metadata)))
    })
    .await?
    .ok_or_else(not_a_file)
}

// ── Thumbnails ───────────────────────────────────────────────────────

/// Extensions that get thumbnails. The content decides the actual format.
const THUMBNAIL_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "jpe", "png", "gif", "webp"];

/// Seconds a browser is asked to wait before it asks a busy server again.
const RETRY_AFTER: &str = "5";

#[derive(Deserialize)]
pub struct ThumbnailParams {
    #[serde(default)]
    path: String,
    /// The version of the file the caller knows: `<size>-<mtime>-<revision>`.
    v: Option<String>,
}

/// `GET /api/v1/files/thumbnail?path=Photos/beach.jpg[&v=…]`
pub async fn thumbnail(
    State(state): State<AppState>,
    principal: Principal,
    Query(params): Query<ThumbnailParams>,
) -> AppResult<Response> {
    let path = visible_path(&principal, &params.path)?;
    if path.name().is_none() {
        return Err(not_a_file());
    }
    let enabled = state.db.read(|conn| settings::THUMBNAILS.get(conn)).await?;
    if !enabled {
        return Ok(no_answer(NoAnswer::Off));
    }
    let (absolute, metadata) = regular_file(&state, &path).await?;
    let extension = path.name().and_then(|name| name.rsplit_once('.'));
    let supported = extension.is_some_and(|(_, extension)| {
        THUMBNAIL_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    if !supported {
        return Ok(no_answer(NoAnswer::NoThumbnail));
    }

    let key = Key::of(absolute, &metadata);
    Ok(
        match state.thumbnails.thumbnail(key, path.to_string()).await {
            Outcome::Thumb { thumb, size, mtime } => {
                let made_from = mtime.map(|mtime| format!("{size}-{mtime}-{}", thumbs::REVISION));
                // Only the URL that names this version may be kept for good.
                let cache = if params.v.is_some() && params.v == made_from {
                    "private, max-age=31536000, immutable"
                } else {
                    "private, no-cache"
                };
                let content_type = match thumb.kind {
                    Kind::Jpeg => "image/jpeg",
                    Kind::Png => "image/png",
                };
                (
                    [
                        (header::CONTENT_TYPE, content_type),
                        (header::CACHE_CONTROL, cache),
                    ],
                    thumb.data.clone(),
                )
                    .into_response()
            }
            Outcome::NoThumbnail => no_answer(NoAnswer::NoThumbnail),
            Outcome::Busy => no_answer(NoAnswer::Busy),
            Outcome::RestartNeeded => no_answer(NoAnswer::RestartNeeded),
        },
    )
}

/// Why a request gets no thumbnail.
#[derive(Clone, Copy)]
enum NoAnswer {
    Off,
    NoThumbnail,
    Busy,
    RestartNeeded,
}

/// The usual error body, with its own code and caching.
fn no_answer(why: NoAnswer) -> Response {
    let (status, code, message, cache) = match why {
        NoAnswer::Off => (
            StatusCode::NOT_FOUND,
            "thumbnails_off",
            "Thumbnails are turned off.",
            "no-store",
        ),
        // For a day, not for good: a later release may support the file.
        NoAnswer::NoThumbnail => (
            StatusCode::NOT_FOUND,
            "no_thumbnail",
            "There is no thumbnail for this file.",
            "private, max-age=86400",
        ),
        NoAnswer::Busy => (
            StatusCode::SERVICE_UNAVAILABLE,
            "thumbnail_busy",
            "Thumbnails are busy. Try again shortly.",
            "no-store",
        ),
        NoAnswer::RestartNeeded => (
            StatusCode::SERVICE_UNAVAILABLE,
            "restart_needed",
            "Restart NanoCloud to get thumbnails back.",
            "no-store",
        ),
    };
    let mut response = (
        status,
        [(header::CACHE_CONTROL, cache)],
        Json(json!({ "error": { "code": code, "message": message } })),
    )
        .into_response();
    if matches!(why, NoAnswer::Busy) {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static(RETRY_AFTER));
    }
    response
}

fn not_a_file() -> AppError {
    AppError::BadRequest("Only files can be opened, not folders.".into())
}
