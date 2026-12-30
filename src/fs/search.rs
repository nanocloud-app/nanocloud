//! Recursive search by name.
//!
//! The tree is walked on every search (nothing is indexed), so the walk is
//! bounded by [`Limits`]. Hits are handed to a callback as they are found,
//! which lets the API stream them to the browser while the walk goes on,
//! and stop the walk as soon as the browser goes away.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use serde::Serialize;
use walkdir::WalkDir;

use super::{
    RelPath, Storage,
    ops::{self, Entry},
};

/// Bounds on one search, so a broad query on a huge tree stays cheap.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Hits reported at most.
    pub max_results: usize,
    /// Folders descended at most below the starting folder.
    pub max_depth: usize,
    /// Directory entries looked at, at most.
    pub max_visited: u64,
    /// Wall-clock time spent at most.
    pub max_time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_results: 500,
            max_depth: 32,
            max_visited: 200_000,
            max_time: Duration::from_secs(20),
        }
    }
}

/// A parsed search query: whitespace-separated terms that must all occur
/// in a name, ignoring case (`"tax 2024"` finds `"Taxes-2024.pdf"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    terms: Vec<String>,
}

impl Query {
    /// `None` if the text contains no terms.
    pub fn parse(text: &str) -> Option<Self> {
        let terms: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        (!terms.is_empty()).then_some(Self { terms })
    }

    pub fn matches(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.terms.iter().all(|term| name.contains(term.as_str()))
    }
}

/// One search result: a listing entry plus where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub path: RelPath,
    #[serde(flatten)]
    pub entry: Entry,
}

/// Which limit ended a search early.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Truncated {
    Results,
    Visited,
    Time,
}

/// How a search ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Done {
    /// `None` if the whole tree was searched (deeper folders than
    /// [`Limits::max_depth`] are never searched and do not count).
    pub truncated: Option<Truncated>,
    /// Directory entries looked at.
    pub visited: u64,
}

/// Searches below `start` (an absolute folder from
/// [`Storage::existing_dir`]), calling `on_hit` for each match.
///
/// Visibility is the same as in listings: hidden items (and everything
/// inside hidden folders) only with `show_hidden`, never the private
/// folder. Symlinks are reported if they stay inside the storage, but never
/// descended into, so link loops cannot trap the walk.
///
/// Returns `None` if `on_hit` returned `false` (the receiver is gone).
pub fn search(
    storage: &Storage,
    start: &Path,
    query: &Query,
    show_hidden: bool,
    limits: Limits,
    mut on_hit: impl FnMut(Hit) -> bool,
) -> Option<Done> {
    let started = Instant::now();
    let mut visited = 0u64;
    let mut found = 0usize;

    let walker = WalkDir::new(start)
        .follow_links(false)
        .min_depth(1)
        .max_depth(limits.max_depth)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|item| {
            // Prunes whole subtrees: hidden folders, the private folder,
            // and names that cannot be shown (not UTF-8).
            item.file_name()
                .to_str()
                .is_some_and(|name| ops::is_visible(storage, item.path(), name, show_hidden))
        });

    for item in walker {
        // Unreadable folders are skipped, like in a listing.
        let Ok(item) = item else { continue };
        visited += 1;
        if visited > limits.max_visited {
            return Some(done(Some(Truncated::Visited), visited - 1));
        }
        if started.elapsed() > limits.max_time {
            return Some(done(Some(Truncated::Time), visited));
        }

        // `filter_entry` already guarantees a UTF-8 name.
        let name = item.file_name().to_string_lossy();
        if !query.matches(&name) {
            continue;
        }
        let Some((kind, metadata)) = ops::inspect(storage, item.path(), item.file_type()) else {
            continue;
        };
        let Some(path) = storage.relative(item.path()) else {
            continue;
        };
        if found == limits.max_results {
            return Some(done(Some(Truncated::Results), visited));
        }
        found += 1;
        let hit = Hit {
            path,
            entry: ops::entry(name.into_owned(), kind, &metadata, None),
        };
        if !on_hit(hit) {
            return None;
        }
    }
    Some(done(None, visited))
}

