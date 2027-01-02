//! `/api/v1/fs/*`: browsing and changing the shared storage.
//!
//! | Endpoint            | Needs     | Does                                  |
//! |---------------------|-----------|---------------------------------------|
//! | `GET  /fs/list`     | –         | one folder's items and the disk meter |
//! | `GET  /fs/search`   | –         | names matching a query (NDJSON stream)|
//! | `POST /fs/mkdir`    | upload    | create a folder                       |
//! | `POST /fs/rename`   | rename    | rename one item                       |
//! | `POST /fs/move`     | move      | move items into a folder              |
//! | `POST /fs/delete`   | delete    | delete items                          |
//!
//! Paths are always relative to the storage root, with `/` separators
//! (`""` is the root). Hidden items exist only for admins (see
//! [`perms::check_visible`]).
//!
//! Batch operations (move, delete) handle each item on its own and report
//! per item, so one locked file does not stop the rest:
//! `200 {"done": [paths], "failed": [{"path", "code", "message"}]}`.

use std::{convert::Infallible, time::Duration};

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;
use tokio::sync::{Semaphore, mpsc};

use super::extract::{Json, Query};
use crate::{
    auth::{Principal, principal::Caller},
    db::audit::{self, Action, Actor, Entry},
    error::{AppError, AppResult},
    fs::{
        FsError, RelPath,
        disk::DiskUsage,
        ops::{self, Entry as Item},
        sanitize,
        search::{self, Limits},
    },
    net::Client,
    perms::{self, Perm},
    state::AppState,
};

/// Most items accepted in one move or delete request.
const MAX_BATCH: usize = 1000;
/// Longest accepted search query, in characters.
const MAX_QUERY_CHARS: usize = 200;
/// Searches running at the same time, at most. Each one walks the disk, so
/// a few parallel ones are plenty for a home server.
static SEARCHES: Semaphore = Semaphore::const_new(4);
/// Search results buffered between the walk and the network.
const SEARCH_BUFFER: usize = 64;
/// Paths listed in one audit entry, at most (the count is always exact).
const MAX_AUDITED_PATHS: usize = 50;

// ---------------------------------------------------------------- reading

#[derive(Deserialize)]
pub struct ListParams {
    #[serde(default)]
    path: String,
    /// Show hidden items (admins only; ignored for everyone else).
    #[serde(default, deserialize_with = "flag")]
    hidden: bool,
}

#[derive(Serialize)]
pub struct Listing {
    path: RelPath,
    items: Vec<Item>,
    /// `null` if the OS cannot tell.
    storage: Option<DiskUsage>,
}

/// `GET /api/v1/fs/list?path=Photos&hidden=1`
pub async fn list(
    State(state): State<AppState>,
    principal: Principal,
    Query(params): Query<ListParams>,
) -> AppResult<axum::Json<Listing>> {
    let path = visible_path(&principal, &params.path)?;
    let show_hidden = params.hidden && principal.is_admin();
    let storage = state.storage.clone();
    let listing = blocking(move || {
        let dir = storage.existing_dir(&path)?;
        let items = ops::list(&storage, &dir, show_hidden)?;
        Ok(Listing {
            path,
            items,
            storage: storage.disk.usage(),
        })
    })
    .await?;
    Ok(axum::Json(listing))
}

#[derive(Deserialize)]
pub struct SearchParams {
    #[serde(default)]
    q: String,
    /// The folder to search in (default: everywhere).
    #[serde(default)]
    path: String,
    #[serde(default, deserialize_with = "flag")]
    hidden: bool,
}

/// `GET /api/v1/fs/search?q=tax+2024&path=Docs`
///
/// Streams newline-delimited JSON while the tree is walked, so the first
/// results show up at once:
///
/// ```text
/// {"hit":{"path":"Docs/Taxes-2024.pdf","name":"Taxes-2024.pdf","type":"file",...}}
/// {"done":{"truncated":null,"visited":1234}}
/// ```
///
/// A missing `done` line means the search failed midway. When the client
/// disconnects, the walk stops.
pub async fn search(
    State(state): State<AppState>,
    principal: Principal,
    Query(params): Query<SearchParams>,
) -> AppResult<Response> {
    if params.q.chars().count() > MAX_QUERY_CHARS {
        return Err(AppError::BadRequest("The search text is too long.".into()));
    }
    let query = search::Query::parse(&params.q)
        .ok_or_else(|| AppError::BadRequest("Enter something to search for.".into()))?;
    let path = visible_path(&principal, &params.path)?;
    let show_hidden = params.hidden && principal.is_admin();
    let permit = SEARCHES
        .try_acquire()
        .map_err(|_| AppError::TooManyRequests {
            retry_after: Duration::from_secs(1),
        })?;

    // Resolve the folder first, so a bad path is a proper error response
    // rather than a broken stream.
    let storage = state.storage.clone();
    let start = blocking({
        let storage = storage.clone();
        move || storage.existing_dir(&path)
    })
    .await?;

    let (sender, receiver) = mpsc::channel::<Bytes>(SEARCH_BUFFER);
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let send = |line: serde_json::Value| sender.blocking_send(ndjson_line(&line)).is_ok();
        let done = search::search(
            &storage,
            &start,
            &query,
            show_hidden,
            Limits::default(),
            |hit| send(json!({ "hit": hit })),
        );
        if let Some(done) = done {
            send(json!({ "done": done }));
        }
    });

    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        let line = receiver.recv().await?;
        Some((Ok::<_, Infallible>(line), receiver))
    });
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
            // Tells nginx not to hold the stream back.
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

