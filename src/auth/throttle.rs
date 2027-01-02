//! Login throttling: limits failed password attempts per client IP and per
//! username, so passwords cannot be guessed at speed.
//!
//! Every limit is a *token bucket*: an attempt takes a token, and tokens
//! trickle back at a fixed rate. A successful attempt gives its token back, so only failures count. When a bucket is empty the
//! attempt is refused (HTTP 429) before the password is even checked.
//!
//! An IPv6 /64 network counts as one address, as one machine can usually
//! pick any address in its own.
//!
//! | Bucket                  | Burst | Refill     | Applies to      |
//! |-------------------------|-------|------------|-----------------|
//! | IP                      | 10    | 1 per 30 s | logins          |
//! | username                | 5     | 1 per 60 s | logins          |
//! | confirmation (username) | 5     | 1 per 60 s | signed-in users |
//!
//! A signed-in user asked for their password again is counted apart, so
//! failed logins by others never get in their way.
//!
//! A per-username limit means an attacker can slow down logins for a known
//! account; the owner can still log in about once a minute, and admins can
//! always recover via the command line.
//!
//! State is in memory: a restart resets it, which is fine for a home server.
//! Recovered buckets are forgotten as attempts come in, without a timer.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Burst size and refill interval of one kind of bucket.
#[derive(Debug, Clone, Copy)]
struct Limit {
    burst: f64,
    refill_every: Duration,
}

const PER_IP: Limit = Limit {
    burst: 10.0,
    refill_every: Duration::from_secs(30),
};

const PER_USERNAME: Limit = Limit {
    burst: 5.0,
    refill_every: Duration::from_secs(60),
};

const PER_CONFIRMATION: Limit = Limit {
    burst: 5.0,
    refill_every: Duration::from_secs(60),
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Ip(IpAddr),
    /// Lowercased, matching the case-insensitive usernames.
    Username(String),
    /// A signed-in user giving their password again; lowercased too.
    Confirmation(String),
}

