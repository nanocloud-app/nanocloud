//! Shared application state, handed to every request handler.

use std::sync::Arc;

use crate::{
    auth::{setup::SetupStatus, throttle::LoginThrottle},
    config::Config,
    db::Db,
    fs::Storage,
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
    /// Whether the first admin has been created.
    pub setup: Arc<SetupStatus>,
}
