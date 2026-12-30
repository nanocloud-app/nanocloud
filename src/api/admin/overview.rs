//! `GET /api/v1/admin/overview` (the status page) and
//! `GET /api/v1/admin/audit` (the audit log).

use axum::extract::State;
use serde::{Deserialize, Serialize};

use crate::{
    api::extract::Query,
    auth::{principal::Admin, session},
    clock,
    db::{
        audit::{self, LoggedEntry},
        sessions::{self, Whose},
        settings,
        uploads::{self, Summary},
        users::{self, Role},
    },
    error::{AppError, AppResult},
    fs::disk::DiskUsage,
    state::AppState,
    thumbs::Status,
    version::{self, InstallType},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    version: &'static str,
    install_type: InstallType,
    platform: String,
    /// When the server started (unix seconds).
    started_at: i64,
    uptime_seconds: i64,
    /// `None` if the volume cannot be measured.
    disk: Option<DiskUsage>,
    /// Unfinished uploads and the disk space they reserve.
    uploads: Summary,
    active_sessions: usize,
    users: UserCounts,
    thumbnails: Thumbnails,
}

#[derive(Serialize)]
pub struct Thumbnails {
    enabled: bool,
    helper: Helper,
}

/// What the thumbnail helper is doing.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Helper {
    /// Thumbnails are turned off.
    Off,
    /// None is running; one starts when there is work.
    Idle,
    Running,
    /// It failed too often; nothing is made for a while.
    Paused,
    /// The program file was replaced.
    RestartNeeded,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserCounts {
    total: usize,
    admins: usize,
    disabled: usize,
}

/// `GET /api/v1/admin/overview`
pub async fn overview(State(state): State<AppState>, _: Admin) -> AppResult<axum::Json<Overview>> {
    let now = clock::now_unix();
    let idle_cutoff = now - session::IDLE_TIMEOUT.as_secs() as i64;
    let (uploads, active_sessions, users, thumbnails) = state
        .db
        .read(move |conn| -> rusqlite::Result<_> {
            let all = users::list(conn)?;
            let users = UserCounts {
                total: all.len(),
                admins: all.iter().filter(|user| user.role == Role::Admin).count(),
                disabled: all.iter().filter(|user| user.disabled).count(),
            };
            let active = sessions::list_active(conn, Whose::Everyone, now, idle_cutoff)?.len();
            let thumbnails = settings::THUMBNAILS.get(conn)?;
            Ok((uploads::summary(conn)?, active, users, thumbnails))
        })
        .await?;
    let helper = match state.thumbnails.status() {
        _ if !thumbnails => Helper::Off,
        Status::Idle => Helper::Idle,
        Status::Running { .. } => Helper::Running,
        Status::Paused { .. } => Helper::Paused,
        Status::RestartNeeded => Helper::RestartNeeded,
    };
    Ok(axum::Json(Overview {
        version: version::VERSION,
        install_type: version::install_type(),
        platform: version::platform(),
        started_at: state.started_at,
        uptime_seconds: (now - state.started_at).max(0),
        disk: state.storage.disk.usage(),
        uploads,
        active_sessions,
        users,
        thumbnails: Thumbnails {
            enabled: thumbnails,
            helper,
        },
    }))
}

/// Entries per page unless the client asks otherwise, and the most it may
/// ask for.
const DEFAULT_PAGE: u32 = 100;
const MAX_PAGE: u32 = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditParams {
    /// Entries older than this ID (the `nextBefore` of the previous page).
    before: Option<i64>,
    /// An action or a group of them: `login` matches `login.ok` and
    /// `login.fail`.
    action: Option<String>,
    limit: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditPage {
    entries: Vec<LoggedEntry>,
    /// Pass as `before` to get the next (older) page; `None` on the last.
    next_before: Option<i64>,
}

/// `GET /api/v1/admin/audit?before=&action=&limit=`: the audit log, newest
/// first.
pub async fn audit(
    State(state): State<AppState>,
    _: Admin,
    Query(params): Query<AuditParams>,
) -> AppResult<axum::Json<AuditPage>> {
    let action = params.action.filter(|action| !action.is_empty());
    if let Some(action) = &action
        && !action.chars().all(|c| c.is_ascii_lowercase() || c == '.')
    {
        return Err(AppError::BadRequest(
            "An action filter looks like `login` or `fs.delete`.".into(),
        ));
    }
    let limit = params.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
    let filter = audit::Filter {
        before: params.before,
        action,
        limit,
    };
    let entries = state
        .db
        .read(move |conn| audit::query(conn, &filter))
        .await?;
    let next_before = if entries.len() == limit as usize {
        entries.last().map(|entry| entry.id)
    } else {
        None
    };
    Ok(axum::Json(AuditPage {
        entries,
        next_before,
    }))
}