fn done(truncated: Option<Truncated>, visited: u64) -> Done {
    Done { truncated, visited }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn fixture() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("Docs/Taxes/2024")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::create_dir_all(root.join(".nanocloud/uploads")).unwrap();
        fs::write(root.join("Docs/Taxes/2024/tax-return-2024.pdf"), "x").unwrap();
        fs::write(root.join("Docs/Taxes/notes.txt"), "x").unwrap();
        fs::write(root.join(".hidden/tax-secret.txt"), "x").unwrap();
        fs::write(root.join(".nanocloud/uploads/tax.part"), "x").unwrap();
        fs::write(root.join("Docs/.tax-hidden"), "x").unwrap();
        let storage = Storage::open(root).unwrap();
        (dir, storage)
    }

    fn run(storage: &Storage, query: &str, hidden: bool, limits: Limits) -> (Vec<String>, Done) {
        let mut paths = Vec::new();
        let done = search(
            storage,
            storage.root(),
            &Query::parse(query).unwrap(),
            hidden,
            limits,
            |hit| {
                paths.push(hit.path.to_string());
                true
            },
        )
        .unwrap();
        (paths, done)
    }

    #[test]
    fn query_matches_all_words_ignoring_case() {
        assert_eq!(Query::parse("  \t "), None);
        let query = Query::parse("TAX 2024").unwrap();
        assert!(query.matches("Taxes-2024.pdf"));
        assert!(!query.matches("Taxes.pdf"));
    }

    #[test]
    fn search_finds_matches_and_respects_visibility() {
        let (_dir, storage) = fixture();
        let (paths, done) = run(&storage, "tax", false, Limits::default());
        assert_eq!(paths, ["Docs/Taxes", "Docs/Taxes/2024/tax-return-2024.pdf"]);
        assert_eq!(done.truncated, None);

        let (paths, _) = run(&storage, "tax", true, Limits::default());
        assert_eq!(
            paths,
            [
                ".hidden/tax-secret.txt",
                "Docs/.tax-hidden",
                "Docs/Taxes",
                "Docs/Taxes/2024/tax-return-2024.pdf"
            ]
        );
    }

    #[test]
    fn search_stops_at_its_limits() {
        let (_dir, storage) = fixture();
        let few = Limits {
            max_results: 1,
            ..Limits::default()
        };
        let (paths, done) = run(&storage, "tax", false, few);
        assert_eq!(paths.len(), 1);
        assert_eq!(done.truncated, Some(Truncated::Results));

        let shallow = Limits {
            max_depth: 2,
            ..Limits::default()
        };
        let (paths, done) = run(&storage, "tax", false, shallow);
        assert_eq!(paths, ["Docs/Taxes"]);
        assert_eq!(done.truncated, None);

        let tiny = Limits {
            max_visited: 2,
            ..Limits::default()
        };
        let (_, done) = run(&storage, "tax", false, tiny);
        assert_eq!(done.truncated, Some(Truncated::Visited));
        assert_eq!(done.visited, 2);
    }

    #[test]
    fn search_stops_when_the_client_goes_away() {
        let (_dir, storage) = fixture();
        let query = Query::parse("t").unwrap();
        let mut calls = 0;
        let result = search(
            &storage,
            storage.root(),
            &query,
            false,
            Limits::default(),
            |_| {
                calls += 1;
                false
            },
        );
        assert_eq!(result, None);
        assert_eq!(calls, 1);
    }

    #[cfg(unix)]
    #[test]
    fn search_does_not_follow_symlinks() {
        let (_dir, storage) = fixture();
        // A loop, and a link to the private folder.
        std::os::unix::fs::symlink(
            storage.root().join("Docs"),
            storage.root().join("Docs/Taxes/loop"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            storage.root().join(".nanocloud"),
            storage.root().join("tax-internal"),
        )
        .unwrap();
        let (paths, done) = run(&storage, "o", false, Limits::default());
        assert_eq!(paths, ["Docs", "Docs/Taxes/loop", "Docs/Taxes/notes.txt"]);
        assert_eq!(done.truncated, None);
        let (paths, _) = run(&storage, "internal", false, Limits::default());
        assert!(paths.is_empty(), "{paths:?}");
    }
}
