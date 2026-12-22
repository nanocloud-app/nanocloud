# NanoCloud — Post-4.0 backlog

| Item | Req | Notes |
|---|---|---|
| Share links (token, expiry, password, drop-box upload) + management | SH-2, SH-3 | target v4.1 |
| Folder/selection ZIP download (streamed, store mode) | FM-10 | v4.1 |
| In-browser viewers (lightbox, player page) | ST-7 | v4.1 |
| Image thumbnails (`thumbnails` feature) | ST-8 | |
| Copy, trash / restore | FM-8, FM-9 | |
| Moves between disks (copy, then delete) | FM-3 | answers `conflict` in 4.0, see M4 notes |
| `nanocloud doctor` | OP-5 | |

## Decided against: built-in HTTPS (NF-11)

NanoCloud stays plain HTTP; HTTPS comes from a
reverse proxy or tunnel in front of it (docs/HTTPS.md).

Options weighed:

- **Built-in Let's Encrypt** (ACME, e.g. `rustls-acme`): needs a domain and
  port 443 forwarded from the internet, an ACME account, rate limits, retry
  and error reporting, and a test ACME server in CI. Useless on a home
  network without a domain, which is where most installs run.
- **Own certificate files** (cert + key paths, reloaded on change): cheap,
  but only helps users who already run certbot or acme.sh, and they almost
  always run a proxy as well. Renewal stays their job, and the files are
  often unreadable for the service user (certbot's `live/` is root-only).
- **Built-in local certificate authority** (rcgen, name-constrained root,
  auto-reissued leaf): the only option that works on a LAN without a domain,
  but every device must install the root once, many devices cannot (smart
  TVs, media players), guests always see a warning, a lost data directory
  means reinstalling on every device, and the root key is a lasting
  security liability.

Why none of them:

- **Proxies already do it better.** Caddy gets and renews certificates by
  itself, and `tls internal` gives the same local-CA setup with no code in
  NanoCloud. Tailscale Serve and Cloudflare Tunnel cover users without open
  ports or a public IPv4 address. Nginx Proxy Manager covers users who want
  a web interface. One proxy serves all of a user's self-hosted programs.
- **Lightweight by design.** TLS would add certificate storage, renewal
  jobs, a listener supervisor, handshake timeouts, an admin-panel flow with
  lock-out protection, packaging changes (ports below 1024) and docs for
  every device's certificate install: a lot of code and support for a
  small, single-binary file manager.
- **Performance on small boards.** The Raspberry Pi 4 has no AES
  instructions, so TLS in NanoCloud would cost transfer speed there; a
  proxy has the same cost, but only for users who choose it.
- **Common practice.** Immich, Paperless-ngx and classic Nextcloud do no
  TLS themselves; File Browser, Jellyfin and Vaultwarden support cert files
  but still recommend a proxy.

What NanoCloud keeps for proxies: `trusted_proxies`, `X-Forwarded-For` /
`-Proto` / `-Host` handling and `cookie_secure = "auto"`, so logins work on
both `http://LAN-IP` and the proxy's `https://` address.

Revisit only if users ask in numbers; the cheapest re-entry point would be
own certificate files, with a same-port TLS/HTTP sniff (first byte 0x16) so
no port or packaging changes are needed.
