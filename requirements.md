# NanoCloud v4 (Rust rewrite) — Feature Requirements

Status: **REVIEWED v3** — permission model, setup token, platforms, update policy, migrations, preferences decided
Target release: **v4.0.0** (current PHP release: v3.4.0)
Source: review of the PHP implementation (v3.4.0, commit `a6eff7f`) and the original rewrite brief.

Priority legend: **M** = Must (v1.0), **S** = Should (v1.x), **C** = Could (later / optional).

---

## 1. What exists today (PHP implementation review)

| Area | Current behaviour | Where |
|---|---|---|
| Browse | Lists a directory: dirs first, then files; `name, type, size, mtime`, dir child `count`; dot-files hidden; breadcrumbs | `DirectoryService::listDirectory` |
| Storage meter | Disk total / free / used / % of the storage volume, returned with **every** response | `StorageService` |
| Folder ops | Create, rename, recursive delete | `DirectoryService` |
| File ops | Rename, delete, move (file or dir) to another folder | `FileService` |
| Upload (small) | Multipart, multiple files, folder upload with `relativePaths[]`, auto-creates sub-dirs, **never overwrites** (rejects duplicates), disk-space check | `UploadService::handleUpload` |
| Upload (chunked) | Files > 2 MB split into 2 MB chunks; client-generated deterministic ID (32-bit hash of name+size+mtime+target); `upload_check` returns next sequential chunk; 3 retries with back-off; merge on last chunk; stale chunk dirs removed after 2 h | `UploadService::handleChunk`, `nanocloudClient.js` |
| Concurrency | 3 parallel file uploads (client worker pool) | `uploader.js` |
| Download / stream | Single `Range` support (206), extension MIME map, inline vs attachment per extension, `nosniff`, RFC 5987 filename, optional rate limit (MB/s) | `download.php` |
| Search | Quick: client filter of current folder. Deep: **client-driven recursion** (one `list` request per folder), streamed progress, cancellable, depth-limited | `filterSort.js` |
| UI | Grid/list views, client-side sort (name/date/size), dark/light/system theme (stored in browser `localStorage` only, so it's lost on another device or browser), multi-select, context menu, long-press on mobile, drag-and-drop (files & folders), keyboard shortcuts, toasts, responsive | `public/assets/js/ui/*` |
| Sharing | "Share" copies a URL: file → direct `download.php` link; folder → `index.php#path=…` deep link (no access control) | `list.js`, `main.js` |
| Config | `STORAGE_ROOT`, rate limit, file/dir mode, owner/group, chunk temp dir, stale hours, `READ_ONLY` + per-op flags (upload/delete/rename/move) | `config/defaults.php` |
| Cache busting | `index.php` stamps `?v=VERSION` on every `<link>`/`<script>` **and** generates an `<script type="importmap">` mapping every JS module to its versioned URL, so nested ES-module imports are refreshed after an upgrade too | `public/index.php`, `version.json` |
| Self-update | Pulls latest GitHub release, backup + rollback, from the web UI | `update_api.php` |
| Security | Path-traversal protection (realpath within root), name sanitisation, POST-only writes. **No authentication.** | `Security/*` |

### 1.1 Defects / limitations found (must not be carried over)

1. **Chunk merge bug** — `mergeChunks()` returns `$sanitizedPath`, which is undefined in that scope (`UploadService.php:580`); the client gets `filename: null`.
2. **Range bug** — `end` isn't clamped to `size-1`, so `bytes=0-999999999` sends a wrong `Content-Length`. Suffix ranges (`bytes=-500`) aren't supported, and there's no `ETag`/`Last-Modified`/`If-Range`.
3. **Weak upload IDs** — a 32-bit client-side hash can collide and is guessable. Any client can append chunks to another user's upload.
4. **Resume checks presence, not integrity** — it counts sequential `N.part` files and never checks chunk size or offset.
5. **Merge needs twice the I/O and twice the space** — the chunks plus the final file. This is bad for SD cards and small disks.
6. **The default chunk dir is `sys_get_temp_dir()`** — that's often tmpfs (RAM) on a Pi, or a different filesystem, so the final move becomes a copy.
7. **TOCTOU on duplicates** — `file_exists()` runs before `fopen('wb')`, so two concurrent uploads of the same name can overwrite each other.
8. **Stale cleanup only runs when a new upload starts.**
9. **Deep search = N HTTP round-trips**, and every listing also `scandir`s each child directory to get `count`, which is O(n·m).
10. `Cache-Control: public` on downloads, which becomes a leak once auth exists.
11. The self-updater rewrites its own code directory, so the web server needs write access to its own source.

---

## 2. Non-functional requirements (from the rewrite brief)

| ID | Requirement | Pri |
|---|---|---|
| NF-1 | Standalone binaries for all popular platforms: **Linux** arm64, x86_64, armv7 (32-bit Pi OS), armv6 (Pi Zero/1) — static musl; **macOS** arm64 + x86_64; **Windows** x86_64. Open-source release on GitHub | M |
| NF-2 | Single Docker image, multi-arch (`linux/amd64`, `linux/arm64`, `linux/arm/v7`), one process, one volume (`/data`) | M |
| NF-3 | No runtime, DB server, or web server needed. Frontend embedded in the binary | M |
| NF-4 | Idle RSS ≤ ~20 MB on arm64. Memory per transfer is **bounded** (fixed buffers, no whole-file buffering) | M |
| NF-5 | Streaming I/O for upload and download. Many concurrent transfers on a Pi 4 without stalls | M |
| NF-6 | Works on an SD card / USB disk: no double writes, `fsync` on finalise, atomic rename | M |
| NF-7 | One persistent data directory: DB, storage, temp chunks, previews, config | M |
| NF-8 | Starts in < 1 s; first-run guidance printed on the console | M |
| NF-9 | Authentication works **both** over plain HTTP on the LAN and over HTTPS (reverse proxy, or built-in TLS later). Trusted-proxy `X-Forwarded-*` support | M |
| NF-10 | Graceful shutdown (finish or abort in-flight requests cleanly, checkpoint WAL) | M |
| NF-11 | Built-in TLS (user-supplied cert/key) | C |

---

## 3. Functional requirements

> Project conventions: all commits are authored as **Souvik Pal &lt;souvik.ranju@gmail.com&gt;** (set in the repo's local git config).


### 3.1 Authentication & users (new)

| ID | Requirement | Pri |
|---|---|---|
| AU-1 | **First-run setup**: while no admin exists, every page redirects to `/setup` (admin console), where the first administrator is created. Setup is protected by a **one-time setup token** printed on the console, so a LAN neighbour can't claim the instance first | M |
| AU-2 | Login / logout with username + password. Passwords hashed with Argon2id | M |
| AU-3 | **Secure session cookies**: random 256-bit token, only its hash stored in the DB, `HttpOnly`, `SameSite=Lax`, `Secure` when served over HTTPS (auto-detected or forced), idle + absolute expiry, rotated on login | M |
| AU-4 | CSRF protection for state-changing requests (Origin/`Sec-Fetch-Site` check + SameSite) | M |
| AU-5 | Login brute-force throttling (per IP and per username) | M |
| AU-6 | **Multiple users**: the admin creates, disables, deletes, and renames users and sets their role (`admin` / `user`) | M |
| AU-7 | **Password reset by the administrator**: set a new password or issue a one-time reset link. All of that user's sessions are revoked | M |
| AU-8 | Users can change their own password | M |
| AU-9 | **Host-side admin recovery**: `nanocloud admin reset-password [--user NAME]` (works while the server is running, and via `docker exec`). Also `admin create`, `user list` | M |
| AU-11 | Over plain HTTP, the login page shows a small notice that the connection is unencrypted (credentials are only safe on a trusted LAN or behind HTTPS) | S |
| AU-10 | Session management: list and revoke your own sessions; admin can revoke anyone's | S |

### 3.2 Storage & permissions (decided model)

NanoCloud manages **one shared storage space** (a directory chosen by the admin, default `data/storage`). Users don't get private spaces. Every permission applies to that one space.

| ID | Requirement | Pri |
|---|---|---|
| SP-1 | **Single shared space**: one storage root, configurable (`storage_dir`), so it can point at an existing disk or folder (e.g. `/mnt/usb/media`) | M |
| SP-2 | **Principals**: `admin`, regular `user`s, and the optional **public** (anonymous) principal | M |
| SP-3 | **View / stream / download** is always allowed for every authenticated user, and for the public principal when public access is enabled | M |
| SP-4 | **Grantable permissions**, as independent flags per user and for the public principal: `upload` (also covers *create folder*), `rename`, `move`, `delete` | M |
| SP-5 | Admins implicitly hold every permission | M |
| SP-6 | **Public access** toggle (admin console). When off, unauthenticated visitors only see the login page. When on, they browse the space with the public principal's flags, and a **Login** button is shown | M |
| SP-7 | Default permission flags for newly created users (admin setting) | M |
| SP-8 | Global **read-only** master switch overrides every grant (maintenance mode) | M |
| SP-9 | Files placed on disk out-of-band (scp, SMB, rsync) appear immediately. **The filesystem is the source of truth**, and the DB never mirrors the tree | M |
| SP-10 | Server enforces every permission on every request. The UI only hides or disables controls as a convenience | M |
| SP-11 | Record the uploader of each file (audit log entry) for traceability. No per-file ownership-based access rules | S |

### 3.2b User preferences

| ID | Requirement | Pri |
|---|---|---|
| PR-1 | **Per-user preferences stored on the server** and restored on any device or browser after login: theme (`light` / `dark` / `system`), view mode (grid/list), sort field + direction, show-hidden (admins) | M |
| PR-2 | Preferences survive upgrades (stored in the DB, covered by migrations) | M |
| PR-3 | Anonymous (public) visitors keep preferences in `localStorage`, as today | M |
| PR-4 | No theme flash on load: the inline anti-FOUC script reads a `localStorage` mirror, and after login/`/me` the server copy overwrites the mirror | M |

### 3.3 File management (parity)

| ID | Requirement | Pri |
|---|---|---|
| FM-1 | List a folder: name, type, size, mtime, child count (dirs). Dot-files hidden by default | M |
| FM-1a | **Admins can view hidden files**: a "Show hidden files" toggle, visible to admins only, saved as an admin preference. The server honours `?hidden=1` only for admins. The internal `.nanocloud/` directory is never shown | M |
| FM-2 | Breadcrumbs, up-navigation, deep links to folders (`/#/a/b`) | M |
| FM-3 | Create a folder; rename a file or folder; move one or many items; recursive delete (one or many) | M |
| FM-4 | No overwrite: name conflicts fail atomically (`O_EXCL`), with clear errors | M |
| FM-5 | Filename sanitisation and path-traversal protection, including symlink escape | M |
| FM-6 | Storage meter (disk usage of the storage volume), cached for a few seconds instead of recomputed per request | M |
| FM-7 | **Server-side deep search**: recursive name search in the storage space, with results streamed (NDJSON), cancellable, with depth/result caps | M |
| FM-8 | Copy (file / folder) | C |
| FM-9 | Trash / recycle bin with restore | C |
| FM-10 | Download a folder or a selection as a streamed ZIP (store, no compression, so memory stays constant) | S |

### 3.4 Upload engine

| ID | Requirement | Pri |
|---|---|---|
| UP-1 | Single-request upload for small files (≤ threshold, default 8 MB), streamed to disk | M |
| UP-2 | **Chunked upload**: client creates an *upload session* (target path, name, size, chunk size). The server returns a **random upload ID**. Chunks are sent as raw `PUT` bodies (no multipart) | M |
| UP-3 | **Write-in-place**: the server writes each chunk at `offset = index × chunk_size` into one pre-allocated temp file. There is no merge step, and the final step is `fsync` + atomic `rename` | M |
| UP-4 | **Resumable**: the session state (received-chunk bitmap) lives in SQLite. `GET` session → missing chunks. Resume works after a browser reload, a server restart, or **from another device** (same principal + same target + same file fingerprint → same session). Public-principal uploads can only be resumed from the same browser (session-bound ID) | M |
| UP-5 | Parallel chunks within one file (default 3) plus a cap on parallel files | M |
| UP-6 | Validation: exact chunk length check, total size check on finalise, optional per-chunk CRC32C/SHA-256 when the client supplies it (`crypto.subtle` is only available on HTTPS/localhost, so checksums can't be required) | M |
| UP-7 | Disk-space check at session creation (reserve space with `fallocate` where supported) | M |
| UP-8 | Folder upload preserving relative paths; intermediate folders created atomically | M |
| UP-9 | Stale sessions are expired by a background janitor (default 24 h, configurable) | M |
| UP-10 | Cancel an upload (`DELETE` session) frees its temp file immediately | M |
| UP-11 | Per-chunk body size limit and a global concurrent-upload limit, so memory stays bounded | M |
| UP-12 | Client: retry with exponential back-off, pause/resume button, overall progress | S |

### 3.5 Streaming / download engine

| ID | Requirement | Pri |
|---|---|---|
| ST-1 | `GET` file with full RFC 9110 single-range support: `bytes=a-b`, `bytes=a-`, `bytes=-n`, `416` with `Content-Range: */size` | M |
| ST-2 | `ETag` (size+mtime) + `Last-Modified`; `If-None-Match`, `If-Modified-Since`, `If-Range`; `HEAD` | M |
| ST-3 | Correct MIME (extension map, with sniffing fallback for unknown types), `nosniff`, inline vs attachment policy (never inline HTML/JS/SVG, to avoid stored XSS), RFC 5987 filenames | M |
| ST-4 | Bounded-buffer async streaming (64 KB reads). Client disconnect stops reading immediately | M |
| ST-5 | Optional download rate limit (global and per-connection) | S |
| ST-6 | `Cache-Control: private` for authenticated content; share links can be `public` | M |
| ST-7 | In-browser viewers: image lightbox, `<video>`/`<audio>` player page, PDF/text inline | S |
| ST-8 | Image thumbnails (JPEG/PNG/WebP/GIF), generated lazily, cached in `data/previews`, bounded-memory decode | C |

### 3.6 Sharing

| ID | Requirement | Pri |
|---|---|---|
| SH-1 | Internal deep links (folder / file) that respect the viewer's permissions | M |
| SH-2 | **Share links**: an unguessable token for a file or folder, with optional expiry, password, and "allow upload" (a drop-box folder). Works for anonymous recipients even when the public user is disabled | S |
| SH-3 | Owner and admin can list and revoke shares | S |

### 3.7 Admin console (new)

| ID | Requirement | Pri |
|---|---|---|
| AD-1 | Separate page `/admin`, admins only | M |
| AD-2 | Users: create / edit / disable / delete / reset password / set role / set permission flags (upload, rename, move, delete) | M |
| AD-3 | Public access: enable or disable, plus the public principal's permission flags | M |
| AD-4 | Settings editable at runtime and stored in the DB: read-only mode, op flags, upload limits, stale-upload TTL, rate limit, show hidden files | M |
| AD-5 | Overview: version, uptime, disk usage, active uploads, active sessions | S |
| AD-6 | Audit log (logins, failed logins, user changes, deletes) with retention | S |
| AD-7 | **Update check on demand only**: the check runs **only when the Info (ℹ) button is opened**. No background polling, no telemetry. The server queries GitHub releases (cached 1 h). If a newer version exists, admins see *"NanoCloud vX.Y.Z is available — run `nanocloud update` on the host"* (or *"pull the new image"* when running in Docker) with a link to the release notes. Can be disabled in settings | M |

### 3.8 Frontend (parity + auth)

| ID | Requirement | Pri |
|---|---|---|
| UI-1 | Keep the current look and feel and the vanilla JS module structure. Swap `api.php`/`download.php` calls for the new REST client | M |
| UI-2 | Login page; header shows the current user, an Admin link (admins), and logout. Anonymous visitors (public access on) see a **Login** button | M |
| UI-3 | UI hides or disables actions the caller lacks permission for (the server still enforces everything) | M |
| UI-4 | Keep: grid/list, sort, theme, multi-select, context menu, long-press, drag-drop (files and folders), keyboard shortcuts, toasts, responsive layout | M |
| UI-5 | **Cache busting after upgrade** (parity with `index.php`): every CSS/JS URL **and every ES-module import** (via a generated import map) carries a build ID. The build ID is a content hash of the embedded assets, so it changes on any frontend change, not only on version bumps. Versioned assets are cached `immutable`, and HTML pages are `no-cache` | M |
| UI-6 | **Stale-tab detection**: the API returns the server build ID. If an open tab sees a different one (the server was upgraded while the tab stayed open), show a "NanoCloud was updated — reload" banner | S |

### 3.9 CLI & operations

| ID | Requirement | Pri |
|---|---|---|
| OP-1 | `nanocloud serve [--data DIR] [--bind ADDR] [--port N] [--config FILE]` | M |
| OP-2 | `nanocloud admin reset-password`, `admin create`, `user list`, `setup-token` (re-print) | M |
| OP-3 | Config precedence: CLI flags > env (`NANOCLOUD_*`) > `data/config.toml` > defaults. Runtime-tunable settings live in the DB (admin console) | M |
| OP-4 | Structured logs to stdout (`RUST_LOG`-style level filter) | M |
| OP-5 | `nanocloud doctor`: check data dir permissions, free space, DB integrity | C |
| OP-6 | `GET /healthz` for Docker health checks | M |
| OP-7 | Online DB backup (`nanocloud backup <file>` via SQLite `VACUUM INTO`) | S |
| OP-8 | **Guided CLI updater** `nanocloud update` (alias `nanocloud --update`), **binary installs only**: show current → latest version + release notes, ask for confirmation, download the asset for this OS/arch, verify SHA-256 against `SHA256SUMS`, back up the DB, swap the binary atomically (keeping `nanocloud.old`), then tell the user how to restart (detects systemd and offers `systemctl restart nanocloud`). `--check` reports only; `--yes` is non-interactive; `--rollback` restores `nanocloud.old`. In Docker it refuses and prints the `docker pull` instructions | M |
| OP-9 | Detect the install type (`binary` / `docker`) and expose it in `/api/v1/info` so the UI shows the right update hint | M |

### 3.9a Database & data migrations

| ID | Requirement | Pri |
|---|---|---|
| MG-1 | **Schema migrator** built in: ordered, forward-only SQL migrations embedded in the binary, tracked by `PRAGMA user_version` plus a `schema_migrations` table (version, name, checksum, applied_at) | M |
| MG-2 | Runs automatically at `serve` startup. All pending migrations are applied in **one transaction**, so the DB is either fully upgraded or unchanged. Failure → rollback and refuse to start with a clear message | M |
| MG-3 | **Automatic pre-migration backup** (`data/backups/pre-migration-<UTC timestamp>-schema<old>.db` via `VACUUM INTO`), keeping the last N (default 3) | M |
| MG-4 | **Downgrade protection**: if the DB schema is newer than the binary knows, refuse to start and explain (protects against running an old binary after `update --rollback` without restoring the backup) | M |
| MG-5 | Migrations can include Rust code steps (data back-fills, config or layout changes), not only SQL | M |
| MG-6 | `nanocloud migrate --status` / `--dry-run` CLI | S |
| MG-7 | **v3 → v4 upgrade path**: v3 has no DB, so the upgrade means pointing `storage_dir` at the old `storage/` folder. A doc covers mapping `config/local.php` settings to `config.toml`. Optional `nanocloud import-v3-config <local.php>` | S |

### 3.10 Dropped from the PHP version

- **In-app (web) self-update** (`update_api.php`) — replaced by the guided CLI updater (OP-8) for binaries and `docker pull` for containers. The update check is shown in the Info dialog (AD-7). The cache-busting part is kept (UI-5).
- PHP-specific config (`FILE_OWNER/GROUP` chown), Apache/lighttpd configs. The process just runs as the desired user (in Docker: `--user`).
- Client-driven recursive search (replaced by FM-7).
- Per-user private spaces and quotas (not wanted — single shared space).