fn ndjson_line(value: &serde_json::Value) -> Bytes {
    let mut line = value.to_string();
    line.push('\n');
    Bytes::from(line)
}

// ---------------------------------------------------------------- writing

#[derive(Deserialize)]
pub struct MkdirRequest {
    /// The folder to create it in.
    #[serde(default)]
    path: String,
    name: String,
}

/// `POST /api/v1/fs/mkdir {"path": "Photos", "name": "2024"}` → `201` and
/// the new folder's listing entry.
pub async fn mkdir(
    State(state): State<AppState>,
    caller: Caller,
    client: Client,
    Json(request): Json<MkdirRequest>,
) -> AppResult<Response> {
    let principal = perms::require(&state, caller, Perm::Upload).await?;
    let parent = visible_path(&principal, &request.path)?;
    let target = new_item_path(&principal, &parent, &request.name)?;

    let storage = state.storage.clone();
    let item = blocking({
        let target = target.clone();
        move || ops::create_dir(&storage, &target)
    })
    .await?;
    record(
        &state,
        &principal,
        &client,
        Action::FolderCreated,
        &target,
        None,
    )
    .await;
    Ok((StatusCode::CREATED, axum::Json(item)).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameRequest {
    path: String,
    new_name: String,
}

/// `POST /api/v1/fs/rename {"path": "a/old.txt", "newName": "new.txt"}` →
/// `{"path": "a/new.txt"}`.
pub async fn rename(
    State(state): State<AppState>,
    caller: Caller,
    client: Client,
    Json(request): Json<RenameRequest>,
) -> AppResult<axum::Json<serde_json::Value>> {
    let principal = perms::require(&state, caller, Perm::Rename).await?;
    let path = visible_path(&principal, &request.path)?;
    let parent = path.parent().ok_or_else(root_is_fixed)?;
    // Validates the name (the resulting path is recomputed by `ops`).
    new_item_path(&principal, &parent, &request.new_name)?;

    let storage = state.storage.clone();
    let renamed = blocking({
        let path = path.clone();
        move || ops::rename(&storage, &path, &request.new_name)
    })
    .await?;
    let detail = json!({ "to": renamed });
    record(
        &state,
        &principal,
        &client,
        Action::Renamed,
        &path,
        Some(detail),
    )
    .await;
    Ok(axum::Json(json!({ "path": renamed })))
}

#[derive(Deserialize)]
pub struct MoveRequest {
    paths: Vec<String>,
    /// The destination folder.
    #[serde(default)]
    to: String,
}

/// `POST /api/v1/fs/move {"paths": ["a.txt", "Old"], "to": "Archive"}`
pub async fn move_items(
    State(state): State<AppState>,
    caller: Caller,
    client: Client,
    Json(request): Json<MoveRequest>,
) -> AppResult<axum::Json<BatchResult>> {
    let principal = perms::require(&state, caller, Perm::Move).await?;
    let to = visible_path(&principal, &request.to)?;
    let batch = Batch::parse(&principal, &request.paths)?;

    let storage = state.storage.clone();
    let destination = to.clone();
    let result = blocking(move || {
        // A missing destination fails the whole request, not every item.
        storage.existing_dir(&destination)?;
        Ok(batch.run(|path| ops::move_into(&storage, path, &destination).map(drop)))
    })
    .await?;
    if !result.done.is_empty() {
        let detail = audited_paths(&result.done);
        record(
            &state,
            &principal,
            &client,
            Action::Moved,
            &to,
            Some(detail),
        )
        .await;
    }
    Ok(axum::Json(result))
}

#[derive(Deserialize)]
pub struct DeleteRequest {
    paths: Vec<String>,
}

/// `POST /api/v1/fs/delete {"paths": ["a.txt", "Old"]}`
pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    client: Client,
    Json(request): Json<DeleteRequest>,
) -> AppResult<axum::Json<BatchResult>> {
    let principal = perms::require(&state, caller, Perm::Delete).await?;
    let batch = Batch::parse(&principal, &request.paths)?;

    let storage = state.storage.clone();
    let result = blocking(move || {
        let result = batch.run(|path| ops::delete(&storage, path));
        storage.disk.invalidate();
        Ok(result)
    })
    .await?;
    if !result.done.is_empty() {
        let detail = audited_paths(&result.done);
        let target = result.done[0].clone();
        record(
            &state,
            &principal,
            &client,
            Action::Deleted,
            &target,
            Some(detail),
        )
        .await;
    }
    Ok(axum::Json(result))
}

// ---------------------------------------------------------------- batches

/// The items of a move or delete request, validated.
struct Batch {
    /// Items to act on, outermost first (see [`ops::outermost`]).
    paths: Vec<RelPath>,
    /// Items rejected up front (bad or hidden paths).
    failed: Vec<Failure>,
}

#[derive(Debug, Serialize)]
pub struct BatchResult {
    done: Vec<RelPath>,
    failed: Vec<Failure>,
}

#[derive(Debug, Serialize)]
struct Failure {
    path: String,
    code: &'static str,
    message: String,
}

impl Failure {
    fn new(path: String, err: &FsError) -> Self {
        Self {
            path,
            code: err.code(),
            message: err.to_string(),
        }
    }
}

impl Batch {
    fn parse(principal: &Principal, paths: &[String]) -> AppResult<Self> {
        if paths.is_empty() {
            return Err(AppError::BadRequest("No items given.".into()));
        }
        if paths.len() > MAX_BATCH {
            return Err(AppError::BadRequest(format!(
                "At most {MAX_BATCH} items can be changed at once."
            )));
        }
        let mut valid = Vec::with_capacity(paths.len());
        let mut failed = Vec::new();
        for text in paths {
            let parsed = RelPath::parse(text).and_then(|path| {
                perms::check_visible(principal, &path)?;
                if path.is_root() {
                    return Err(FsError::InvalidPath(root_is_fixed().to_string()));
                }
                Ok(path)
            });
            match parsed {
                Ok(path) => valid.push(path),
                Err(err) => failed.push(Failure::new(text.clone(), &err)),
            }
        }
        Ok(Self {
            paths: ops::outermost(valid),
            failed,
        })
    }

    /// Applies `operation` to every item, collecting the outcomes.
    fn run(self, mut operation: impl FnMut(&RelPath) -> Result<(), FsError>) -> BatchResult {
        let mut done = Vec::with_capacity(self.paths.len());
        let mut failed = self.failed;
        for path in self.paths {
            match operation(&path) {
                Ok(()) => done.push(path),
                Err(err) => {
                    if let FsError::Io(source) = &err {
                        tracing::error!("cannot change {path:?}: {source}");
                    }
                    failed.push(Failure::new(path.to_string(), &err));
                }
            }
        }
        BatchResult { done, failed }
    }
}

fn audited_paths(paths: &[RelPath]) -> serde_json::Value {
    let listed: Vec<&RelPath> = paths.iter().take(MAX_AUDITED_PATHS).collect();
    json!({ "count": paths.len(), "paths": listed })
}

// ---------------------------------------------------------------- helpers

/// Parses a client path and applies the hidden-items rule.
pub(super) fn visible_path(principal: &Principal, text: &str) -> Result<RelPath, FsError> {
    let path = RelPath::parse(text)?;
    perms::check_visible(principal, &path)?;
    Ok(path)
}

/// Validates a new name for an item in `parent` and returns its path.
pub(super) fn new_item_path(
    principal: &Principal,
    parent: &RelPath,
    name: &str,
) -> AppResult<RelPath> {
    sanitize::check_new_name(name).map_err(FsError::from)?;
    perms::check_new_name_visible(principal, name)?;
    Ok(parent.join(name)?)
}

fn root_is_fixed() -> AppError {
    AppError::BadRequest("The storage root itself cannot be changed.".into())
}

/// Runs blocking file work on Tokio's blocking pool.
pub(super) async fn blocking<T, F>(work: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, FsError> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result.map_err(AppError::from),
        Err(join) => Err(AppError::Internal(
            anyhow::Error::new(join).context("a file operation crashed"),
        )),
    }
}

/// Writes an audit entry for a change that has already happened. A failure
/// here is logged rather than reported: the change itself succeeded, and
/// claiming otherwise would make the client retry it.
pub(super) async fn record(
    state: &AppState,
    principal: &Principal,
    client: &Client,
    action: Action,
    target: &RelPath,
    detail: Option<serde_json::Value>,
) {
    let (id, name) = match principal.user() {
        Some(user) => (Some(user.id), Some(user.username.clone())),
        None => (None, None),
    };
    let ip = client.ip;
    let target = target.to_string();
    let result = state
        .db
        .write(move |tx| {
            let actor = match (id, name.as_deref()) {
                (Some(id), Some(name)) => Actor::User { id, name },
                _ => Actor::Anonymous,
            };
            let mut entry = Entry::new(actor, action).ip(ip).target(&target);
            entry.detail = detail;
            audit::record(tx, &entry)
        })
        .await;
    if let Err(err) = result {
        tracing::error!("cannot write the audit log ({}): {err}", action.as_str());
    }
}

/// Query-string flags: `1`, `true`, `yes` and `on` are true, anything else
/// (and absence) false.
pub(super) fn flag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    let text = String::deserialize(deserializer)?;
    Ok(matches!(
        text.to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    ))
}
