//! Shared application state, handed to every request handler.

use std::sync::Arc;

use crate::{config::Config, db::Db, web::Frontend};

/// Everything a handler may need. Cloning is cheap (reference counted).
///
/// Later milestones add the auth throttle here.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Db,
    /// The embedded frontend (rendered pages and build ID).
    pub web: Arc<Frontend>,
}
