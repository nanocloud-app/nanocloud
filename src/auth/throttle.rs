//! Login throttling: limits failed password attempts, so passwords cannot be
//! guessed at speed and a stranger cannot easily keep an account's owner out.
//!
//! Every limit is a *token bucket*: an attempt takes a token, and tokens
//! trickle back at a fixed rate. A successful attempt gives its token back,
//! so only failures count. An attempt takes a token from each limit that
//! applies to it; if one of them has none left, the attempt is refused
//! (HTTP 429) before the password is even checked, and takes nothing.
//!
//! | Limit                   | Burst | Refill      | Applies to             |
//! |-------------------------|-------|-------------|------------------------|
//! | client                  | 10    | 1 per 30 s  | logins                 |
//! | client and username     | 5     | 1 per 5 min | logins                 |
//! | username                | 30    | 1 per 60 s  | logins from elsewhere  |
//! | confirmation (username) | 5     | 1 per 60 s  | signed-in users        |
//!
//! A *client* is an IPv4 address or an IPv6 /64 network, as one machine can
//! usually pick any address in its own.
//!
//! The limit per client and username is the tight one. The limit per username
//! only stops guessing from many clients at once: it takes six of them to use
//! it up, and they can then keep new logins to that account refused. Logins
//! from the server itself (`127.0.0.1` or `::1`) are not held to it, so
//! whoever runs the server can still sign in from there, for example through
//! an SSH tunnel.
//!
//! A signed-in user asked for their password again is counted apart, so
//! failed logins by others never get in their way.
//!
//! State is in memory: a restart resets it, which is fine for a home server.
//! Recovered buckets are forgotten as attempts come in, without a timer.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Burst size and refill interval of one kind of bucket.
#[derive(Debug, Clone, Copy)]
struct Limit {
    burst: f64,
    refill_every: Duration,
}

const PER_CLIENT: Limit = Limit {
    burst: 10.0,
    refill_every: Duration::from_secs(30),
};

const PER_CLIENT_AND_USERNAME: Limit = Limit {
    burst: 5.0,
    refill_every: Duration::from_secs(5 * 60),
};

const PER_USERNAME: Limit = Limit {
    burst: 30.0,
    refill_every: Duration::from_secs(60),
};

const PER_CONFIRMATION: Limit = Limit {
    burst: 5.0,
    refill_every: Duration::from_secs(60),
};

/// What a bucket counts. Usernames are lowercased, matching the
/// case-insensitive usernames.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Client(IpAddr),
    /// The client is `None` if its address is unknown.
    ClientAndUsername(Option<IpAddr>, String),
    Username(String),
    /// A signed-in user giving their password again.
    Confirmation(String),
}

