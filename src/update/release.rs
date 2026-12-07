//! What a GitHub release says about itself, and which of its files this
//! binary needs.
//!
//! Releases are tagged `v<semver>` and carry one archive per platform,
//! `nanocloud-<version>-<platform>.tar.gz` (`.zip` for Windows), plus a
//! `SHA256SUMS` file listing the checksum of every archive.

use std::cmp::Ordering;

use semver::Version;
use serde::Deserialize;

use super::UpdateError;
use crate::version;

/// Name of the checksum file attached to every release.
pub const CHECKSUMS_ASSET: &str = "SHA256SUMS";

/// A published release, reduced to what the updater uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The git tag, e.g. `v4.1.0`.
    pub tag: String,
    /// The release page (notes and downloads).
    pub url: String,
    /// The release notes (Markdown), possibly empty.
    pub notes: String,
    /// RFC 3339 time of publication; absent for drafts.
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub draft: bool,
    pub assets: Vec<Asset>,
}

/// A file attached to a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    /// Size in bytes, as reported by GitHub.
    pub size: u64,
}

/// The fields of the GitHub release API (`/repos/…/releases/…`) we read.
#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

impl Release {
    /// Parses one release object.
    pub fn from_json(json: &str) -> Result<Self, UpdateError> {
        let raw: RawRelease = serde_json::from_str(json)
            .map_err(|err| UpdateError::BadResponse(format!("unexpected release data: {err}")))?;
        Self::from_raw(raw).ok_or_else(|| {
            UpdateError::BadResponse("the release tag is not a version number".into())
        })
    }

    /// Parses a list of releases. Entries whose tag is not a version (for
    /// example a `nightly` tag) are skipped.
    pub fn list_from_json(json: &str) -> Result<Vec<Self>, UpdateError> {
        let raw: Vec<RawRelease> = serde_json::from_str(json)
            .map_err(|err| UpdateError::BadResponse(format!("unexpected release list: {err}")))?;
        Ok(raw.into_iter().filter_map(Self::from_raw).collect())
    }

    fn from_raw(raw: RawRelease) -> Option<Self> {
        Some(Self {
            version: parse_tag(&raw.tag_name)?,
            tag: raw.tag_name,
            url: raw.html_url,
            notes: raw.body.unwrap_or_default().trim().to_owned(),
            published_at: raw.published_at,
            prerelease: raw.prerelease,
            draft: raw.draft,
            assets: raw
                .assets
                .into_iter()
                .map(|asset| Asset {
                    name: asset.name,
                    url: asset.browser_download_url,
                    size: asset.size,
                })
                .collect(),
        })
    }

    /// The archive built for `platform` (see [`version::platform`]).
    pub fn archive_for(&self, platform: &str) -> Option<&Asset> {
        let name = archive_name(&self.version, platform);
        self.assets.iter().find(|asset| asset.name == name)
    }

    /// The `SHA256SUMS` file.
    pub fn checksums(&self) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|asset| asset.name == CHECKSUMS_ASSET)
    }

    /// The day of publication, `YYYY-MM-DD`.
    pub fn published_on(&self) -> Option<&str> {
        self.published_at.as_deref().and_then(|ts| ts.get(..10))
    }

    /// Whether this release is newer than `current`.
    ///
    /// Semantic-version precedence: build metadata (`+…`) is ignored, and a
    /// pre-release is older than its final version (`4.1.0-rc.1 < 4.1.0`).
    pub fn is_newer_than(&self, current: &Version) -> bool {
        self.version.cmp_precedence(current) == Ordering::Greater
    }
}

/// The version in a tag: `v4.1.0` or `4.1.0`. `None` for other tags.
pub fn parse_tag(tag: &str) -> Option<Version> {
    let number = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
    Version::parse(number).ok()
}

/// File name of the release archive for `platform`.
pub fn archive_name(version: &Version, platform: &str) -> String {
    let extension = if platform.starts_with("windows-") {
        "zip"
    } else {
        "tar.gz"
    };
    format!("nanocloud-{version}-{platform}.{extension}")
}

/// The version of this binary.
pub fn current_version() -> Version {
    Version::parse(version::VERSION).expect("the crate version is valid semver")
}

