//! NanoCloud — a minimal, self-hosted file manager.
//!
//! The crate is a *modular monolith*: one process, one binary, with clear
//! module boundaries. Dependencies only point downward:
//!
//! ```text
//!   cli ─► server ─► api (HTTP handlers, thin)
//!                     │
//!                     ▼
//!   auth · perms · fs · upload · stream · update · web   (services)
//!                     │
//!                     ▼
//!               db · fs::platform                         (I/O)
//! ```
//!
//! See `project_structure.md` at the repository root for the full map.

pub mod api;
pub mod bootstrap;
pub mod cli;
pub mod clock;
pub mod config;
pub mod data_dir;
pub mod db;
pub mod error;
pub mod hash;
pub mod jobs;
pub mod net;
pub mod server;
pub mod state;
pub mod version;
pub mod web;

// Modules below are placeholders that are filled in by later milestones
// (see plan.md). They are declared now so the module map is visible from
// day one.
pub mod auth;
pub mod fs;
pub mod perms;
pub mod stream;
pub mod update;
pub mod upload;

/// Builds the complete HTTP application.
///
/// This is the single place where the router is assembled. Both the real
/// server ([`server::run`]) and the integration tests call it, so tests always
/// exercise exactly what production serves.
pub fn build_app(state: state::AppState) -> axum::Router {
    api::router(state)
}
