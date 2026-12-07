//! HTTP server lifecycle: serve, run background jobs, shut down gracefully.

use std::{future::IntoFuture, net::SocketAddr, time::Duration};

use anyhow::Context;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tower_http::trace::TraceLayer;

use crate::{jobs, state::AppState};

/// After a stop signal, in-flight requests get this long to finish. Long
/// transfers (a video being watched, a big download) are cut off after it,
/// so `docker stop` / `systemctl stop` never hang.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(8);

/// Serves requests on `listener` until Ctrl-C / SIGTERM is received.
///
/// Shutdown order: stop accepting connections → let in-flight requests
/// finish (up to [`DRAIN_TIMEOUT`]) → stop background jobs → checkpoint the
/// database so it is left as a single, self-contained file.
pub async fn run(listener: TcpListener, state: AppState) -> anyhow::Result<()> {
    let shutdown = CancellationToken::new();

    let janitor = tokio::spawn(jobs::run_janitor(state.clone(), shutdown.clone()));
    tokio::spawn({
        let shutdown = shutdown.clone();
        async move {
            shutdown_signal().await;
            tracing::info!("shutdown requested, finishing in-flight requests...");
            shutdown.cancel();
        }
    });

    let app = crate::build_app(state.clone()).layer(TraceLayer::new_for_http());
    // Handlers need the TCP peer address (client IP, trusted-proxy check).
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    let server = axum::serve(listener, service)
        .with_graceful_shutdown(shutdown.clone().cancelled_owned())
        .into_future();

    let drain_deadline = async {
        shutdown.cancelled().await;
        tokio::time::sleep(DRAIN_TIMEOUT).await;
    };

    let served = tokio::select! {
        result = server => result.context("server error"),
        () = drain_deadline => {
            tracing::warn!(
                "some requests did not finish within {}s and were closed",
                DRAIN_TIMEOUT.as_secs()
            );
            Ok(())
        }
    };

    // Also reached if the server failed on its own: stop the janitor either way.
    shutdown.cancel();
    if let Err(err) = janitor.await {
        tracing::warn!("janitor task ended abnormally: {err}");
    }
    if let Err(err) = state.db.checkpoint().await {
        tracing::warn!("final database checkpoint failed: {err}");
    }

    tracing::info!("NanoCloud stopped");
    served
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
