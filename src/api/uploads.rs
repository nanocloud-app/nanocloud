//! `/api/v1/uploads/*`: putting files into the storage.
//!
//! | Endpoint                          | Needs  | Does                            |
//! |-----------------------------------|--------|---------------------------------|
//! | `POST   /uploads`                 | upload | open (or resume) a session      |
//! | `GET    /uploads/{id}`            | –      | a session's progress            |
//! | `PUT    /uploads/{id}/chunks/{n}` | upload | store one chunk                 |
//! | `POST   /uploads/{id}/complete`   | upload | move the file into place        |
//! | `DELETE /uploads/{id}`            | –      | cancel, freeing the disk space  |
//! | `POST   /uploads/file`            | upload | a small file in one request     |
//!
//! Sessions belong to whoever opened them (an account, or the public as a
//! whole); for anyone else they are `404`. Seeing and cancelling one's own
//! session needs no permission, so an upload can always be cleaned up.
//! Data can take long to arrive, so the rights are checked again once it is
//! in, before anything changes. See [`crate::upload`] for how it all works.

use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use super::{
    extract::{Json, Query},
    fs::{flag, new_item_path, record, visible_path},
};
use crate::{
    auth::{Principal, principal::Caller},
    db::audit::Action,
    error::{AppError, AppResult},
    net::Client,
    perms::{self, Perm},
    state::AppState,
    upload::{
        UploadId,
        finish::Destination,
        session::{self, ChunkHeader, OpenRequest, Owner, Placed, Status},
    },
};

/// Optional request header: the CRC32C of a chunk, as 8 hex digits.
const CHUNK_CHECKSUM_HEADER: &str = "x-chunk-crc32c";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenBody {
    /// The destination folder.
    #[serde(default)]
    path: String,
    name: String,
    size: u64,
    fingerprint: String,
    /// Preferred chunk size; the answer says which one is used.
    chunk_size: Option<u64>,
    /// The file's modification time, Unix seconds.
    mtime: Option<i64>,
    /// Create the destination folder if it is missing (folder uploads).
    #[serde(default)]
    create_folders: bool,
}

/// `POST /api/v1/uploads {"path": "Photos", "name": "a.jpg", "size": 123,
/// "fingerprint": "…"}` → `201` with a new session, or `200` with an
/// existing one to resume (`"resumed": true`).
pub async fn open(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<OpenBody>,
) -> AppResult<Response> {
    let principal = perms::require(&state, caller, Perm::Upload).await?;
    let destination = destination(
        &principal,
        &body.path,
        &body.name,
        body.create_folders,
        body.mtime,
    )?;
    let request = OpenRequest {
        destination,
        size: body.size,
        fingerprint: body.fingerprint,
        chunk_size: body.chunk_size,
    };
    let opened = session::open(&state, Owner::of(&principal), request).await?;
    let status = if opened.resumed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, axum::Json(opened)).into_response())
}

/// `GET /api/v1/uploads/{id}` → the session's progress.
pub async fn status(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<String>,
) -> AppResult<axum::Json<Status>> {
    let id = upload_id(&id)?;
    let status = session::status(&state, Owner::of(&principal), &id).await?;
    Ok(axum::Json(status))
}

