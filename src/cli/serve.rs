//! `nanocloud serve` — starts the web server.

use std::{
    net::{IpAddr, SocketAddr, UdpSocket},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use clap::Args;
use tokio::net::TcpListener;

use super::location::DataLocation;
use crate::{
    bootstrap::{self, StartupReport},
    config::{Config, Overrides},
    data_dir,
    fs::modes::CreateMode,
    server,
    state::AppState,
    version,
};

/// How long work still running after the server stopped (a database query
/// on a blocking thread) may take before the runtime is dropped anyway.
const RUNTIME_SHUTDOWN: Duration = Duration::from_secs(5);

/// Arguments for `nanocloud serve`. Each one overrides `config.toml`.
#[derive(Debug, Args)]
pub struct ServeArgs {
    /// IP address to listen on [default: 0.0.0.0]. Use 127.0.0.1 to accept
    /// local connections only.
    #[arg(long, env = "NANOCLOUD_BIND")]
    pub bind: Option<IpAddr>,

    /// TCP port to listen on [default: 8080].
    #[arg(long, short, env = "NANOCLOUD_PORT")]
    pub port: Option<u16>,

    #[command(flatten)]
    pub storage: StorageArgs,
}

/// The storage settings, shared by `serve` and `doctor` (so the check sees
/// what the server would use). Each one overrides `config.toml`.
#[derive(Debug, Args)]
pub struct StorageArgs {
    /// The shared storage directory [default: <data>/storage].
    #[arg(long, env = "NANOCLOUD_STORAGE_DIR")]
    pub storage_dir: Option<PathBuf>,

    /// Permissions of new files, e.g. 0664, or "system" for the umask
    /// [default: system]. Linux and macOS only.
    #[arg(long, env = "NANOCLOUD_NEW_FILE_MODE", value_name = "MODE")]
    pub new_file_mode: Option<CreateMode>,

    /// Permissions of new folders, e.g. 0775, or "system" for the umask
    /// [default: system]. Linux and macOS only.
    #[arg(long, env = "NANOCLOUD_NEW_DIR_MODE", value_name = "MODE")]
    pub new_dir_mode: Option<CreateMode>,
}

impl StorageArgs {
    /// The overrides these arguments make.
    pub fn overrides(&self) -> Overrides {
        Overrides {
            storage_dir: self
                .storage_dir
                .as_ref()
                .map(|dir| std::path::absolute(dir).unwrap_or_else(|_| dir.clone())),
            new_file_mode: self.new_file_mode,
            new_dir_mode: self.new_dir_mode,
            ..Overrides::default()
        }
    }
}

/// Prepares the data directory and database, then runs the server until
/// shutdown. A restore asked for over the API stops it, is applied, and the
/// server starts again, in this process.
pub fn run(data: &DataLocation, args: ServeArgs) -> anyhow::Result<()> {
    println!(
        "Starting NanoCloud {} ({})...",
        version::VERSION,
        version::platform()
    );
    println!();

    let overrides = Overrides {
        bind: args.bind,
        port: args.port,
        ..args.storage.overrides()
    };
    println!("Data directory: {} {}", data.dir().display(), data.why());
    // Held until the server has stopped: no second server, and no restore.
    let lock = data_dir::lock(data.dir())?;
    loop {
        let (state, report) = bootstrap::bootstrap(data.dir(), overrides.clone())?;
        print_startup_report(&state.config, &report);
        let lifecycle = Arc::clone(&state.lifecycle);
        serve_until_stopped(state, report.setup_token.as_deref())?;

        // The runtime is gone, and with it every database connection.
        let Some((restore, origin)) = lifecycle.take_restore() else {
            return Ok(());
        };
        match restore.apply(&lock, &origin) {
            Ok(Some(backup)) => tracing::info!(
                "backup restored; what it replaced is in {}",
                backup.display()
            ),
            Ok(None) => tracing::info!("backup restored"),
            Err(err) => tracing::error!("restore failed, starting on the current data: {err}"),
        }
        println!();
    }
}

/// Runs the server on a runtime of its own, dropped (with every task and
/// whatever they hold) once the server has stopped.
fn serve_until_stopped(state: AppState, setup_token: Option<&str>) -> anyhow::Result<()> {
    // A small, fixed number of worker threads is plenty for a home server
    // and keeps memory usage predictable on a Raspberry Pi.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads())
        .enable_all()
        .build()
        .context("failed to start the async runtime")?;

    let served = runtime.block_on(async {
        let addr = SocketAddr::new(state.config.bind, state.config.port);
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("failed to listen on {addr} (is the port already in use?)"))?;
        print_urls(listener.local_addr()?, setup_token);
        server::run(listener, state).await
    });
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN);
    served
}

