# Changelog

All notable changes to NanoCloud. Versions follow
[Semantic Versioning](https://semver.org/). (The v3 code-review notes are in
[legacy/docs/CODE_REVIEW_CHANGELOG.md](legacy/docs/CODE_REVIEW_CHANGELOG.md).)

## [4.0.0] - Unreleased

NanoCloud 4 is a rewrite in Rust with SQLite. It is one program with no
other dependencies: no PHP and no web server. Your files stay where they
are. See [docs/UPGRADING_FROM_V3.md](docs/UPGRADING_FROM_V3.md).

### New

- **Accounts.** One administrator and any number of users, each with
  their own permissions (upload, rename, move, delete). There is optional
  public access for visitors without an account, with its own
  permissions. First-run setup uses a one-time link from the server log.
- **Admin console:** accounts, active sessions, settings, a server
  overview and an audit log of logins and every change.
- **Account page:** change your password, and see and sign out your
  devices.
- **Settings in the browser:** read-only mode, upload size limit,
  download speed limits (all downloads together and each download), how
  long unfinished uploads are kept, audit log retention, and the update
  check.
- **Preferences follow the account.** Theme, view, sort order and hidden
  items are the same on every device.
- **Single binary** for Linux (x86_64, 64-bit and 32-bit ARM, static),
  macOS (Apple Silicon and Intel) and Windows. There is also a minimal
  Docker image, an installer script that sets up a hardened systemd
  service, and `nanocloud health` for health checks.
- **`nanocloud update`:** a guided update that checks the download
  against `SHA256SUMS`, test-runs the new binary and backs up the
  database first. `--rollback` goes back to the previous version. The
  Info dialog tells administrators when a release is out.
- **Command-line maintenance:** `admin reset-password`, `admin create`,
  `admin setup-token`, `user list`, `migrate --status`, `backup`.
- **`nanocloud import-v3-config`** carries the settings of a v3
  `config/local.php` over. It reads the file without running it, and
  `--dry-run` shows what it would do.
- **Search streams its results** as they are found, through all folders,
  with limits on time and size.
- **Links to folders** (`#/Photos/2024`) and browser history. Old v3
  links (`index.php`, `/public/`, `download.php?path=…&file=…`) lead to
  the same place.

### Improved

- **Uploads** are written straight to their place on the disk. There is
  no merge step and no second copy, and the temporary files are never in
  RAM or `/tmp`. The full size is reserved at the start, so a full disk is
  reported at once. An upload can be resumed from another device, and
  every chunk is checked for its exact length (and its CRC32C, if sent).
- **Nothing is overwritten.** Uploads, renames and moves refuse to replace
  an existing item, even when two requests arrive at the same moment.
- **Downloads and streaming:** correct byte ranges, including the last
  bytes of a file (`bytes=-500`). `ETag`, `Last-Modified` and `If-Range`
  are supported. Memory use stays flat for any file size.
- **Security:** Argon2id passwords, throttled logins, CSRF protection, a
  strict Content Security Policy, and files that could run script (HTML,
  SVG) are always downloaded. Paths are checked against symlink escapes.
  Hidden items are for administrators only. Slow clients cannot hold
  connections open. See [docs/SECURITY.md](docs/SECURITY.md).
- **Reverse proxies:** `X-Forwarded-*` headers are trusted only from
  `trusted_proxies`. Every URL is relative, so NanoCloud also works under
  a sub-path.

### Fixed (from v3)

- A finished chunked upload reported `filename: null`.
- `Range` requests past the end of a file sent a wrong `Content-Length`.
- Upload IDs were short, guessable and not tied to anyone, so one client
  could add chunks to another's upload. They are now 128 random bits and
  belong to the account that started the upload.
- Resuming checked only which chunk files existed, not their size.
- Finishing an upload needed twice the disk space and I/O, and could turn
  into a copy across file systems.
- Two uploads of the same name at once could overwrite each other.
- Unfinished uploads were cleaned up only when a new upload started. A
  background job removes them now.
- Deep search took one request per folder. It is now one streamed
  request, walked on the server.
- Downloads were marked `Cache-Control: public`. They are now `private`.
- The self-updater needed write access to the application's own code.

### Removed

- PHP, the web server configuration (`.htaccess`, `lighttpd.conf`) and the
  in-app updater. The v3 code is kept in [`legacy/`](legacy/README.md) for
  reference.
- `$FILE_PERMISSIONS`, `$DIR_PERMISSIONS`, `$FILE_OWNER`, `$FILE_GROUP`
  and `$CHUNK_TEMP_DIR` are no longer needed (see the upgrade guide).

### Not yet included

- Share links that work without an account (with expiry and password).
- Downloading a folder as a ZIP.
- Moving items between two disks.
