//! `GET /api/v1/info` — what is running: version, frontend build, install
//! type and optional features.
//!
//! Open pages poll this to notice that the server was updated underneath
//! them (the "NanoCloud was updated — reload" banner).
//!
//! `GET /api/v1/info/update` (admins) — whether a newer release exists. The
//! Info dialog asks only when it is opened; nothing polls GitHub.

use axum::{
    Json,
    extract::State,
    http::{HeaderValue, header},
    response::IntoResponse,
};
use serde::Serialize;

use crate::{
    auth::principal::Admin,
    db::settings,
    error::AppResult,
    state::AppState,
    update::check::LatestRelease,
    version::{self, InstallType},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub version: &'static str,
    /// Build ID of the frontend; equals the `?v=` stamp in page URLs.
    pub build: String,
    pub install_type: InstallType,
    /// Release platform name, e.g. `linux-arm64` (see `version::platform`).
    pub platform: String,
    pub capabilities: Capabilities,
}

/// Optional compile-time features.
#[derive(Serialize)]
pub struct Capabilities {
    pub thumbnails: bool,
    pub tls: bool,
}

pub async fn info(State(state): State<AppState>) -> AppResult<impl IntoResponse> {
    let info = Info {
        version: version::VERSION,
        build: state.web.build()?,
        install_type: version::install_type(),
        platform: version::platform(),
        capabilities: Capabilities {
            thumbnails: cfg!(feature = "thumbnails"),
            tls: cfg!(feature = "tls"),
        },
    };
    // Must never come from a cache: its whole point is to detect changes.
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(info),
    ))
}

/// The answer of `GET /info/update`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: &'static str,
    /// Decides the hint: `nanocloud update`, or pulling a new image.
    pub install_type: InstallType,
    pub status: UpdateStatus,
    /// The newest release, when the check succeeded and one exists.
    pub latest: Option<LatestRelease>,
    /// When GitHub was asked (unix seconds); answers are cached for an hour.
    pub checked_at: Option<i64>,
    /// Why the check failed (`status = failed`).
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateStatus {
    /// Turned off in the settings: GitHub is not contacted.
    Disabled,
    UpToDate,
    Available,
    Failed,
}

pub async fn update(State(state): State<AppState>, _admin: Admin) -> AppResult<impl IntoResponse> {
    let mut info = UpdateInfo {
        current_version: version::VERSION,
        install_type: version::install_type(),
        status: UpdateStatus::Disabled,
        latest: None,
        checked_at: None,
        error: None,
    };

    if state
        .db
        .read(|conn| settings::UPDATE_CHECK.get(conn))
        .await?
    {
        let checked = state.updates.latest().await;
        info.checked_at = Some(checked.checked_at);
        match checked.result {
            Ok(latest) => {
                let newer = latest.as_ref().is_some_and(|release| release.newer);
                info.status = if newer {
                    UpdateStatus::Available
                } else {
                    UpdateStatus::UpToDate
                };
                info.latest = latest;
            }
            Err(message) => {
                info.status = UpdateStatus::Failed;
                info.error = Some(message);
            }
        }
    }

    // Answers change with the settings and the cache; never store them.
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(info),
    ))
}