impl Key {
    fn limit(&self) -> Limit {
        match self {
            Key::Client(_) => PER_CLIENT,
            Key::ClientAndUsername(..) => PER_CLIENT_AND_USERNAME,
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
    let username = username.to_lowercase();
    let client = ip.map(client_of);
    let mut keys = vec![Key::ClientAndUsername(client, username.clone())];
    keys.extend(client.map(Key::Client));
    if ip.is_some_and(is_server_itself) {
        tracing::debug!("login throttle: from the server itself, no limit per username");
    } else {
        keys.push(Key::Username(username));
    }
    keys
}

/// Whether an address is that of the machine NanoCloud runs on. Only these
/// two: with all of `127.0.0.0/8` a local program could pose as many clients,
/// none of them held to the limit per username.
fn is_server_itself(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || ip == IpAddr::V6(Ipv6Addr::LOCALHOST)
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

    /// `n`th of a set of different client addresses.
    fn client(n: u8) -> Option<IpAddr> {
        Some(IpAddr::from([192, 0, 2, n]))
    }

    /// Six clients use up the limit of `username`, five attempts each.
    fn guess_from_many_clients(throttle: &LoginThrottle, username: &str, now: Instant) {
        for n in 1..=6 {
            for _ in 0..5 {
                drop(throttle.try_login_at(client(n), username, now).unwrap());
            }
        }
    }

    #[test]
    fn failures_by_one_client_for_one_username_are_throttled_then_recover() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        for _ in 0..5 {
            drop(throttle.try_login_at(IP, "alice", t0).unwrap());
        }
        // Sixth failure in a row: refused, with a sensible wait.
        let wait = throttle.try_login_at(IP, "ALICE", t0).unwrap_err();
        assert!(
            wait > Duration::from_secs(290) && wait <= Duration::from_secs(300),
            "{wait:?}"
        );

        // Another username from the same IP still works (IP burst is 10)...
        assert!(throttle.try_login_at(IP, "bob", t0).is_ok());
        // ...and alice gets one attempt back after five minutes.
        let later = t0 + Duration::from_secs(300);
        assert!(throttle.try_login_at(IP, "alice", later).is_ok());
        assert!(throttle.try_login_at(IP, "alice", later).is_err());
    }

    #[test]
    fn guessing_by_one_client_does_not_keep_others_out() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        // An hour of one guess a second, and the owner once a minute.
        for second in 0..3600 {
            let now = t0 + Duration::from_secs(second);
            let _ = throttle.try_login_at(client(1), "alice", now);
            if second % 60 == 30 {
                let attempt = throttle.try_login_at(IP, "alice", now).unwrap();
                throttle.succeeded_at(attempt, now);
            }
        }
    }

    #[test]
    fn guessing_by_many_clients_is_throttled_per_username() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        guess_from_many_clients(&throttle, "alice", t0);
        let wait = throttle.try_login_at(client(7), "alice", t0).unwrap_err();
        assert!(wait <= Duration::from_secs(60), "{wait:?}");

        // Other accounts are untouched, and this one gets an attempt a minute.
        assert!(throttle.try_login_at(client(7), "bob", t0).is_ok());
        let later = t0 + Duration::from_secs(60);
        assert!(throttle.try_login_at(client(7), "alice", later).is_ok());
        assert!(throttle.try_login_at(client(8), "alice", later).is_err());
    }

    #[test]
    fn the_server_itself_is_not_held_to_the_username_limit() {
        let throttle = LoginThrottle::new();
        let t0 = Instant::now();
        let ip = |text: &str| Some(text.parse::<IpAddr>().unwrap());
        guess_from_many_clients(&throttle, "alice", t0);

        for local in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(
                throttle.try_login_at(ip(local), "alice", t0).is_ok(),
                "{local}"
            );
        }
        // Another loopback address is an ordinary client.
        assert!(throttle.try_login_at(ip("127.0.0.2"), "alice", t0).is_err());
        // The other limits still hold: 127.0.0.1 has used two of its five.
        for _ in 0..3 {
            drop(throttle.try_login_at(ip("127.0.0.1"), "alice", t0).unwrap());
        }
        assert!(throttle.try_login_at(ip("127.0.0.1"), "alice", t0).is_err());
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
        let after = |secs| t0 + Duration::from_secs(secs);
        let pair = Key::ClientAndUsername(IP, "alice".into());
        drop(throttle.try_login_at(IP, "alice", t0).unwrap());

        // After 30 s alice's address has recovered, the rest not yet.
        drop(throttle.try_login_at(client(2), "bob", after(30)).unwrap());
        assert_eq!(throttle.lock().len(), 5); // two of alice's, three of bob's

        // A minute after her attempt only the tight limit remembers her.
        drop(
            throttle
                .try_login_at(client(2), "carol", after(60))
                .unwrap(),
        );
        assert!(!throttle.lock().contains_key(&Key::Username("alice".into())));
        assert!(throttle.lock().contains_key(&pair));

        // After five minutes nothing does.
        drop(
            throttle
                .try_login_at(client(2), "dave", after(300))
                .unwrap(),
        );
        assert!(!throttle.lock().contains_key(&pair));
    }
}
