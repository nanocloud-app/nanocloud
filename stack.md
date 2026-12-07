# NanoCloud v4 (Rust rewrite) — Technology Stack

Status: **REVIEWED v3** — decisions from review recorded in §6. Target: **v4.0.0**
Guiding rule: *smallest set of mature, pure-Rust (or vendored) dependencies that gives a static, single-binary, low-memory server.* Every crate below must justify itself. If the standard library plus ~50 lines can do the job, we don't add a crate.

---

## 1. Summary

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust stable** (edition 2024, MSRV pinned in `rust-toolchain.toml`) | Static binaries, predictable memory, no GC |
| Async runtime | **Tokio** (multi-thread, worker threads = min(cores, 4)) | De-facto standard; required by Axum |
| HTTP framework | **Axum 0.8** + **tower / tower-http** | Thin, Tokio-native, streaming bodies, extractors fit our auth model |
| Database | **SQLite** via **rusqlite** (`bundled` feature) | SQLite compiled into the binary, so no system lib. Synchronous API runs on a small dedicated pool via `spawn_blocking` |
| Migrations | Built-in migrator: embedded `migrations/NNNN_name.sql` (+ optional Rust steps), `PRAGMA user_version` + `schema_migrations` table, auto-backup before migrating (§3.7) | ~150 lines, no extra crate, no build-time DB needed |
| Password hashing | **argon2** (RustCrypto), Argon2id | OWASP-recommended. Params tuned for a Pi (see §5) |
| Randomness / hashing | **rand** (`OsRng`), **sha2**, **crc32c** | Session/upload/share tokens, token hashing at rest, chunk checksums |
| Frontend embedding | **rust-embed** | Embeds `web/` at compile time, with a SHA-256 per file used for the build ID (cache busting, §3.6). In debug builds it reads from disk, so you get live reload while editing JS/CSS |
| Frontend | **Vanilla HTML / CSS / ES modules** (existing code, no build step, no npm) | Required by the task. Keeps the toolchain Rust-only |
| CLI | **clap 4** (derive) | `serve`, `update`, `migrate`, `admin reset-password`, `user list`, … |
| HTTP client | **ureq** (rustls, blocking) | Only for the GitHub release check and the CLI updater. Small, no Tokio coupling, run via `spawn_blocking` in the server |
| Binary swap | **self-replace** | Atomic self-replacement of the running executable, including Windows where a running `.exe` can't be overwritten directly |
| Config | **serde** + **toml** | `data/config.toml`, env overrides `NANOCLOUD_*` |
| Logging | **tracing** + **tracing-subscriber** (env-filter, compact/JSON) | Structured logs to stdout, request spans via `tower-http::trace` |
| Errors | **thiserror** (library modules), **anyhow** (only in `main`/CLI) | Typed errors that map cleanly to HTTP status codes |
| MIME | **mime_guess** | Extension to MIME map. We keep a small override table for media |
| Time | **time** (or `std::time` + unix seconds in DB) | Cookie expiry, RFC 7231 dates for `Last-Modified` |
| Search walk | **walkdir** | Deep search in `spawn_blocking`, results streamed as NDJSON |
| ZIP download (S) | **async_zip** (store mode) or a hand-written stored-ZIP writer | Streams folder downloads with constant memory |
| Thumbnails (C) | **image** (jpeg/png/webp/gif features only) | Pure Rust, optional cargo feature `thumbnails` |
| TLS (C) | **axum-server** + **rustls** behind cargo feature `tls` | Optional. Most users terminate TLS in a reverse proxy |
| Testing | `cargo test`, **tower::ServiceExt::oneshot** for handler tests, **tempfile**, **reqwest** (dev-dep) for end-to-end | No external test infrastructure |
| Lint / CI | `cargo fmt`, `cargo clippy -D warnings`, `cargo deny` (licences/advisories), GitHub Actions | |
| Cross-compile | **cargo-zigbuild** for all Linux musl targets. Native GitHub runners for macOS and Windows (see §4) | Fully static Linux binaries. Zig handles the C compile of bundled SQLite |
| Container | **`FROM scratch`** + prebuilt static binary, multi-arch via `docker buildx` (`amd64`, `arm64`, `arm/v7`) | Image ≈ binary size (~8–12 MB). Runs as non-root, one volume `/data` |

