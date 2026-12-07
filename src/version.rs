//! Build and platform information.
//!
//! Used by `--version`, the startup banner, `/api/v1/info` and (later) the
//! updater, which needs to know which release asset matches this binary.

/// The NanoCloud version, taken from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Operating system and CPU architecture this binary was built for, in the
/// form used by release asset names, e.g. `linux-aarch64` or `windows-x86_64`.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}
