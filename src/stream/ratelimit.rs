//! Optional download rate limits, so streaming a film to one device does
//! not use all of a home connection's upload bandwidth.
//!
//! Two limits can be set (both off by default, see
//! [`crate::db::settings::DOWNLOAD_RATE_LIMIT`]): one for all downloads
//! together, and one for each download on its own. Both are token buckets
//! with one second of burst; a chunk that overdraws a bucket makes its
//! stream wait until the bucket has refilled.

use std::{
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::body::Bytes;
use futures_util::{Stream, StreamExt, stream};
// Tokio's clock, so tests can run with paused (simulated) time.
use tokio::time::Instant;

/// A token bucket that hands out bytes at a fixed rate.
#[derive(Debug)]
pub struct Bucket {
    /// Bytes per second; also the bucket's capacity (one second of burst).
    rate: u64,
    state: Mutex<BucketState>,
}

#[derive(Debug)]
struct BucketState {
    /// Bytes that may be sent right now. Negative while a stream is
    /// waiting for bytes it has already taken.
    tokens: f64,
    updated: Instant,
}

impl Bucket {
    /// A full bucket for `rate` bytes per second (`rate` > 0).
    pub fn new(rate: u64) -> Self {
        Self {
            rate,
            state: Mutex::new(BucketState {
                tokens: rate as f64,
                updated: Instant::now(),
            }),
        }
    }

    pub fn rate(&self) -> u64 {
        self.rate
    }

    /// Takes `bytes` from the bucket and returns how long the caller must
    /// wait before sending them (zero if the bucket had enough).
    pub fn take(&self, bytes: u64, now: Instant) -> Duration {
        let rate = self.rate as f64;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let refill = now.saturating_duration_since(state.updated).as_secs_f64() * rate;
        state.tokens = (state.tokens + refill).min(rate) - bytes as f64;
        state.updated = now;
        if state.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-state.tokens / rate)
        }
    }
}

/// The bucket shared by all downloads. It is replaced when the limit
/// changes, so a new setting applies to downloads that start afterwards.
#[derive(Debug, Default)]
pub struct DownloadThrottle {
    shared: Mutex<Option<Arc<Bucket>>>,
}

impl DownloadThrottle {
    /// The buckets a new download must draw from, given the current limits
    /// in bytes per second (0 = unlimited).
    pub fn buckets(&self, total: u64, per_download: u64) -> Vec<Arc<Bucket>> {
        let mut buckets = Vec::with_capacity(2);
        let mut shared = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if total == 0 {
            *shared = None;
        } else {
            let current = match shared.as_ref() {
                Some(bucket) if bucket.rate() == total => Arc::clone(bucket),
                _ => Arc::new(Bucket::new(total)),
            };
            *shared = Some(Arc::clone(&current));
            buckets.push(current);
        }
        if per_download > 0 {
            buckets.push(Arc::new(Bucket::new(per_download)));
        }
        buckets
    }
}

/// A stream of file chunks.
pub type ByteStream = Pin<Box<dyn Stream<Item = io::Result<Bytes>> + Send>>;

/// Slows `chunks` down to what `buckets` allow. Without buckets the stream
/// is returned as is.
pub fn throttle(chunks: ByteStream, buckets: Vec<Arc<Bucket>>) -> ByteStream {
    if buckets.is_empty() {
        return chunks;
    }
    Box::pin(stream::unfold(
        (chunks, buckets),
        |(mut chunks, buckets)| async move {
            let chunk = chunks.next().await?;
            if let Ok(bytes) = &chunk {
                let now = Instant::now();
                let wait = buckets
                    .iter()
                    .map(|bucket| bucket.take(bytes.len() as u64, now))
                    .max()
                    .unwrap_or_default();
                if !wait.is_zero() {
                    // Dropping the response (client gone) cancels the wait.
                    tokio::time::sleep(wait).await;
                }
            }
            Some((chunk, (chunks, buckets)))
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_full_bucket_allows_one_second_of_burst() {
        let bucket = Bucket::new(1000);
        let start = Instant::now();
        assert_eq!(bucket.take(1000, start), Duration::ZERO);
        // Empty now: the next 500 bytes take half a second.
        assert_eq!(bucket.take(500, start), SECOND / 2);
    }

    #[test]
    fn the_bucket_refills_at_the_rate_up_to_its_capacity() {
        let bucket = Bucket::new(1000);
        let start = Instant::now();
        bucket.take(1000, start);
        assert_eq!(bucket.take(250, start + SECOND / 4), Duration::ZERO);
        // A long pause does not save up more than one second.
        let later = start + 10 * SECOND;
        assert_eq!(bucket.take(1000, later), Duration::ZERO);
        assert_eq!(bucket.take(100, later), SECOND / 10);
    }

    #[test]
    fn shared_limiter_follows_the_configured_rate() {
        let throttle = DownloadThrottle::default();
        assert!(throttle.buckets(0, 0).is_empty());

        let first = throttle.buckets(1000, 0);
        let second = throttle.buckets(1000, 500);
        assert_eq!(second.len(), 2);
        assert!(
            Arc::ptr_eq(&first[0], &second[0]),
            "downloads share one bucket"
        );
        assert_eq!(second[1].rate(), 500);

        let changed = throttle.buckets(2000, 0);
        assert_eq!(changed[0].rate(), 2000);
        assert!(throttle.buckets(0, 0).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn throttled_streams_take_as_long_as_the_rate_says() {
        let chunks: ByteStream = Box::pin(stream::iter(
            (0..4).map(|_| Ok(Bytes::from(vec![0u8; 1000]))),
        ));
        let started = Instant::now();
        let mut throttled = throttle(chunks, vec![Arc::new(Bucket::new(1000))]);
        let mut received = 0;
        while let Some(chunk) = throttled.next().await {
            received += chunk.unwrap().len();
        }
        assert_eq!(received, 4000);
        // The first second is burst, the other three are paced.
        let elapsed = started.elapsed();
        assert!(
            elapsed >= 3 * SECOND && elapsed < 3 * SECOND + SECOND / 10,
            "{elapsed:?}"
        );
    }
}
