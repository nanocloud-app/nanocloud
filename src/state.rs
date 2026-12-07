//! Shared application state, handed to every request handler.

use std::sync::Arc;

use crate::{config::Config, db::Db};

/// Everything a handler may need. Cloning is cheap (reference counted).
///
/// Later milestones add the auth throttle, embedded assets and build ID here.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Db,
}
