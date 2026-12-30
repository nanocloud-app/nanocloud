//! Who is on the other end of a request: client IP address and whether the
//! browser connected over HTTPS.
//!
//! NanoCloud often runs behind a reverse proxy (Caddy, nginx, ...) that
//! terminates HTTPS. The TCP peer is then the proxy, and the real client and
//! protocol arrive in `X-Forwarded-For` / `X-Forwarded-Proto`. Anyone can send
//! those headers, so they are only believed when the TCP peer is one of the
//! configured `trusted_proxies`.

use std::{
    convert::Infallible,
    fmt,
    net::{IpAddr, SocketAddr},
    str::FromStr,
};

use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{HeaderMap, request::Parts},
};
use serde::{Deserialize, Deserializer};

use crate::state::AppState;

/// An IP network in CIDR notation (`10.0.0.0/8`, `fd00::/8`). A bare address
/// is a network of one (`/32` or `/128`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNet {
    addr: IpAddr,
    prefix_len: u8,
}

/// An invalid CIDR string.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid IP address or CIDR range: {0:?}")]
pub struct IpNetParseError(String);

impl IpNet {
    /// Whether `ip` lies inside this network.
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip.to_canonical()) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                prefix_matches(&net.octets(), &ip.octets(), self.prefix_len)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                prefix_matches(&net.octets(), &ip.octets(), self.prefix_len)
            }
            _ => false,
        }
    }
}

/// Whether the first `prefix_len` bits of `a` and `b` are equal.
fn prefix_matches(a: &[u8], b: &[u8], prefix_len: u8) -> bool {
    let full_bytes = usize::from(prefix_len / 8);
    let rest_bits = prefix_len % 8;
    if a[..full_bytes] != b[..full_bytes] {
        return false;
    }
    if rest_bits == 0 {
        return true;
    }
    let mask = 0xffu8 << (8 - rest_bits);
    (a[full_bytes] & mask) == (b[full_bytes] & mask)
}

impl FromStr for IpNet {
    type Err = IpNetParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || IpNetParseError(text.to_owned());
        let (addr, prefix_len) = match text.split_once('/') {
            Some((addr, len)) => (addr, Some(len)),
            None => (text, None),
        };
        let addr: IpAddr = addr.trim().parse().map_err(|_| invalid())?;
        let max_len = if addr.is_ipv4() { 32 } else { 128 };
        let prefix_len = match prefix_len {
            Some(len) => len.trim().parse::<u8>().map_err(|_| invalid())?,
            None => max_len,
        };
        if prefix_len > max_len {
            return Err(invalid());
        }
        Ok(Self {
            addr: addr.to_canonical(),
            prefix_len,
        })
    }
}

impl fmt::Display for IpNet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix_len)
    }
}

impl<'de> Deserialize<'de> for IpNet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// The client of a request, as far as it can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Client {
    /// The client's IP address. `None` only in tests that bypass the
    /// network layer.
    pub ip: Option<IpAddr>,
    /// Whether the browser's connection is HTTPS.
    pub https: bool,
}

/// Whether `ip` belongs to one of the `trusted` proxy networks.
pub fn is_trusted(ip: IpAddr, trusted: &[IpNet]) -> bool {
    trusted.iter().any(|net| net.contains(ip))
}

