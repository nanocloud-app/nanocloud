//! Release checks against GitHub and the guided binary updater used by
//! `nanocloud update`.
//!
//! - [`release`]: what a release is, which of its files fits this binary,
//!   and version comparison;
//! - [`github`]: fetching release data and downloads over HTTPS;
//! - [`check`]: the server's cached check for the Info dialog;
//! - [`install`]: verifying, unpacking and swapping in a new binary, and
//!   rolling back.
//!
//! The command-line flow that ties these together is `cli/update.rs`.
//! Container installs are never changed in place: they are updated by
//! pulling a new image ([`docker_instructions`]).
//!
//! The updater does not touch the database schema: the new version
//! migrates it on its first start, with its own backup (see
//! `db::migrate`), so there is a single upgrade path for every install.

pub mod check;
pub mod github;
pub mod install;
pub mod release;

use std::path::PathBuf;

use semver::Version;

/// Everything that can stop an update check or an update.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("cannot reach the release server: {0}")]
    Network(String),

    #[error("GitHub's limit of requests from this network is used up; try again {}", retry_in(*minutes))]
    RateLimited { minutes: Option<i64> },

    #[error("not found on the release server")]
    NotFound,

    #[error("no releases have been published yet")]
    NoReleases,

    #[error("there is no release {0}")]
    NoSuchRelease(Version),

    #[error("{0}")]
    BadResponse(String),

    #[error("release {version} has no download for {platform}")]
    NoAssetForPlatform { version: Version, platform: String },

    #[error("release {0} has no SHA256SUMS file, so its download cannot be verified")]
    NoChecksums(Version),

    #[error("SHA256SUMS has no entry for {0}")]
    NoChecksumFor(String),

    #[error(
        "checksum mismatch: expected {expected}, got {actual}. The download is corrupt or was tampered with"
    )]
    ChecksumMismatch { expected: String, actual: String },

    #[error("the release archive is unusable: {0}")]
    BadArchive(String),

    #[error("the new binary {} does not work here: {reason}", path.display())]
    BrokenBinary { path: PathBuf, reason: String },

    #[error("{} is not writable", .0.display())]
    NotWritable(PathBuf),

    #[error("there is no previous version to go back to ({} does not exist)", .0.display())]
    NothingToRollBack(PathBuf),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// "in 14 minutes", or "later" when GitHub did not say.
fn retry_in(minutes: Option<i64>) -> String {
    match minutes {
        Some(1) => "in 1 minute".into(),
        Some(minutes) => format!("in {minutes} minutes"),
        None => "later".into(),
    }
}

/// Container image of the official releases, e.g.
/// `ghcr.io/<owner>/nanocloud` (from the crate's repository URL).
pub fn docker_image() -> String {
    let repository = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let path = repository
        .strip_prefix("https://github.com/")
        .unwrap_or("nanocloud/nanocloud");
    format!("ghcr.io/{}", path.to_lowercase())
}

/// How to update a container install, one command per line.
pub fn docker_instructions() -> String {
    format!(
        "  With Docker Compose:  docker compose pull && docker compose up -d\n  \
         With plain Docker:    docker pull {}:latest\n                        \
         then remove the container and start it again with the same options.\n  \
         Your data lives in the /data volume and is kept.",
        docker_image()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_name_is_lowercase_ghcr() {
        let image = docker_image();
        assert!(image.starts_with("ghcr.io/"), "{image}");
        assert_eq!(image, image.to_lowercase());
        assert!(docker_instructions().contains(&image));
    }
}
