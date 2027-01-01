//! Shared application state, handed to every request handler.

use std::sync::Arc;

use crate::{
    auth::{setup::SetupStatus, throttle::LoginThrottle},
    config::Config,
    db::Db,
    fs::Storage,
    jobs::JanitorSignal,
    server::Lifecycle,
    stream::DownloadThrottle,
    thumbs::Thumbnailer,
    update::check::UpdateCheck,
    upload::Uploads,
    web::Frontend,
};

/// Everything a handler may need. Cloning is cheap (reference counted).
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Db,
    /// The shared storage space.
    pub storage: Arc<Storage>,
    /// The embedded frontend (rendered pages and build ID).
    pub web: Arc<Frontend>,
    /// Failed-login counters (in memory).
    pub throttle: Arc<LoginThrottle>,
    /// The bandwidth shared by all downloads, when it is limited.
    pub downloads: Arc<DownloadThrottle>,
    /// Uploads in progress: locks and write slots.
    pub uploads: Arc<Uploads>,
    /// Makes thumbnails of photos, one at a time.
    pub thumbnails: Arc<Thumbnailer>,
    /// Whether the first admin has been created.
    pub setup: Arc<SetupStatus>,
    /// The cached check for a newer release (Info dialog).
    pub updates: Arc<UpdateCheck>,
    /// When this process started (unix seconds), for the uptime.
    pub started_at: i64,
    /// Wakes the background clean-up when its schedule setting changes.
    pub janitor: Arc<JanitorSignal>,
    /// Stopping the server, to restore a backup.
    pub lifecycle: Arc<Lifecycle>,
}
