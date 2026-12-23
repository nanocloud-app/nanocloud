//! Stopping the server from inside: a restore needs the database closed,
//! and `nanocloud serve` starts the server again once it is applied.

use std::sync::Mutex;

use tokio_util::sync::CancellationToken;

use crate::backup::{Origin, restore::Restore};

/// Shared by the server and its handlers (see [`AppState`](crate::state::AppState)).
#[derive(Default)]
pub struct Lifecycle {
    stop: CancellationToken,
    restore: Mutex<Option<(Restore, Origin)>>,
}

impl Lifecycle {
    /// Cancelled when the server is to stop.
    pub fn stop_token(&self) -> CancellationToken {
        self.stop.clone()
    }

    /// Stops the server so that `restore` is applied, then started again.
    /// `false` (and `restore` dropped) if another one is already waiting.
    pub fn restart_with(&self, restore: Restore, origin: Origin) -> bool {
        let mut pending = self.pending();
        if pending.is_some() {
            return false;
        }
        *pending = Some((restore, origin));
        self.stop.cancel();
        true
    }

    /// `true` once a restore is waiting for the server to stop.
    pub fn is_restoring(&self) -> bool {
        self.pending().is_some()
    }

    /// The restore to apply, once the server has stopped.
    pub fn take_restore(&self) -> Option<(Restore, Origin)> {
        self.pending().take()
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Option<(Restore, Origin)>> {
        // Nothing can be left half-done behind a panic here.
        self.restore
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