impl Client {
    /// Works out the client from the TCP peer and the request headers.
    pub fn resolve(peer: Option<IpAddr>, headers: &HeaderMap, trusted: &[IpNet]) -> Self {
        let peer = peer.map(|ip| ip.to_canonical());
        let is_trusted = |ip: IpAddr| is_trusted(ip, trusted);

        let Some(peer_ip) = peer.filter(|ip| is_trusted(*ip)) else {
            // Direct connection (or an untrusted hop): headers are ignored.
            // NanoCloud itself speaks plain HTTP only, so a direct
            // connection is never HTTPS.
            return Self {
                ip: peer,
                https: false,
            };
        };

        // X-Forwarded-For: "client, proxy1, proxy2". Each proxy appends the
        // address it received the request from, so walking from the right,
        // the first address that is not one of our proxies is the client.
        // Anything further left was supplied by the client and is ignored.
        let forwarded: Vec<IpAddr> = header_values(headers, "x-forwarded-for")
            .filter_map(|value| value.parse::<IpAddr>().ok())
            .map(|ip| ip.to_canonical())
            .collect();
        let ip = forwarded
            .iter()
            .rev()
            .find(|ip| !is_trusted(**ip))
            .or(forwarded.first())
            .copied()
            .unwrap_or(peer_ip);

        // X-Forwarded-Proto: the protocol the first proxy received.
        let https = header_values(headers, "x-forwarded-proto")
            .next()
            .is_some_and(|proto| proto.eq_ignore_ascii_case("https"));

        Self {
            ip: Some(ip),
            https,
        }
    }
}

/// The comma-separated items of every instance of a header, trimmed.
fn header_values<'a>(headers: &'a HeaderMap, name: &str) -> impl Iterator<Item = &'a str> {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|item| !item.is_empty())
}

impl FromRequestParts<AppState> for Client {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Infallible> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|info| info.0.ip());
        Ok(Self::resolve(
            peer,
            &parts.headers,
            &state.config.trusted_proxies,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn net(text: &str) -> IpNet {
        text.parse().unwrap()
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn ip_ranges_are_parsed_and_matched() {
        assert!(net("10.0.0.0/8").contains(ip("10.200.3.4")));
        assert!(!net("10.0.0.0/8").contains(ip("11.0.0.1")));
        assert!(net("172.16.0.0/12").contains(ip("172.31.255.255")));
        assert!(!net("172.16.0.0/12").contains(ip("172.32.0.0")));
        assert!(net("127.0.0.1").contains(ip("127.0.0.1")));
        assert!(!net("127.0.0.1").contains(ip("127.0.0.2")));
        assert!(net("0.0.0.0/0").contains(ip("8.8.8.8")));
        assert!(net("fd00::/8").contains(ip("fd12::1")));
        assert!(!net("fd00::/8").contains(ip("10.0.0.1")));
        // An IPv4-mapped IPv6 peer (dual-stack socket) matches IPv4 ranges.
        assert!(net("127.0.0.1").contains(ip("::ffff:127.0.0.1")));

        for bad in ["", "10.0.0.0/33", "::/129", "10.0.0/8", "x/8", "10.0.0.0/"] {
            assert!(bad.parse::<IpNet>().is_err(), "{bad:?}");
        }
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn forwarded_headers_only_count_from_trusted_proxies() {
        let trusted = [net("127.0.0.1")];
        let spoofed = headers(&[
            ("x-forwarded-for", "1.2.3.4"),
            ("x-forwarded-proto", "https"),
        ]);

        // Untrusted peer: headers ignored.
        let direct = Client::resolve(Some(ip("192.168.1.20")), &spoofed, &trusted);
        assert_eq!(direct.ip, Some(ip("192.168.1.20")));
        assert!(!direct.https);

        // Trusted proxy: headers believed.
        let proxied = Client::resolve(Some(ip("127.0.0.1")), &spoofed, &trusted);
        assert_eq!(proxied.ip, Some(ip("1.2.3.4")));
        assert!(proxied.https);
    }

    #[test]
    fn addresses_forged_by_the_client_are_ignored() {
        let trusted = [net("127.0.0.1"), net("10.0.0.0/8")];
        // The client sent "6.6.6.6" itself; the outer proxy appended the
        // real address 5.5.5.5, the inner proxy appended 10.0.0.2.
        let chain = headers(&[("x-forwarded-for", "6.6.6.6, 5.5.5.5, 10.0.0.2")]);
        let client = Client::resolve(Some(ip("127.0.0.1")), &chain, &trusted);
        assert_eq!(client.ip, Some(ip("5.5.5.5")));
        assert!(!client.https);
    }
}
