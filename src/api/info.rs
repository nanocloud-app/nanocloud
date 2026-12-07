//! `GET /api/v1/info` — what is running: version, frontend build, install
//! type and optional features.
//!
//! Open pages poll this to notice that the server was updated underneath
//! them (the "NanoCloud was updated — reload" banner). The update check
//! (`GET /info/update`) is added in M8.

use axum::{
    Json,
    extract::State,
    http::{HeaderValue, header},
    response::IntoResponse,
};
use serde::Serialize;

use crate::{
    error::AppResult,
    state::AppState,
    version::{self, InstallType},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub version: &'static str,
    /// Build ID of the frontend; equals the `?v=` stamp in page URLs.
    pub build: String,
    pub install_type: InstallType,
    /// `os-arch`, e.g. `linux-aarch64`.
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
