//! Talking to GitHub: the release API and asset downloads.
//!
//! Plain blocking HTTPS (ureq + rustls), used from the CLI directly and from
//! the server inside `spawn_blocking`. No credentials are sent: the public
//! API allows 60 requests an hour per address, and the server caches its
//! answer (see [`super::check`]).

use std::{io::Read, sync::Arc, time::Duration};

use semver::Version;

use super::{
    UpdateError,
    release::{self, Release},
};
use crate::version;

/// Overrides where releases are looked up: the API URL of a repository,
/// e.g. `https://api.github.com/repos/<owner>/nanocloud`. For forks, mirrors
/// and testing; plain `http://` is then accepted too.
pub const RELEASES_URL_ENV: &str = "NANOCLOUD_RELEASES_URL";

/// Largest API answer we read (a page of releases is well under 1 MB).
const MAX_API_RESPONSE: u64 = 4 * 1024 * 1024;

/// How many releases to look through when pre-releases are wanted.
const RELEASES_PER_PAGE: u32 = 30;

/// Where releases come from, and the HTTP client to fetch them with.
pub struct Releases {
    /// API URL of the repository, without a trailing slash.
    api: String,
    agent: ureq::Agent,
}

impl Releases {
    /// The official repository (from `Cargo.toml`), unless
    /// [`RELEASES_URL_ENV`] says otherwise.
    pub fn from_env() -> Self {
        match std::env::var(RELEASES_URL_ENV) {
            Ok(url) if !url.trim().is_empty() => Self::new(url.trim(), false),
            _ => Self::new(&default_api_url(), true),
        }
    }

    /// Releases of the repository at `api`. With `https_only`, every request
    /// (including redirects and downloads) must use HTTPS.
    pub fn new(api: &str, https_only: bool) -> Self {
        Self {
            api: api.trim_end_matches('/').to_owned(),
            agent: agent(https_only),
        }
    }

    /// The API URL in use, for messages.
    pub fn api_url(&self) -> &str {
        &self.api
    }

    /// The newest release worth offering (see [`release::newest`]).
    pub fn latest(&self, include_prereleases: bool) -> Result<Release, UpdateError> {
        if include_prereleases {
            // `/releases/latest` never returns a pre-release.
            let json = self.get_api(&format!("/releases?per_page={RELEASES_PER_PAGE}"))?;
            release::newest(Release::list_from_json(&json)?, true).ok_or(UpdateError::NoReleases)
        } else {
            match self.get_api("/releases/latest") {
                Ok(json) => Release::from_json(&json),
                Err(UpdateError::NotFound) => Err(UpdateError::NoReleases),
                Err(err) => Err(err),
            }
        }
    }

    /// The release of one version (`--version`).
    pub fn tagged(&self, version: &Version) -> Result<Release, UpdateError> {
        match self.get_api(&format!("/releases/tags/v{version}")) {
            Ok(json) => Release::from_json(&json),
            Err(UpdateError::NotFound) => Err(UpdateError::NoSuchRelease(version.clone())),
            Err(err) => Err(err),
        }
    }

    /// Opens a download. Returns the body and its length, if announced.
    pub fn download(&self, url: &str) -> Result<(impl Read + use<>, Option<u64>), UpdateError> {
        let response = checked(self.agent.get(url).call())?;
        let length = response.body().content_length();
        Ok((response.into_body().into_reader(), length))
    }

    /// Fetches a small text file (the `SHA256SUMS`).
    pub fn download_text(&self, url: &str) -> Result<String, UpdateError> {
        read_text(checked(self.agent.get(url).call())?)
    }

    fn get_api(&self, path: &str) -> Result<String, UpdateError> {
        let response = self
            .agent
            .get(format!("{}{path}", self.api))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .call();
        read_text(checked(response)?)
    }
}

type Response = ureq::http::Response<ureq::Body>;

