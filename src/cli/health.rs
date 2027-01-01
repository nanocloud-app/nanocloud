//! `nanocloud health` — asks the server on this machine whether it is up.
//!
//! For an optional Docker health check (the image has no curl or wget) and
//! for monitoring scripts: exits with 0 when `GET /healthz` answers 200, and
//! with 1 otherwise.

use std::{
    io::{BufRead, BufReader, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    time::Duration,
};

use anyhow::Context;
use clap::Args;

use super::location::DataLocation;
use crate::config::{Config, Overrides};

#[derive(Debug, Args)]
pub struct HealthArgs {
    /// Port the server listens on [default: the port in config.toml, or 8080].
    #[arg(long, short, env = "NANOCLOUD_PORT")]
    pub port: Option<u16>,

    /// Seconds to wait for the answer.
    #[arg(long, default_value_t = 5, value_name = "SECONDS")]
    pub timeout: u64,
}

pub fn run(data: &DataLocation, args: &HealthArgs) -> anyhow::Result<()> {
    // The same settings `serve` would use, so the check finds the server
    // without being told where it is.
    let config = Config::load(
        data.dir(),
        Overrides {
            port: args.port,
            ..Overrides::default()
        },
    )?;
    let addr = SocketAddr::new(local_ip(config.bind), config.port);
    let timeout = Duration::from_secs(args.timeout.max(1));
    probe(addr, timeout).with_context(|| format!("NanoCloud at http://{addr} is not healthy"))?;
    println!("ok (http://{addr})");
    Ok(())
}

/// Where to reach a server listening on `bind`: loopback when it listens
/// on every address.
fn local_ip(bind: IpAddr) -> IpAddr {
    match bind {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    }
}

/// Sends `GET /healthz` and requires a `200` status line.
fn probe(addr: SocketAddr, timeout: Duration) -> anyhow::Result<()> {
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write!(
        stream,
        "GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )?;

    let mut status_line = String::new();
    BufReader::new(stream).read_line(&mut status_line)?;
    let status = status_line.split_whitespace().nth(1);
    anyhow::ensure!(
        status == Some("200"),
        "unexpected answer: {:?}",
        status_line.trim()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_check_uses_loopback_when_listening_on_all_addresses() {
        assert_eq!(local_ip("0.0.0.0".parse().unwrap()), Ipv4Addr::LOCALHOST);
        assert_eq!(local_ip("::".parse().unwrap()), Ipv6Addr::LOCALHOST);
        let lan: IpAddr = "192.168.1.20".parse().unwrap();
        assert_eq!(local_ip(lan), lan);
    }
}