/// Reports what startup did: database and storage status.
fn print_startup_report(config: &Config, report: &StartupReport) {
    let migration = &report.migration;
    if migration.from == 0 {
        println!("Database initialized.");
    } else if migration.from < migration.to {
        println!(
            "Database upgraded (schema {} → {}).",
            migration.from, migration.to
        );
        if let Some(backup) = &migration.backup {
            println!("  Backup of the previous version: {}", backup.display());
        }
    } else {
        println!("Database ready.");
    }

    if report.storage_created {
        println!(
            "Storage directory created: {}",
            config.storage_dir.display()
        );
    } else {
        println!("Storage: {}", config.storage_dir.display());
    }
    print_new_item_modes(config);
    if report.storage_problems > 0 {
        println!(
            "Warning: NanoCloud cannot change {} item(s) at the top of the storage \
             (owner or permissions).",
            report.storage_problems
        );
        println!("  Run `nanocloud doctor` for the list and how to fix it.");
    }
    println!();
}

/// Reports the configured permissions of new items, when there are any.
fn print_new_item_modes(config: &Config) {
    let modes = config.new_items;
    if modes.is_system() {
        return;
    }
    if cfg!(unix) {
        println!("New files: {}, new folders: {}", modes.file, modes.dir);
    } else {
        println!(
            "Note: new_file_mode and new_dir_mode are ignored on Windows; new items \
             inherit the permissions of their folder."
        );
    }
}

/// Prints the URLs NanoCloud can be reached at.
///
/// Until the first administrator exists, the URLs point at the setup page
/// and carry the one-time setup token.
fn print_urls(addr: SocketAddr, setup_token: Option<&str>) {
    let path = match setup_token {
        Some(token) => {
            println!("First-run setup: open this link to create the administrator account.");
            println!("Keep it private: whoever opens it first can claim this server.");
            format!("/setup?token={token}")
        }
        None => {
            println!("Open:");
            String::new()
        }
    };
    if version::install_type() == version::InstallType::Docker {
        print_docker_url(addr.port(), &path);
    } else if addr.ip().is_unspecified() {
        // Listening on all interfaces: localhost always works, and the LAN
        // address is what other devices on the network need.
        println!("  http://localhost:{}{path}", addr.port());
        if let Some(lan_ip) = lan_ip() {
            println!("  {}{path}", url(SocketAddr::new(lan_ip, addr.port())));
        }
    } else {
        println!("  {}{path}", url(addr));
    }
    println!();
}

/// Prints the URL of a server running in a container.
///
/// The container's own address and port mean nothing outside it, and only
/// the host knows which port it published (`-p 80:8080` makes it 80), so
/// the URL has placeholders rather than an address that may be wrong.
pub(super) fn print_docker_url(port: u16, path: &str) {
    for line in docker_url_lines(port, path) {
        println!("  {line}");
    }
}

fn docker_url_lines(port: u16, path: &str) -> [String; 3] {
    [
        format!("http://<host>:<port>{path}"),
        format!(
            "<host>: this machine's address. <port>: the port published for the container's port {port}"
        ),
        format!(
            "(with `-p 80:{port}`, leave out \":<port>\"; with host networking, it is {port})."
        ),
    ]
}

/// Formats a socket address as an `http://` URL (`SocketAddr`'s display
/// already adds the brackets IPv6 addresses need).
fn url(addr: SocketAddr) -> String {
    format!("http://{addr}")
}

/// Best guess at this machine's LAN address.
///
/// "Connecting" a UDP socket sends no packet; it only asks the OS which local
/// address it would use to reach the destination (a reserved documentation
/// address). Returns `None` without a network.
fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("192.0.2.1", 80)).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// Number of Tokio worker threads: one per CPU core, capped at four.
fn worker_threads() -> usize {
    const MAX_WORKERS: usize = 4;
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(MAX_WORKERS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_url_names_the_container_port_without_claiming_it_is_published() {
        let lines = docker_url_lines(8080, "/setup?token=abc");
        assert_eq!(lines[0], "http://<host>:<port>/setup?token=abc");
        assert!(lines[1].contains("container's port 8080"));
        assert!(lines[2].contains("-p 80:8080"));
        assert!(!lines.iter().any(|line| line.contains("localhost")));
    }
}
