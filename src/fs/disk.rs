//! Disk usage of the storage volume (the storage meter).
//!
//! Asking the OS is cheap, but the list endpoint is called constantly, so
//! the answer is cached for a few seconds and dropped after every write
//! made through NanoCloud.

use std::{
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::Serialize;

/// How long a measurement is reused.
const CACHE_TTL: Duration = Duration::from_secs(5);

/// Space on the volume that holds the storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskUsage {
    pub total_bytes: u64,
    /// Space NanoCloud can still write (excludes blocks reserved for root).
    pub free_bytes: u64,
    pub used_bytes: u64,
}

#[derive(Debug)]
pub struct DiskCache {
    path: PathBuf,
    cached: Mutex<Option<(Instant, DiskUsage)>>,
}

impl DiskCache {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            cached: Mutex::new(None),
        }
    }

    /// Current usage, measured at most every few seconds. `None` if the OS
    /// can't tell (the meter is then hidden).
    pub fn usage(&self) -> Option<DiskUsage> {
        let mut cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, usage)) = *cached
            && at.elapsed() < CACHE_TTL
        {
            return Some(usage);
        }
        let usage = measure(&self.path)?;
        *cached = Some((Instant::now(), usage));
        Some(usage)
    }

    /// Forgets the cached value, e.g. after a delete.
    pub fn invalidate(&self) {
        *self.cached.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn measure(path: &std::path::Path) -> Option<DiskUsage> {
    match fs4::statvfs(path) {
        Ok(stats) => {
            let total = stats.total_space();
            Some(DiskUsage {
                total_bytes: total,
                free_bytes: stats.available_space(),
                // Used = everything not free, counting reserved blocks as
                // used (that is what `df` shows).
                used_bytes: total.saturating_sub(stats.free_space()),
            })
        }
        Err(err) => {
            tracing::warn!("cannot measure disk usage of {}: {err}", path.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_usage_is_measured_and_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path().to_owned());
        let usage = cache.usage().expect("the test volume can be measured");
        assert!(usage.total_bytes > 0);
        assert!(usage.used_bytes <= usage.total_bytes);
        assert!(usage.free_bytes <= usage.total_bytes);
        assert!(cache.cached.lock().unwrap().is_some());
        cache.invalidate();
        assert!(cache.cached.lock().unwrap().is_none());
    }
}
