//! Build and platform information.
//!
//! Used by `--version`, the startup banner, `/api/v1/info` and the updater,
//! which needs to know which release asset matches this binary.

/// The NanoCloud version, taken from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The target triple this binary was compiled for, e.g.
/// `aarch64-unknown-linux-musl` (recorded by `build.rs`).
pub const TARGET: &str = env!("NANOCLOUD_TARGET");

/// Operating system and CPU architecture this binary was built for, in the
/// form used by release asset names, e.g. `linux-arm64` or `windows-x86_64`.
pub fn platform() -> String {
    platform_of(TARGET)
}

/// The release platform name for a target triple.
///
/// The names follow what people call their hardware rather than the triple:
/// `arm64` (Pi 3/4/5 on a 64-bit OS, Apple Silicon, Windows on ARM), `armv7` (32-bit Pi OS),
/// `armv6` (Pi Zero / Pi 1), `x86_64`. The C library is not part of the
/// name: Linux releases are static musl builds that run on any distribution.
pub fn platform_of(triple: &str) -> String {
    let arch = triple.split('-').next().unwrap_or_default();
    let arch = match arch {
        "aarch64" | "arm64" => "arm64",
        "x86_64" | "amd64" => "x86_64",
        "i586" | "i686" => "x86",
        // `arm-…` is the ARMv6 target (Raspberry Pi Zero and Pi 1).
        "arm" | "armv6" => "armv6",
        other if other.starts_with("armv7") => "armv7",
        other => other,
    };
    let os = if triple.contains("-linux") {
        "linux"
    } else if triple.contains("-darwin") {
        "macos"
    } else if triple.contains("-windows") {
        "windows"
    } else {
        std::env::consts::OS
    };
    format!("{os}-{arch}")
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

/// The install type, decided once: Docker when [`INSTALL_ENV`] is `docker`
/// (set by the official image) or when `/.dockerenv` exists (any Docker
/// container), a binary install otherwise.
pub fn install_type() -> InstallType {
    static INSTALL: std::sync::OnceLock<InstallType> = std::sync::OnceLock::new();
    *INSTALL.get_or_init(|| {
        let env = std::env::var(INSTALL_ENV).ok();
        install_type_from(env.as_deref(), std::path::Path::new("/.dockerenv").exists())
    })
}

/// [`install_type`] from its inputs: the value of [`INSTALL_ENV`] and
/// whether `/.dockerenv` exists.
pub fn install_type_from(env: Option<&str>, dockerenv: bool) -> InstallType {
    match env {
        Some(value) if value.eq_ignore_ascii_case("docker") => InstallType::Docker,
        // An explicit `binary` wins over the marker file, for people who
        // run a downloaded binary inside a container they manage.
        Some(value) if value.eq_ignore_ascii_case("binary") => InstallType::Binary,
        _ if dockerenv => InstallType::Docker,
        _ => InstallType::Binary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_is_detected_from_the_variable_or_the_marker_file() {
        assert_eq!(install_type_from(None, false), InstallType::Binary);
        assert_eq!(
            install_type_from(Some("docker"), false),
            InstallType::Docker
        );
        assert_eq!(
            install_type_from(Some("Docker"), false),
            InstallType::Docker
        );
        assert_eq!(install_type_from(None, true), InstallType::Docker);
        assert_eq!(install_type_from(Some("binary"), true), InstallType::Binary);
        assert_eq!(install_type_from(Some("other"), false), InstallType::Binary);
    }

    #[test]
    fn release_targets_have_the_documented_platform_names() {
        let cases = [
            ("aarch64-unknown-linux-musl", "linux-arm64"),
            ("x86_64-unknown-linux-musl", "linux-x86_64"),
            ("x86_64-unknown-linux-gnu", "linux-x86_64"),
            ("armv7-unknown-linux-musleabihf", "linux-armv7"),
            ("arm-unknown-linux-musleabihf", "linux-armv6"),
            ("aarch64-apple-darwin", "macos-arm64"),
            ("x86_64-apple-darwin", "macos-x86_64"),
            ("x86_64-pc-windows-msvc", "windows-x86_64"),
            ("aarch64-pc-windows-msvc", "windows-arm64"),
        ];
        for (triple, expected) in cases {
            assert_eq!(platform_of(triple), expected, "{triple}");
        }
    }
}