/// The newest release worth offering, from a list in any order.
///
/// Drafts are never offered. Pre-releases only when `include_prereleases`
/// is set, which the updater does when it is itself a pre-release: people
/// testing `4.0.0-rc.1` get `rc.2`, everybody else only final versions.
pub fn newest(releases: Vec<Release>, include_prereleases: bool) -> Option<Release> {
    releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter(|release| include_prereleases || !release.prerelease)
        .max_by(|a, b| a.version.cmp_precedence(&b.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trimmed copy of a real GitHub API response.
    const RELEASE: &str = r#"{
        "url": "https://api.github.com/repos/o/nanocloud/releases/1",
        "html_url": "https://github.com/o/nanocloud/releases/tag/v4.1.0",
        "tag_name": "v4.1.0",
        "name": "NanoCloud 4.1.0",
        "draft": false,
        "prerelease": false,
        "published_at": "2027-01-15T10:12:00Z",
        "body": "  - Faster thumbnails\r\n- Fixes\n",
        "assets": [
            {"name": "SHA256SUMS", "size": 712,
             "browser_download_url": "https://github.com/o/nanocloud/releases/download/v4.1.0/SHA256SUMS"},
            {"name": "nanocloud-4.1.0-linux-arm64.tar.gz", "size": 4100000,
             "browser_download_url": "https://github.com/o/nanocloud/releases/download/v4.1.0/nanocloud-4.1.0-linux-arm64.tar.gz"},
            {"name": "nanocloud-4.1.0-linux-armv6.tar.gz", "size": 3900000,
             "browser_download_url": "https://github.com/o/nanocloud/releases/download/v4.1.0/nanocloud-4.1.0-linux-armv6.tar.gz"},
            {"name": "nanocloud-4.1.0-linux-armv7.tar.gz", "size": 3950000,
             "browser_download_url": "https://github.com/o/nanocloud/releases/download/v4.1.0/nanocloud-4.1.0-linux-armv7.tar.gz"},
            {"name": "nanocloud-4.1.0-windows-arm64.zip", "size": 4300000,
             "browser_download_url": "https://github.com/o/nanocloud/releases/download/v4.1.0/nanocloud-4.1.0-windows-arm64.zip"},
            {"name": "nanocloud-4.1.0-windows-x86_64.zip", "size": 4500000,
             "browser_download_url": "https://github.com/o/nanocloud/releases/download/v4.1.0/nanocloud-4.1.0-windows-x86_64.zip"}
        ]
    }"#;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn release(tag: &str, prerelease: bool, draft: bool) -> Release {
        Release {
            version: parse_tag(tag).unwrap(),
            tag: tag.into(),
            url: String::new(),
            notes: String::new(),
            published_at: None,
            prerelease,
            draft,
            assets: Vec::new(),
        }
    }

    #[test]
    fn parses_a_github_release() {
        let release = Release::from_json(RELEASE).unwrap();
        assert_eq!(release.version, version("4.1.0"));
        assert_eq!(release.tag, "v4.1.0");
        assert_eq!(release.notes, "- Faster thumbnails\r\n- Fixes");
        assert_eq!(release.published_on(), Some("2027-01-15"));
        assert_eq!(release.checksums().unwrap().size, 712);
        assert_eq!(release.assets.len(), 6);
    }

    #[test]
    fn picks_the_archive_for_each_platform() {
        let release = Release::from_json(RELEASE).unwrap();
        let name = |platform: &str| release.archive_for(platform).map(|a| a.name.as_str());

        assert_eq!(
            name("linux-arm64"),
            Some("nanocloud-4.1.0-linux-arm64.tar.gz")
        );
        assert_eq!(
            name("linux-armv6"),
            Some("nanocloud-4.1.0-linux-armv6.tar.gz")
        );
        assert_eq!(
            name("linux-armv7"),
            Some("nanocloud-4.1.0-linux-armv7.tar.gz")
        );
        assert_eq!(
            name("windows-x86_64"),
            Some("nanocloud-4.1.0-windows-x86_64.zip")
        );
        assert_eq!(
            name("windows-arm64"),
            Some("nanocloud-4.1.0-windows-arm64.zip")
        );
        // Not built for this release.
        assert_eq!(name("macos-arm64"), None);
        // The checksum file is never mistaken for an archive.
        assert_eq!(name("SHA256SUMS"), None);
    }

    #[test]
    fn this_binary_has_an_archive_name() {
        let name = archive_name(&current_version(), &version::platform());
        assert!(
            name.starts_with(&format!("nanocloud-{}-", version::VERSION)),
            "{name}"
        );
    }

    #[test]
    fn rejects_malformed_data() {
        assert!(matches!(
            Release::from_json("{\"message\": \"Not Found\"}"),
            Err(UpdateError::BadResponse(_))
        ));
        assert!(matches!(
            Release::from_json(
                &RELEASE.replace("v4.1.0\",\n        \"name", "nightly\",\n        \"name")
            ),
            Err(UpdateError::BadResponse(_))
        ));
    }

    #[test]
    fn list_skips_tags_that_are_not_versions() {
        let list = format!(
            "[{RELEASE}, {}]",
            RELEASE.replace("\"tag_name\": \"v4.1.0\"", "\"tag_name\": \"nightly\"")
        );
        let releases = Release::list_from_json(&list).unwrap();
        assert_eq!(releases.len(), 1);
    }

    #[test]
    fn tags_with_and_without_v() {
        assert_eq!(parse_tag("v4.0.0-rc.2"), Some(version("4.0.0-rc.2")));
        assert_eq!(parse_tag("4.0.1"), Some(version("4.0.1")));
        assert_eq!(parse_tag("latest"), None);
    }

    #[test]
    fn compares_by_semver_precedence() {
        let newer =
            |tag: &str, current: &str| release(tag, false, false).is_newer_than(&version(current));

        assert!(newer("v4.1.0", "4.0.0"));
        assert!(newer("v4.0.0", "4.0.0-rc2"));
        assert!(newer("v4.0.0-rc2", "4.0.0-rc1"));
        assert!(newer("v4.0.0-rc.10", "4.0.0-rc.9"));
        assert!(newer("v4.0.0-rc1", "4.0.0-dev"));
        assert!(!newer("v4.0.0", "4.0.0"));
        assert!(!newer("v4.0.0+build.7", "4.0.0"));
        assert!(!newer("v3.9.9", "4.0.0"));
    }

    #[test]
    fn newest_skips_drafts_and_prereleases_unless_asked() {
        let list = || {
            vec![
                release("v4.0.0", false, false),
                release("v4.1.0-rc.1", true, false),
                release("v4.0.1", false, false),
                release("v4.2.0", false, true),
            ]
        };
        assert_eq!(newest(list(), false).unwrap().tag, "v4.0.1");
        assert_eq!(newest(list(), true).unwrap().tag, "v4.1.0-rc.1");
        assert_eq!(newest(Vec::new(), true), None);
    }
}