**Deliberately not used:** sqlx (compile-time checks need a DB or offline cache, and it's heavier), Diesel/SeaORM (ORM overkill for ~8 tables), tower-sessions / axum-login (our session model is about 150 lines and we want full control over cookie flags and DB layout), any JS framework or bundler, OpenSSL (rustls only), jemalloc/mimalloc by default (we only add one if musl malloc shows up in profiles).

---

## 2. Process architecture

```
┌──────────────────────────── nanocloud (one process) ────────────────────────────┐
│  Tokio runtime                                                                  │
│                                                                                 │
│  Axum router ── tower layers: trace · timeout · body-limit · compression(json)  │
│     │            · security headers · CSRF(origin) · auth(session→Principal)    │
│     ├─ /            embedded web UI (rust-embed)                                │
│     ├─ /admin       embedded admin console                                      │
│     ├─ /api/v1/auth      login · logout · me · setup                            │
│     ├─ /api/v1/fs        list · mkdir · rename · move · delete · search         │
│     ├─ /api/v1/uploads   create · put chunk · status · complete · cancel        │
│     ├─ /api/v1/files     GET/HEAD content (Range, conditional)                  │
│     ├─ /api/v1/shares    create · list · revoke   /s/{token}  public access     │
│     └─ /api/v1/admin     users · settings · stats                               │
│                                                                                 │
│  Services:  auth · perms · fs (path resolver) · upload engine · stream engine   │
│  Background: janitor (expired sessions, stale uploads, disk-usage cache)        │
│  On demand:  update check (only when the Info dialog opens, cached 1 h)         │
│                                                                                 │
│  DB pool: 1 writer conn (Mutex) + N reader conns, WAL mode, via spawn_blocking   │
└───────────────┬──────────────────────────────────────────┬─────────────────────┘
                │                                          │
        data/nanocloud.db (SQLite, WAL)          storage dir (default data/storage)
                                                 <storage>/.nanocloud/uploads/<id>.part
                                                 data/previews/  (optional)
```

### Data directory (one persistent volume)

```
data/
├── config.toml          # optional, created on first run with commented defaults
├── backups/             # automatic pre-migration / pre-update DB backups (last N kept)
├── nanocloud.db         # + -wal, -shm
├── storage/             # THE shared space (default). Can be relocated: storage_dir = "/mnt/usb/media"
│   └── .nanocloud/
│       └── uploads/     # in-progress uploads — inside the storage root, so they're ALWAYS on the
│                        # same filesystem → atomic rename. Hidden from listings & search.
└── previews/            # thumbnail cache (optional feature)
```

If `storage_dir` points outside `data/`, the in-progress uploads live in `<storage_dir>/.nanocloud/uploads/`, which keeps the "same filesystem" guarantee. The DB and config always stay in `data/`.

---

## 3. Key design decisions

### 3.1 SQLite access: rusqlite + `spawn_blocking`
- `PRAGMA journal_mode=WAL; synchronous=NORMAL; foreign_keys=ON; busy_timeout=5000`.
- **One writer connection** behind a `tokio::sync::Mutex` and a small **reader pool** (2–4 connections). This avoids `SQLITE_BUSY` storms and is plenty for a home server.
- All queries are hand-written SQL in a `db/` module (repository functions). No ORM.
- The CLI (`admin reset-password`) opens the same DB file directly. WAL allows this while the server is running.

### 3.2 Filesystem is the source of truth
- The DB does **not** mirror the directory tree. Listing = `tokio::fs::read_dir`. Files added out-of-band (SMB, rsync) appear immediately.
- The DB stores what the filesystem can't: users, sessions, permission flags, upload sessions, share links, settings, audit log.
- A path resolver turns a relative path into an absolute path under the single storage root. It rejects `..`, absolute paths, NUL, Windows drive/UNC prefixes, the reserved `.nanocloud` directory, and symlinks escaping the root, and is the only code allowed to build storage paths.

### 3.2a Permission model
- Principals: `admin` (all permissions), `user`, and `public` (one row in `settings`, active only when public access is on).
- `Principal` is resolved once per request by the auth middleware (session cookie → user, or no cookie → public, or 401 if public is off).
- View/stream/download needs any valid principal. Writes check the flags `upload`, `rename`, `move`, `delete`, gated by the global `read_only` switch. That's one function, `perms::require(principal, Perm::Move)`, called at the top of every write handler.

### 3.3 Upload protocol (custom, tus-inspired, minimal)
```
POST   /api/v1/uploads                 {path, name, size, mtime, fingerprint, chunkSize?}
       → 201 {id, chunkSize, totalChunks, received:[…bitmap…]}    (existing session returned if fingerprint matches → resume)
PUT    /api/v1/uploads/{id}/chunks/{n} raw body (Content-Length required, optional X-Chunk-CRC32C)
       → 204                            written with pwrite at n*chunkSize into .nanocloud/uploads/{id}.part
GET    /api/v1/uploads/{id}            → {received bitmap, bytesReceived}
POST   /api/v1/uploads/{id}/complete   → verify all chunks + size, fsync, rename(O_EXCL semantics) → 201 {entry}
DELETE /api/v1/uploads/{id}            → cancel, unlink temp file
```
- Why not full **tus**? tus adds protocol surface (creation-with-upload, extensions, HEAD offsets) and its JS client is a dependency. Our protocol supports **parallel, out-of-order chunks** (tus core is sequential) and needs about 150 lines of vanilla JS.
- Default chunk size **8 MiB** (fewer requests than today's 2 MiB, still small enough to retry cheaply on Wi-Fi). Server max chunk 64 MiB.
- Memory per chunk = one 64 KiB buffer (body stream → `File::write_at`). It never holds a whole chunk in RAM.
- The final rename never overwrites: `renameat2(RENAME_NOREPLACE)` on Linux, `renamex_np(RENAME_EXCL)` on macOS, `MoveFileExW` without `REPLACE_EXISTING` on Windows, and `link`+`unlink` as the generic fallback. Concurrent uploads can't overwrite each other. Wrapped in one small `fs::rename_noreplace()` function.

### 3.4 Streaming engine
- Custom handler (about 150 lines) rather than `tower_http::ServeFile`, because we need ACL checks, disposition policy, rate limiting, and private/public caching per request.
- `tokio::fs::File` + `seek` + `take(len)` → `ReaderStream` with a 64 KiB capacity → `Body::from_stream`. Backpressure is natural, and a client disconnect drops the stream.
- Range parser: single range only (all browsers and media players use single ranges). Multi-range returns `200` with the full body, which RFC 9110 allows.

### 3.5 Sessions & security
- Cookie `nc_session` = 32 random bytes (base64url). The DB stores `sha256(token)`, so a leaked DB can't be replayed.
- `HttpOnly; SameSite=Lax; Path=/`. `Secure` is added when the request arrived over HTTPS (directly, or `X-Forwarded-Proto` from a configured trusted proxy). Config `cookie_secure = "auto" | "always" | "never"`.
- **Works on both plain-HTTP LAN and HTTPS.** Browsers drop `Secure` cookies on `http://`, so a fixed `Secure` flag would break LAN login. `auto` picks per request. The same server can be reached at `http://192.168.1.10:8080` on the LAN and at `https://cloud.example.com` through a reverse proxy, and login works on both.
- *How HTTPS fits in:* NanoCloud speaks plain HTTP by default. For HTTPS, the usual home-server setup puts a reverse proxy (Caddy, nginx, Traefik) in front. It holds the certificate and forwards to NanoCloud, and the docs will include a copy-paste Caddy example (automatic Let's Encrypt). Built-in TLS (`--tls-cert/--tls-key`, rustls) is a later, optional milestone.
- Sliding idle timeout (default 7 days) plus an absolute cap (30 days). Sessions are rotated on login and on privilege change.
- CSRF: state-changing methods require `Origin`/`Sec-Fetch-Site` to match the host, on top of SameSite. No CSRF tokens needed for a same-origin SPA.
- Login throttling: in-memory token bucket per IP and per username (a `Mutex<HashMap>` cleaned by the janitor). No extra crate.
- Security headers: `Content-Security-Policy` (self only), `X-Content-Type-Options`, `Referrer-Policy: same-origin`, `X-Frame-Options: DENY`.
- First-run **setup token**: random, printed to stdout and stored hashed. `/setup` requires it. It's invalidated once the admin exists.

### 3.6 Frontend & cache busting
- Existing `public/assets/**` moves to `web/` with minimal churn. `index.php` → `index.html` **template**. Add `login.html`, `setup.html`, `admin.html`.
- `nanocloudClient.js` is rewritten against `/api/v1` with `fetch`. The upload engine keeps XHR for upload progress events.
- **Cache busting (ports and improves the `index.php` mechanism):**
  1. **Build ID** = short hash over all embedded asset hashes (rust-embed provides SHA-256 per file), computed once at startup. Any frontend change, not just a version bump, produces a new ID.
  2. At startup the server **renders each HTML page once** into memory. It replaces `{{BUILD}}` in `<link>`/`<script>` URLs (`/assets/css/base.css?v={{BUILD}}`) and injects a generated `<script type="importmap">` that maps **every** embedded `.js` module to `…?v=BUILD`. This is exactly what `index.php` does today, so nested and dynamic `import`s are busted too.
  3. Headers: HTML → `Cache-Control: no-cache`. Assets requested with the current `?v=` → `public, max-age=31536000, immutable` (no revalidation round-trips on the Pi). Assets without a matching `v` → `no-cache` + `ETag`.
  4. **Stale-tab banner:** `/api/v1/info` returns `build`. `nanocloudClient.js` compares it with the build ID baked into the page and shows "NanoCloud was updated — reload" if they differ.
- **Preferences:** theme / view mode / sort / show-hidden are stored per user in the DB (`GET/PUT /api/v1/me/preferences`) and mirrored to `localStorage`, so the anti-FOUC inline script still applies the theme before first paint. Anonymous visitors use `localStorage` only.
- **Update check:** only when the Info dialog opens, the UI calls `GET /api/v1/info/update` → the server asks `api.github.com/repos/<owner>/nanocloud/releases/latest` (cached 1 h, off-switch `update_check = false`) → admins see *"vX.Y.Z available — run `nanocloud update`"*, or the `docker pull` hint when `install_type = docker`.

### 3.7 Migrations (DB and data)
- `migrations/0001_init.sql`, `0002_….sql`, … are embedded with `include_str!` and registered in an ordered `MIGRATIONS: &[Migration]` table. A migration is `Sql(&str)` or `Rust(fn(&Transaction) -> Result<()>)` for back-fills and config/layout changes.
- Startup sequence: open DB → read `user_version` → if it's **greater than** the latest known version, refuse to start (downgrade protection) → if pending migrations exist on a non-empty DB, run `VACUUM INTO data/backups/…` first, then apply **all pending migrations in one transaction** (the DB is either fully upgraded or unchanged), recording `(version, name, sha256, applied_at)` in `schema_migrations` and finishing with `PRAGMA foreign_key_check`.
- Checksums of already-applied migrations are verified at startup, so editing a shipped migration is caught in development.
- Rule: **shipped migrations are immutable**. Every schema change is a new file. Tests run all migrations from empty and from a fixture of every released schema.

### 3.8 Guided CLI updater (`nanocloud update`, binary installs only)
```
$ nanocloud update
Current version : 4.0.0 (linux-arm64, binary install at /usr/local/bin/nanocloud)
Latest version  : 4.1.0  — released 2027-01-15
Release notes   : https://github.com/<owner>/nanocloud/releases/tag/v4.1.0
  - …changelog lines…
Proceed with update? [y/N] y
Downloading nanocloud-4.1.0-linux-arm64.tar.gz … done (9.8 MB)
Verifying SHA-256 … OK
Backing up database → data/backups/nanocloud-pre-4.1.0-20270115T1012.db … OK
Installing … OK (previous binary kept as /usr/local/bin/nanocloud.old)
NanoCloud is running as systemd service 'nanocloud'. Restart now? [Y/n]
```
- Flags: `--check`, `--yes`, `--version <v>`, `--rollback`. Exit codes are scriptable.
- Docker detection (`/.dockerenv` or `NANOCLOUD_INSTALL=docker`, set in our image) → prints `docker pull …` / `docker compose pull && docker compose up -d` instead.
- If the binary's directory isn't writable, it says so and suggests `sudo nanocloud update`.
- DB migration happens on the next `serve` start (§3.7), not in the updater, so there's one code path.

---

## 4. Build & distribution

Release matrix (GitHub Actions, on tag `v*`):

| Platform | Target triple | Runner / tool | Typical device |
|---|---|---|---|
| Linux arm64 | `aarch64-unknown-linux-musl` | ubuntu + cargo-zigbuild | Pi 3/4/5 (64-bit OS), ARM NAS, cloud ARM |
| Linux x86_64 | `x86_64-unknown-linux-musl` | ubuntu + cargo-zigbuild | PCs, NAS, mini-PCs |
| Linux armv7 | `armv7-unknown-linux-musleabihf` | ubuntu + cargo-zigbuild | Pi 2/3/4 on 32-bit Pi OS |
| Linux armv6 | `arm-unknown-linux-musleabihf` | ubuntu + cargo-zigbuild | Pi Zero / Zero W / Pi 1 |
| macOS arm64 | `aarch64-apple-darwin` | macos runner | Apple Silicon |
| macOS x86_64 | `x86_64-apple-darwin` | macos runner | Intel Mac |
| Windows x86_64 | `x86_64-pc-windows-msvc` | windows runner | Windows PCs |
| Docker | `linux/amd64, linux/arm64, linux/arm/v7` | `docker buildx`, copies the musl binaries into `scratch` | Any Docker host |

- Artifacts: `nanocloud-<ver>-<os>-<arch>.tar.gz` (`.zip` for Windows) + `SHA256SUMS`.
- Release profile: `opt-level=3`, `lto="thin"`, `codegen-units=1`, `strip=true`, `panic="abort"`.
- Portability rules: no Linux-only syscalls outside `fs::platform` (`fallocate`, `renameat2`), all with fallbacks. Paths handled with `std::path`, and Windows-reserved names are rejected by the sanitiser.
- Target numbers (verified in a milestone): binary ≤ 15 MB, idle RSS ≤ 20 MB, 1 GB upload over LAN on a Pi 4 at disk speed with RSS growth < 10 MB.
- Extras: `systemd` unit + `install.sh` for bare-metal Linux, `docker-compose.yml` example.

## 5. Pi-specific tuning defaults

| Setting | Default | Note |
|---|---|---|
| Tokio worker threads | `min(num_cpus, 4)` | Pi 4/5 = 4 cores |
| Blocking pool max | 16 | fs + SQLite work |
| Argon2id | m = 19 MiB, t = 2, p = 1 | OWASP minimum. About 100–200 ms on a Pi 4. Configurable |
| Upload chunk | 8 MiB, 3 parallel chunks/file, 3 parallel files | |
| Max concurrent uploads (server) | 16 chunk requests | `tower::limit::ConcurrencyLimit` on the chunk route |
| Stream buffer | 64 KiB | |
| SQLite cache | `cache_size = -8000` (8 MB) | |

---

## 6. Review decisions (2026-12-07)

| # | Question | Decision |
|---|---|---|
| 1 | Permission model | **Single shared space.** No private user spaces. Everyone (users + public when enabled) can view/stream. Grantable flags per user and for public: upload, rename, move, delete. Admin has all |
| 2 | First-run setup token | **Yes** — printed on the console, required by `/setup` |
| 3 | Platforms | **All popular binaries** (open-source project): Linux arm64/x86_64/armv7/armv6, macOS arm64/x86_64, Windows x86_64, multi-arch Docker |
| 4 | HTTPS | Auth must work on **both plain-HTTP LAN and HTTPS** (`cookie_secure=auto`, trusted-proxy support, Caddy example). Built-in TLS deferred (optional milestone) |
| 5 | Update mechanism | Web self-update **dropped**. The update check runs **only when the Info button is clicked**. If one is available, show "run `nanocloud update`". A **guided CLI updater** handles binary installs. Docker users get `docker pull` instructions (§3.8) |
| 6 | Name | **nanocloud** (binary, crate, image) |
| 8 | Version | Rewrite ships as **v4.0.0** (PHP line ends at v3.4.0) |
| 9 | Migrations | Built-in migrator with auto-backup + downgrade protection (§3.7) |
| 10 | Preferences | Theme/view/sort saved per user on the server. Admins get a "show hidden files" toggle |
| 11 | Commits | Author **Souvik Pal &lt;souvik.ranju@gmail.com&gt;** (repo-local git config set) |
| 7 | Cache busting | **Keep and improve** the `index.php` mechanism (versioned URLs + generated import map), using a content-hash build ID and a stale-tab banner (§3.6) |