/// Passes successful responses on and turns the others into errors people
/// can act on.
fn checked(response: Result<Response, ureq::Error>) -> Result<Response, UpdateError> {
    let mut response = response.map_err(|err| UpdateError::Network(err.to_string()))?;
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(response);
    }
    // GitHub answers 403 (or 429) once the hourly limit is used up, and
    // says so in its headers; other 403s are real refusals.
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let exhausted = header("x-ratelimit-remaining").as_deref() == Some("0");
    if status == 429 || (status == 403 && exhausted) {
        let minutes = header("x-ratelimit-reset")
            .and_then(|reset| reset.parse::<i64>().ok())
            .map(|reset| ((reset - crate::clock::now_unix()).max(0) + 59) / 60);
        return Err(UpdateError::RateLimited { minutes });
    }
    if status == 404 {
        return Err(UpdateError::NotFound);
    }
    // GitHub explains refusals in a JSON `message`.
    let message = response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .ok()
        .and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok())
        .and_then(|json| json["message"].as_str().map(str::to_owned));
    Err(UpdateError::Network(match message {
        Some(message) => format!("the server answered {status}: {message}"),
        None => format!("the server answered {status}"),
    }))
}

fn read_text(response: Response) -> Result<String, UpdateError> {
    response
        .into_body()
        .with_config()
        .limit(MAX_API_RESPONSE)
        .read_to_string()
        .map_err(|err| match err {
            ureq::Error::BodyExceedsLimit(_) => {
                UpdateError::BadResponse("the answer is too large".into())
            }
            other => UpdateError::Network(other.to_string()),
        })
}

/// `https://github.com/<owner>/<repo>` (the crate's repository) →
/// `https://api.github.com/repos/<owner>/<repo>`.
fn default_api_url() -> String {
    let repository = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let path = repository
        .strip_prefix("https://github.com/")
        .expect("Cargo.toml `repository` is a github.com URL");
    format!("https://api.github.com/repos/{path}")
}

/// The HTTP client: TLS through rustls with the `ring` backend and
/// Mozilla's root certificates (no system certificate store needed, which
/// keeps static and container builds working). On Windows the OS certificate
/// store is used instead.
///
/// rustls deprecates its `ring` provider because it lacks post-quantum key
/// exchange. That protects secrets against future decryption; everything
/// fetched here is public, and `ring` builds for every release target
/// (including armv6) without cmake, which `aws-lc-rs` needs.
#[cfg(windows)]
fn root_certs() -> ureq::tls::RootCerts {
    // The OS verifier honours roots installed in the Windows store, which
    // TLS-inspecting corporate proxies rely on (the bundled Mozilla set
    // would fail with `UnknownIssuer`).
    ureq::tls::RootCerts::PlatformVerifier
}

#[cfg(not(windows))]
fn root_certs() -> ureq::tls::RootCerts {
    ureq::tls::RootCerts::WebPki
}

#[allow(deprecated)]
fn agent(https_only: bool) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(root_certs())
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(https_only)
        // Error statuses are handled by `checked`, which reads their headers.
        .http_status_as_error(false)
        // A generic name only: nothing about the installation is sent.
        .user_agent(format!("nanocloud/{}", version::VERSION))
        .timeout_connect(Some(Duration::from_secs(10)))
        // Per read rather than in total, so a slow link can still finish a
        // download, but a stalled one gives up.
        .timeout_per_read(Some(Duration::from_secs(30)))
        .build()
        .new_agent()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_api_url_points_at_the_crate_repository() {
        let url = default_api_url();
        assert!(url.starts_with("https://api.github.com/repos/"), "{url}");
        assert!(url.ends_with("/nanocloud"), "{url}");
    }

    #[test]
    fn a_trailing_slash_in_the_api_url_is_ignored() {
        assert_eq!(
            Releases::new("http://127.0.0.1:1/repo/", false).api_url(),
            "http://127.0.0.1:1/repo"
        );
    }
}
