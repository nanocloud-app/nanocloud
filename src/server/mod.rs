//! HTTP server lifecycle: serve, run background jobs, shut down gracefully.

mod conn;
mod lifecycle;

pub use lifecycle::Lifecycle;

use std::{sync::Arc, time::Duration};

use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;

use crate::{jobs, state::AppState, thumbs};

/// After a stop signal, in-flight requests get this long to finish. Long
/// transfers (a video being watched, a big download) are cut off after it,
/// so `docker stop` / `systemctl stop` never hang.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(8);

// A request waiting for its thumbnail sends nothing meanwhile.
const _: () = assert!(thumbs::MAX_WAIT.as_secs() < conn::Timeouts::DEFAULT.idle.as_secs());

/// Serves requests on `listener` until Ctrl-C / SIGTERM is received, or
/// [`Lifecycle`] is told to stop.
///
/// Shutdown order: stop accepting connections and the thumbnail helper → let
/// in-flight requests finish (up to [`DRAIN_TIMEOUT`]) → stop background jobs
/// → checkpoint the database so it is left as a single, self-contained file.
pub async fn run(listener: TcpListener, state: AppState) -> anyhow::Result<()> {
    let shutdown = state.lifecycle.stop_token();

    let janitor = tokio::spawn(jobs::run_janitor(state.clone(), shutdown.clone()));
    tokio::spawn({
        let shutdown = shutdown.clone();
        async move {
            shutdown_signal().await;
            tracing::info!("shutdown requested, finishing in-flight requests...");
            shutdown.cancel();
        }
    });

    // Requests waiting for a thumbnail are answered at once, so they do not
    // hold up the drain.
    let thumbnails = tokio::spawn({
        let shutdown = shutdown.clone();
        let thumbnails = Arc::clone(&state.thumbnails);
        async move {
            shutdown.cancelled().await;
            thumbnails.shut_down().await;
        }
    });

    let app = crate::build_app(state.clone()).layer(TraceLayer::new_for_http());
    let server = conn::serve(listener, app, conn::Timeouts::DEFAULT, shutdown.clone());

    let drain_deadline = async {
        shutdown.cancelled().await;
        tokio::time::sleep(DRAIN_TIMEOUT).await;
    };

    tokio::select! {
        () = server => {}
        () = drain_deadline => {
            tracing::warn!(
                "some requests did not finish within {}s and were closed",
                DRAIN_TIMEOUT.as_secs()
            );
        }
    }

    // Both branches above end only after the shutdown request, which also
    // stops the janitor.
    if let Err(err) = janitor.await {
        tracing::warn!("janitor task ended abnormally: {err}");
    }
    if let Err(err) = thumbnails.await {
        tracing::warn!("thumbnail shutdown ended abnormally: {err}");
    }
    if let Err(err) = state.db.checkpoint().await {
        tracing::warn!("final database checkpoint failed: {err}");
    }

    tracing::info!("NanoCloud stopped");
    Ok(())
}

/// Resolves when the process is asked to stop (Ctrl-C, or SIGTERM on Unix,
/// which is what `docker stop` and `systemctl stop` send).
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!("failed to listen for Ctrl-C: {err}");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                sigterm.recv().await;
            }
            Err(err) => {
                tracing::error!("failed to listen for SIGTERM: {err}");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
