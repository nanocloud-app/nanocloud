# Security

This page explains what NanoCloud protects against, how it does it, and
what is left to you.

## Reporting a vulnerability

Please do not open a public issue. Use GitHub's private reporting instead
(the repository's **Security** tab → **Report a vulnerability**). Include
the version (`nanocloud --version`) and the steps to reproduce.

## Before you expose NanoCloud to the internet

- **Use HTTPS** through a reverse proxy ([HTTPS.md](HTTPS.md)). NanoCloud
  speaks plain HTTP, so without HTTPS, passwords and files cross the
  network readable for anyone on the way.
- Set `bind = "127.0.0.1"` so the proxy is the only way in, and
  `cookie_secure = "always"`.
- **Public access** with upload permission lets anyone fill your disk.
  Turn it on only on a network you trust, or set "Largest upload".
- Keep NanoCloud up to date (`nanocloud update --check` tells you).

## Accounts and logins

- **Passwords** are hashed with Argon2id (19 MiB memory, 2 passes, the
  OWASP recommendation). Passwords are 8 to 1024 characters long. At most
  two hashes run at once, so a burst of logins cannot exhaust the memory
  of a small machine.
- **Wrong passwords are throttled.** Only failures count. A *client* is an
  IPv4 address or an IPv6 /64 network.
  - Each client gets 10 login attempts, then one more every 30 seconds.
  - Each client gets 5 for any one username, then one more every 5 minutes.
  - Each username gets 30 from all clients together, then one more every
    60 seconds.
  - A signed-in user asked for their password again (to change it, or to
    restore a backup) is counted apart, with 5 and one more every 60
    seconds.

  So a client cannot lock out anyone at another address, and guessing from
  many at once is still slow. Six or more clients working together can keep
  new logins to an account refused. Open sessions go on working, and a login
  from the server itself is not held to the limit per username (see
  [Troubleshooting](TROUBLESHOOTING.md#logging-in)). An unknown username
  takes as long and gives the same answer as a wrong password, so usernames
  cannot be probed.
- **Sessions:** the login cookie `nc_session` holds 256 random bits, is
  `HttpOnly` (no script can read it) and `SameSite=Lax`. It is `Secure`
  over HTTPS (see `cookie_secure`). A session ends after 7 days without
  use, and after 30 days in any case. Logging in issues a new session.
  Changing or resetting a password, or disabling an account, ends that
  account's other sessions.
- **Rights are checked when a change is made,** not only when its request
  begins: a request still sending its data when the account is signed out,
  disabled or demoted is refused. So is a login or a password change whose
  password is still being checked when an administrator resets it.
- **The database stores no usable secrets:** sessions and the setup token
  are kept only as SHA-256 hashes, passwords only as Argon2 hashes. A
  copied database or backup does not let anyone log in. A backup still
  holds every account name and the audit log, so keep it private. Only
  administrators can download or restore one over the API.
- **A restore over the API keeps `config.toml`.** It says where files are
  stored and how the server listens, which is for whoever runs the host,
  not for administrators of NanoCloud. Such a restore replaces the database
  only, and asks for the administrator's password again.
  `nanocloud restore` can replace `config.toml` too, and asks for no
  password, as it already needs access to the data directory.
- **First-run setup** needs a one-time token (128 random bits). It is
  printed to the console or log of the server, so a neighbour on the
  network cannot claim a fresh installation first. It stops working once
  the administrator exists. Keep the log private until then.
- **Every security event is in the audit log:** logins (also failed
  ones), changes to accounts and settings, and every change to the files.

## Permissions

The server checks every request. Hiding a button in the browser is
convenience only.

- **Administrators** may do everything.
- **Users** may browse and download, and whatever their permissions allow:
  upload (and create folders), rename, move, delete.
- **Public visitors** (only while public access is on) get the public
  permissions.
- **Read-only mode** takes every change away from everyone except
  administrators.
- **Hidden items** (names starting with a dot) exist only for
  administrators. For everyone else they are not listed, not found by
  search, and cannot be opened. Nobody but an administrator can give an
  item such a name.

## The storage folder

- Every path from a browser is checked before it reaches the disk. `..`
  and empty segments are refused, and every path is resolved, symbolic
  links included, and must end up inside the storage folder. A link
  that leads outside is treated as missing. Renaming or deleting a link
  changes the link, never what it points to.
- NanoCloud's private folder (`.nanocloud`, which holds unfinished
  uploads) cannot be reached through the API under any spelling.
- New names must be valid on Linux, macOS and Windows alike.
- **Nothing is overwritten.** Uploads, renames and moves refuse to
  replace an existing item; the disk enforces this in the same step
  (`renameat2(RENAME_NOREPLACE)` on Linux), so two requests at once
  cannot overwrite each other.
- Each upload has a 128-bit random ID and belongs to the account that
  started it.

Not covered: someone with access to the server's own file system (over
SSH or SMB, say) can change the storage folder while NanoCloud works in
it. NanoCloud's checks protect against requests, not against local
users.

## In the browser

- **Cross-site requests** that change something are refused: the browser
  must say the request comes from NanoCloud's own page (`Sec-Fetch-Site`,
  or `Origin` compared with the address). Requests without either header
  (scripts, `curl`) are not from a browser and are allowed.
