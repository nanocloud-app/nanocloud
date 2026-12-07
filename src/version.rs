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

/// How this copy of NanoCloud was installed. Decides how updates are
/// offered: a binary install can update itself, a container is updated by
/// pulling a new image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallType {
    Binary,
    Docker,
}

/// Environment variable set by the official Docker image.
pub const INSTALL_ENV: &str = "NANOCLOUD_INSTALL";

/// The install type, read once from [`INSTALL_ENV`] (`docker` → Docker,
/// anything else or unset → binary).
pub fn install_type() -> InstallType {
    static INSTALL: std::sync::OnceLock<InstallType> = std::sync::OnceLock::new();
    *INSTALL.get_or_init(|| match std::env::var(INSTALL_ENV) {
        Ok(value) if value.eq_ignore_ascii_case("docker") => InstallType::Docker,
        _ => InstallType::Binary,
    })
}