/// `PUT /api/v1/uploads/{id}/chunks/{n}` with the chunk as the raw body →
/// `204`. Sending a chunk that is already stored is fine (also `204`).
pub async fn chunk(
    State(state): State<AppState>,
    caller: Caller,
    Path((id, index)): Path<(String, String)>,
    headers: HeaderMap,
    body: Body,
) -> AppResult<StatusCode> {
    let principal = perms::require(&state, caller, Perm::Upload).await?;
    let id = upload_id(&id)?;
    let index: u32 = index
        .parse()
        .map_err(|_| AppError::BadRequest(format!("\"{index}\" is not a chunk number.")))?;
    let header = ChunkHeader {
        index,
        checksum: checksum(&headers)?,
        content_length: content_length(&headers)?,
    };
    session::write_chunk(
        &state,
        Owner::of(&principal),
        &id,
        header,
        body.into_data_stream(),
        may_upload(&state, caller),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/uploads/{id}/complete` → `201 {"path", "entry"}`; `409`
/// if chunks are missing or the name was taken meanwhile (the session is
/// kept either way).
pub async fn complete(
    State(state): State<AppState>,
    caller: Caller,
    client: Client,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let principal = perms::require(&state, caller, Perm::Upload).await?;
    let id = upload_id(&id)?;
    let still_allowed = may_upload(&state, caller);
    let placed = session::complete(&state, Owner::of(&principal), &id, still_allowed).await?;
    Ok(created(&state, &principal, &client, placed, "chunked").await)
}

/// `DELETE /api/v1/uploads/{id}` → `204`.
pub async fn cancel(
    State(state): State<AppState>,
    principal: Principal,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    let id = upload_id(&id)?;
    // Cancelling needs no permission, but still whoever asked for it.
    let still_allowed = state.db.read(move |conn| caller.current(conn).map(drop));
    session::cancel(&state, Owner::of(&principal), &id, still_allowed).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WholeParams {
    #[serde(default)]
    path: String,
    name: String,
    mtime: Option<i64>,
    #[serde(default, deserialize_with = "flag")]
    create_folders: bool,
}

/// `POST /api/v1/uploads/file?path=Docs&name=a.txt[&mtime=…]` with the
/// file as the raw body (at most 8 MiB) → `201 {"path", "entry"}`.
pub async fn whole(
    State(state): State<AppState>,
    caller: Caller,
    client: Client,
    Query(params): Query<WholeParams>,
    headers: HeaderMap,
    body: Body,
) -> AppResult<Response> {
    let principal = perms::require(&state, caller, Perm::Upload).await?;
    let destination_for = |principal: &Principal| {
        destination(
            principal,
            &params.path,
            &params.name,
            params.create_folders,
            params.mtime,
        )
    };
    let still_allowed = async {
        // Where they may put what can have changed as well.
        let now = perms::require(&state, caller, Perm::Upload).await?;
        destination_for(&now).map(drop)
    };
    let placed = session::upload_whole(
        &state,
        destination_for(&principal)?,
        content_length(&headers)?,
        body.into_data_stream(),
        still_allowed,
    )
    .await?;
    Ok(created(&state, &principal, &client, placed, "whole").await)
}

// ---------------------------------------------------------------- helpers

/// Asked again when the data is in: may the caller still upload?
async fn may_upload(state: &AppState, caller: Caller) -> AppResult<()> {
    perms::require(state, caller, Perm::Upload).await.map(drop)
}

/// Validates a destination the way creating an item is validated: the
/// folder must be visible to the principal, the name allowed.
fn destination(
    principal: &Principal,
    dir: &str,
    name: &str,
    create_folders: bool,
    mtime: Option<i64>,
) -> AppResult<Destination> {
    let dir = visible_path(principal, dir)?;
    new_item_path(principal, &dir, name)?;
    Ok(Destination {
        dir,
        name: name.to_owned(),
        create_folders,
        mtime,
    })
}

/// Records the upload in the audit log and answers `201`.
async fn created(
    state: &AppState,
    principal: &Principal,
    client: &Client,
    placed: Placed,
    how: &str,
) -> Response {
    let detail = json!({ "size": placed.entry.size, "via": how });
    record(
        state,
        principal,
        client,
        Action::Uploaded,
        &placed.path,
        Some(detail),
    )
    .await;
    let body = json!({ "path": placed.path, "entry": placed.entry });
    (StatusCode::CREATED, axum::Json(body)).into_response()
}

/// A session ID from the URL. A malformed one cannot exist.
fn upload_id(text: &str) -> AppResult<UploadId> {
    UploadId::parse(text).ok_or_else(|| AppError::NotFound("No such upload.".into()))
}

fn content_length(headers: &HeaderMap) -> AppResult<Option<u64>> {
    let Some(value) = headers.get(header::CONTENT_LENGTH) else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .and_then(|text| text.parse().ok())
        .map(Some)
        .ok_or_else(|| AppError::BadRequest("Invalid Content-Length header.".into()))
}

fn checksum(headers: &HeaderMap) -> AppResult<Option<u32>> {
    let Some(value) = headers.get(CHUNK_CHECKSUM_HEADER) else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .filter(|text| text.len() == 8)
        .and_then(|text| u32::from_str_radix(text, 16).ok())
        .map(Some)
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "The {CHUNK_CHECKSUM_HEADER} header must be 8 hex digits."
            ))
        })
}
