//! HTTP server lifecycle: bind, serve, and shut down gracefully.

use std::net::SocketAddr;

use anyhow::Context;
use axum::Router;
use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;

use crate::version;

/// Binds to `addr` and serves `app` until Ctrl-C / SIGTERM is received.
///
/// On shutdown the server stops accepting new connections and waits for
/// in-flight requests to finish before returning.
pub async fn run(addr: SocketAddr, app: Router) -> anyhow::Result<()> {
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to listen on {addr}"))?;

    print_banner(listener.local_addr()?);

    let app = app.layer(TraceLayer::new_for_http());
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("server error")?;

    tracing::info!("NanoCloud stopped");
    Ok(())
}

/// Prints the human-friendly startup message shown on the console.
fn print_banner(addr: SocketAddr) {
    // When listening on all interfaces, "localhost" is the URL that always
    // works. Otherwise show the exact address (`SocketAddr` adds the
    // brackets IPv6 addresses need in URLs).
    let url = if addr.ip().is_unspecified() {
        format!("http://localhost:{}", addr.port())
    } else {
        format!("http://{addr}")
    };

    println!(
        "Starting NanoCloud {} ({})...",
        version::VERSION,
        version::platform()
    );
    println!();
    println!("Open:");
    println!("  {url}");
    println!();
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

    tracing::info!("shutdown requested, finishing in-flight requests...");
}