- **Content Security Policy:** pages may run only NanoCloud's own scripts.
  The few inline scripts are allowed by their SHA-256 hash, so injected
  markup cannot run script. Other responses allow nothing at all.
- **Files shown in the browser** are limited to types that cannot run
  script: images (not SVG), audio, video, PDF and plain text. They get a
  policy that forbids scripts. Everything else, HTML and SVG included, is
  downloaded and never displayed. `X-Content-Type-Options: nosniff` stops
  browsers from guessing otherwise.
- **Other headers:** `Referrer-Policy: same-origin` (file paths do not
  leak to other sites), `X-Frame-Options: DENY` and `frame-ancestors`
  (no framing by other sites).

## Behind a reverse proxy

`X-Forwarded-For`, `X-Forwarded-Proto` and `X-Forwarded-Host` are
believed only from the addresses in `trusted_proxies`, by default the
same machine. From anyone else they are ignored, so nobody can fake their
address to the login throttle or the audit log.

## The server

- **Slow clients** cannot hold connections forever. The request headers
  must arrive within 30 seconds, and a connection on which nothing moves
  for 120 seconds is closed. Long transfers are not limited, as long as
  data flows.
- **Request sizes:** API requests are limited to 1 MiB. Uploads are
  written in pieces of at most 64 MiB, at most 16 at once. Each account
  can have at most 100 unfinished uploads.
- **Thumbnails** mean decoding pictures that anyone with upload rights
  can supply. That happens only in a separate process at the lowest CPU
  priority, with limits on file size (64 MiB), pixels and CPU time (30
  seconds a picture). If it crashes or runs away, it is ended and started
  again; the server is not affected. It is not a sandbox, though: it runs
  as the same user as the server. You can turn thumbnails off in the admin
  console.
- **Search** stops after 20 seconds.
- **The systemd service** runs as its own user and may write only to its
  data directory (plus the folders you allow). It has no capabilities,
  cannot gain privileges, and sees no home directories, devices or kernel
  settings.
- **The Docker image** holds only the NanoCloud binary (no shell, no
  other programs) and runs as an unprivileged user.
- **No outgoing connections**, except one: when an administrator opens the
  Info dialog, NanoCloud may ask GitHub whether a new release exists. You
  can switch that off in the admin console.

## Updates

`nanocloud update` downloads over HTTPS from the project's GitHub
releases. It checks the archive against the release's `SHA256SUMS`, runs
the new binary once to check it, and backs up the database before
replacing the binary. The replacement is a single rename, so a failure
leaves the old version in place. The previous version is kept for
`--rollback`.

The checksums come from the same release as the archives. They protect
against broken downloads, not against a compromised GitHub account.
Releases are not signed yet.

## Dependencies

`cargo deny check` runs in CI on every change. It checks the dependencies
against the RustSec advisory database and checks their licences.