impl Key {
    fn limit(&self) -> Limit {
        match self {
            Key::Ip(_) => PER_IP,
            Key::Username(_) => PER_USERNAME,
            Key::Confirmation(_) => PER_CONFIRMATION,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    updated: Instant,
}

impl Bucket {
    /// The bucket's token count at `now`, after refilling.
    fn refilled(self, limit: Limit, now: Instant) -> f64 {
        let elapsed = now.saturating_duration_since(self.updated).as_secs_f64();
        (self.tokens + elapsed / limit.refill_every.as_secs_f64()).min(limit.burst)
    }
}

/// Throttle state shared by all requests.
#[derive(Debug, Default)]
pub struct LoginThrottle {
    buckets: Mutex<HashMap<Key, Bucket>>,
}

/// A reserved attempt. Pass it to [`LoginThrottle::succeeded`] if the
/// password was right; otherwise just drop it (the attempt stays counted).
#[derive(Debug)]
#[must_use]
pub struct Attempt {
    keys: Vec<Key>,
}

impl LoginThrottle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserves one login attempt from `ip` for `username`, or returns how
    /// long to wait.
    pub fn try_login(&self, ip: Option<IpAddr>, username: &str) -> Result<Attempt, Duration> {
        self.try_login_at(ip, username, Instant::now())
    }

    /// Reserves one attempt for a signed-in user to give their password
    /// again, or returns how long to wait.
    pub fn try_confirm(&self, username: &str) -> Result<Attempt, Duration> {
        self.try_confirm_at(username, Instant::now())
    }

    fn try_login_at(
        &self,
        ip: Option<IpAddr>,
        username: &str,
        now: Instant,
    ) -> Result<Attempt, Duration> {
        self.take(login_keys(ip, username), now)
    }

    fn try_confirm_at(&self, username: &str, now: Instant) -> Result<Attempt, Duration> {
        self.take(vec![Key::Confirmation(username.to_lowercase())], now)
    }

    /// Takes one token from each of `keys`, or none at all if one of them
    /// has none left.
    fn take(&self, keys: Vec<Key>, now: Instant) -> Result<Attempt, Duration> {
        let mut buckets = self.lock();
        // Check every bucket first, so a refused attempt consumes nothing.
        let mut wait = Duration::ZERO;
        for key in &keys {
            let limit = key.limit();
            let tokens = buckets
                .get(key)
                .map_or(limit.burst, |bucket| bucket.refilled(limit, now));
            if tokens < 1.0 {
                tracing::debug!("login throttle: no attempts left for {key:?}");
                let missing = limit.refill_every.mul_f64(1.0 - tokens);
                wait = wait.max(missing);
            }
        }
        if !wait.is_zero() {
            return Err(wait);
        }
        // The map cleans itself, so it needs no timer. Only admitted attempts
        // pay for the scan: the password hash that follows costs far more.
        forget_recovered(&mut buckets, now);

        for key in &keys {
            let limit = key.limit();
            let tokens = buckets
                .get(key)
                .map_or(limit.burst, |bucket| bucket.refilled(limit, now));
            buckets.insert(
                key.clone(),
                Bucket {
                    tokens: tokens - 1.0,
                    updated: now,
                },
            );
        }
        Ok(Attempt { keys })
    }

    /// The password was right: give the attempt back.
    pub fn succeeded(&self, attempt: Attempt) {
        self.succeeded_at(attempt, Instant::now());
    }

    fn succeeded_at(&self, attempt: Attempt, now: Instant) {
        let mut buckets = self.lock();
        for key in attempt.keys {
            let limit = key.limit();
            if let Some(bucket) = buckets.get_mut(&key) {
                bucket.tokens = (bucket.refilled(limit, now) + 1.0).min(limit.burst);
                bucket.updated = now;
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Bucket>> {
        // The map is always left consistent, so a panic elsewhere while the
        // lock was held does not make the data unusable.
        self.buckets.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The limits a login falls under.
fn login_keys(ip: Option<IpAddr>, username: &str) -> Vec<Key> {
    let mut keys = vec![Key::Username(username.to_lowercase())];
    keys.extend(ip.map(|ip| Key::Ip(client_of(ip))));
    keys
}

/// Whom an address counts as: IPv4 addresses one by one, IPv6 addresses by
/// /64 network.
fn client_of(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6(Ipv6Addr::from_bits(v6.to_bits() & (u128::MAX << 64))),
        v4 => v4,
    }
}

/// Forgets buckets that have refilled completely: they behave exactly like a
/// missing bucket.
fn forget_recovered(buckets: &mut HashMap<Key, Bucket>, now: Instant) {
    let before = buckets.len();
    buckets.retain(|key, bucket| bucket.refilled(key.limit(), now) < key.limit().burst);
    let forgotten = before - buckets.len();
    if forgotten > 0 {
        tracing::debug!("login throttle: forgot {forgotten} recovered counter(s)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP: Option<IpAddr> = Some(IpAddr::V4(std::net::Ipv4Addr::new(10, 0, 0, 1)));

    #[test]
    fn failures_for_one_username_are_throttled_then_recover() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        for _ in 0..5 {
            drop(throttle.try_login_at(IP, "alice", t0).unwrap());
        }
        // Sixth failure in a row: refused, with a sensible wait.
        let wait = throttle.try_login_at(IP, "ALICE", t0).unwrap_err();
        assert!(
            wait > Duration::from_secs(50) && wait <= Duration::from_secs(60),
            "{wait:?}"
        );

        // Another username from the same IP still works (IP burst is 10)...
        assert!(throttle.try_login_at(IP, "bob", t0).is_ok());
        // ...and alice gets one attempt back after a minute.
        let later = t0 + Duration::from_secs(60);
        assert!(throttle.try_login_at(IP, "alice", later).is_ok());
        assert!(throttle.try_login_at(IP, "alice", later).is_err());
    }

    #[test]
    fn one_ip_trying_many_usernames_is_throttled() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        for i in 0..10 {
            drop(throttle.try_login_at(IP, &format!("user{i}"), t0).unwrap());
        }
        assert!(throttle.try_login_at(IP, "someone-else", t0).is_err());
        // A different IP is unaffected.
        let other = Some("10.0.0.2".parse().unwrap());
        assert!(throttle.try_login_at(other, "someone-else", t0).is_ok());
    }

    #[test]
    fn confirmations_are_counted_apart_from_logins() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        for _ in 0..5 {
            drop(throttle.try_login_at(IP, "alice", t0).unwrap());
        }
        assert!(throttle.try_login_at(IP, "alice", t0).is_err());

        for _ in 0..5 {
            drop(throttle.try_confirm_at("alice", t0).unwrap());
        }
        assert!(throttle.try_confirm_at("ALICE", t0).is_err());
        assert!(throttle.try_confirm_at("bob", t0).is_ok());
        // Nor did the confirmations use up the logins of that address.
        assert!(throttle.try_login_at(IP, "bob", t0).is_ok());
    }

    #[test]
    fn an_ipv6_network_counts_as_one_client() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        let ip = |text: &str| Some(text.parse::<IpAddr>().unwrap());
        for i in 0..10 {
            let address = ip(&format!("2001:db8:0:1::{i}"));
            drop(
                throttle
                    .try_login_at(address, &format!("user{i}"), t0)
                    .unwrap(),
            );
        }
        let neighbour = ip("2001:db8:0:1:ffff::1");
        assert!(throttle.try_login_at(neighbour, "someone", t0).is_err());
        let elsewhere = ip("2001:db8:0:2::1");
        assert!(throttle.try_login_at(elsewhere, "someone", t0).is_ok());

        // IPv4 addresses written as IPv6 stay apart.
        for i in 0..10 {
            let address = ip("::ffff:10.0.0.1");
            drop(
                throttle
                    .try_login_at(address, &format!("other{i}"), t0)
                    .unwrap(),
            );
        }
        let other = ip("::ffff:10.0.0.2");
        assert!(throttle.try_login_at(other, "someone", t0).is_ok());
    }

    #[test]
    fn successful_logins_do_not_use_up_attempts() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        for _ in 0..20 {
            let attempt = throttle.try_login_at(IP, "alice", t0).unwrap();
            throttle.succeeded_at(attempt, t0);
        }
    }

    #[test]
    fn recovered_throttle_entries_are_discarded() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        drop(throttle.try_login_at(IP, "alice", t0).unwrap());
        let other = Some("10.0.0.2".parse().unwrap());

        // After 30 s alice's IP has recovered, her username not yet.
        drop(
            throttle
                .try_login_at(other, "bob", t0 + Duration::from_secs(30))
                .unwrap(),
        );
        assert_eq!(throttle.lock().len(), 3); // alice, bob, bob's IP

        // A minute after her attempt nothing of alice's is left.
        drop(
            throttle
                .try_login_at(other, "carol", t0 + Duration::from_secs(60))
                .unwrap(),
        );
        assert!(!throttle.lock().contains_key(&Key::Username("alice".into())));
    }
}
