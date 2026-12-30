//! The server's update check, behind `GET /api/v1/info/update`.
//!
//! It runs only when an admin opens the Info dialog. The answer is kept for
//! an hour (a failure for five minutes), so reopening the dialog, or several
//! admins doing so, costs GitHub at most one request an hour.

use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::Mutex;

use super::{
    UpdateError,
    github::Releases,
    release::{self, Release},
};
use crate::clock;

/// How long a successful answer is reused.
const FRESH_FOR: Duration = Duration::from_secs(60 * 60);
/// How long a failure is remembered before GitHub is asked again.
const FAILURE_FRESH_FOR: Duration = Duration::from_secs(5 * 60);
/// Release notes beyond this many characters are cut (the dialog links to
/// the full notes).
const MAX_NOTES_CHARS: usize = 4000;

/// The newest release, as shown in the Info dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatestRelease {
    pub version: String,
    /// The release page.
    pub url: String,
    pub published_at: Option<String>,
    pub notes: String,
    /// Newer than the running version.
    pub newer: bool,
}

/// One answer from GitHub, with when it was obtained.
#[derive(Debug, Clone)]
pub struct Checked {
    /// `Ok(None)`: the repository has no releases yet.
    pub result: Result<Option<LatestRelease>, String>,
    /// Unix seconds.
    pub checked_at: i64,
}

/// The cached update check. One per server.
pub struct UpdateCheck {
    releases: std::sync::Arc<Releases>,
    cache: Mutex<Option<(Instant, Checked)>>,
}

impl UpdateCheck {
    pub fn new(releases: Releases) -> Self {
        Self {
            releases: std::sync::Arc::new(releases),
            cache: Mutex::new(None),
        }
    }

    /// The newest release, from the cache while it is fresh.
    ///
    /// Concurrent callers wait for one request instead of each sending
    /// their own: the lock is held while GitHub is asked.
    pub async fn latest(&self) -> Checked {
        let mut cache = self.cache.lock().await;
        if let Some((at, checked)) = cache.as_ref() {
            let fresh_for = if checked.result.is_ok() {
                FRESH_FOR
            } else {
                FAILURE_FRESH_FOR
            };
            if at.elapsed() < fresh_for {
                return checked.clone();
            }
        }

        let releases = self.releases.clone();
        let result = tokio::task::spawn_blocking(move || fetch(&releases))
            .await
            .unwrap_or_else(|err| Err(format!("the update check crashed: {err}")));
        if let Err(err) = &result {
            tracing::warn!("update check failed: {err}");
        }
        let checked = Checked {
            result,
            checked_at: clock::now_unix(),
        };
        *cache = Some((Instant::now(), checked.clone()));
        checked
    }
}

/// Asks GitHub for the release this binary would update to. A pre-release
/// build also looks at pre-releases (see [`release::newest`]).
fn fetch(releases: &Releases) -> Result<Option<LatestRelease>, String> {
    let current = release::current_version();
    match releases.latest(!current.pre.is_empty()) {
        Ok(latest) => Ok(Some(summarize(&latest, &current))),
        Err(UpdateError::NoReleases) => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

fn summarize(release: &Release, current: &semver::Version) -> LatestRelease {
    let mut notes = release.notes.clone();
    if let Some((cut, _)) = notes.char_indices().nth(MAX_NOTES_CHARS) {
        notes.truncate(cut);
        notes.push('…');
    }
    LatestRelease {
        version: release.version.to_string(),
        url: release.url.clone(),
        published_at: release.published_at.clone(),
        notes,
        newer: release.is_newer_than(current),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_release_notes_are_shortened() {
        let release = Release {
            version: semver::Version::new(99, 0, 0),
            tag: "v99.0.0".into(),
            url: "https://example.invalid/r".into(),
            notes: "é".repeat(MAX_NOTES_CHARS + 10),
            published_at: None,
            prerelease: false,
            draft: false,
            assets: Vec::new(),
        };
        let summary = summarize(&release, &release::current_version());
        assert!(summary.newer);
        assert_eq!(summary.notes.chars().count(), MAX_NOTES_CHARS + 1);
        assert!(summary.notes.ends_with('…'));
    }

    #[tokio::test]
    async fn failed_update_checks_are_cached_too() {
        // Nothing listens on port 9 of the loopback address.
        let check = UpdateCheck::new(Releases::new("http://127.0.0.1:9/repo", false));
        let first = check.latest().await;
        assert!(first.result.is_err());
        let again = check.latest().await;
        assert_eq!(again.checked_at, first.checked_at);
    }
}
