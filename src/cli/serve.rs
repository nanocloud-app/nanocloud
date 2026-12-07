//! `nanocloud serve` — starts the web server.

use std::net::{IpAddr, SocketAddr};

use anyhow::Context;
use clap::Args;

use crate::server;

/// Arguments for `nanocloud serve`.
#[derive(Debug, Args)]
pub struct ServeArgs {
    /// IP address to listen on. Use 127.0.0.1 to accept local connections only.
    #[arg(long, env = "NANOCLOUD_BIND", default_value = "0.0.0.0")]
    pub bind: IpAddr,

    /// TCP port to listen on.
    #[arg(long, short, env = "NANOCLOUD_PORT", default_value_t = 8080)]
    pub port: u16,
}

/// Builds the async runtime and runs the server until shutdown.
pub fn run(args: ServeArgs) -> anyhow::Result<()> {
    let addr = SocketAddr::new(args.bind, args.port);

    // A small, fixed number of worker threads is plenty for a home server
    // and keeps memory usage predictable on a Raspberry Pi.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads())
        .enable_all()
        .build()
        .context("failed to start the async runtime")?;

    runtime.block_on(server::run(addr, crate::build_app()))
}

/// Number of Tokio worker threads: one per CPU core, capped at four.
fn worker_threads() -> usize {
    const MAX_WORKERS: usize = 4;
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(MAX_WORKERS)
}
