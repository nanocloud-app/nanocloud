//! NanoCloud executable entry point.
//!
//! This file stays deliberately thin: it sets up logging, parses the command
//! line and hands control to the matching command in [`nanocloud::cli`].
//! All real functionality lives in the library crate so that integration
//! tests can exercise it in-process.

use std::process::ExitCode;

use clap::Parser;
use nanocloud::cli::Cli;

fn main() -> ExitCode {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    glibc::keep_large_allocations_returnable();
    init_logging();

    let cli = Cli::parse();
    match nanocloud::cli::run(cli) {
        Ok(code) => code,
        Err(err) => {
            // `{:#}` prints the whole context chain on one line, e.g.
            // "failed to start server: address already in use".
            eprintln!("Error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

/// Configures `tracing` to log to stdout.
///
/// The level can be overridden with the standard `RUST_LOG` variable, e.g.
/// `RUST_LOG=debug nanocloud serve` or `RUST_LOG=nanocloud=trace`.
fn init_logging() {
    use std::io::IsTerminal;
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("nanocloud=info,tower_http=info"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        // Colours only on a terminal: journald, Docker logs and files get
        // plain text.
        .with_ansi(std::io::stdout().is_terminal())
        .compact()
        .init();
}

/// glibc's allocator, tuned so memory goes back to the OS.
///
/// Each login hashes with Argon2 in 19 MiB of memory, on whichever blocking
/// thread is free. glibc serves big allocations with `mmap` and returns
/// them on free, but after the first such free it raises that threshold to
/// the freed size. From then on, the 19 MiB come from the thread's own
/// malloc arena and stay there: a few logins left a 7 MB server at 160 MB.
/// Setting the threshold explicitly turns the raising off.
///
/// The release builds for Linux use musl, whose allocator does not do this;
/// this is for builds against glibc (e.g. `cargo install` on a Pi).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod glibc {
    use std::ffi::c_int;

    /// `M_MMAP_THRESHOLD` from glibc's `<malloc.h>`.
    const M_MMAP_THRESHOLD: c_int = -3;
    /// Allocations from this size on get their own mapping (glibc starts
    /// at 128 KiB; this keeps mid-sized I/O buffers on the heap).
    const THRESHOLD: c_int = 1024 * 1024;

    unsafe extern "C" {
        fn mallopt(param: c_int, value: c_int) -> c_int;
    }

    pub fn keep_large_allocations_returnable() {
        // SAFETY: `mallopt` only changes allocator settings; it is called
        // before any other thread exists, with a documented parameter.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, THRESHOLD);
        }
    }
}
