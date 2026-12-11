# NanoCloud v4 — Implementation Plan

Branch: `v4_development` → merged to `main` at **v4.0.0**
Inputs: `requirements.md` (IDs like `UP-3`), `stack.md`, `project_structure.md`

## How we work
- Milestones are implemented **one at a time, in order**. Each milestone ends with a review with you before the next one starts.
- This file is the single progress tracker. Update the status table, tick tasks, and add notes under each milestone as work happens.
- **Definition of done** (every milestone): `cargo fmt` + `cargo clippy -D warnings` clean · tests for the milestone pass · no regression in earlier tests · relevant docs updated · committed as `Souvik Pal <souvik.ranju@gmail.com>` · reviewed with you.
- Legend: ⬜ not started · 🟨 in progress · ✅ done · ⏸ deferred

---

## Status

| # | Milestone | Covers | Status |
|---|---|---|---|
| P | Planning: requirements, stack, structure, plan | — | ✅ |
| M0 | Repository restructure & Rust scaffolding | NF-3 | 🟨 awaiting review (macOS/Windows CI deferred, see notes) |
| M1 | Core server, config, database & migrator | NF-7/8/10, OP-1/3/4/6/7, MG-1…6 | 🟨 awaiting review |
| M2 | Embedded frontend & cache busting | NF-3, UI-5/6 | 🟨 |
| M3 | Authentication, setup & sessions | AU-1…9/11, SP-2/6, OP-2 | 🟨 |
| M4 | Filesystem API, permissions & search | SP-1…10, FM-1…7, UI-1…4, SH-1 | 🟨 |
| M5 | Streaming / download engine | ST-1…6 | 🟨 |
| M6 | Upload engine (chunked, resumable) | UP-1…12, NF-4/5/6 | 🟨 |
| M7 | Admin console, preferences & audit | AD-1…6, PR-1…4, AU-10, SP-7/11 | 🟨 |
| M8 | Update check & guided CLI updater | AD-7, OP-8/9 | 🟨 |
| M9 | Packaging, cross-platform release & Pi validation | NF-1/2/4/9, NF-4 targets | 🟨 |
| M10 | Documentation, hardening & v4.0.0 release | MG-7, all | 🟨 (regression run, merge and tag open) |
| — | Post-4.0 backlog | SH-2/3, FM-8/9/10, ST-7/8, NF-11, OP-5 | ⏸ |

---

## P — Planning ✅
- [x] Review v3 implementation, list defects → `requirements.md` §1
- [x] Feature requirements → `requirements.md`
- [x] Technology stack → `stack.md` (reviewed)
- [x] Project structure → `project_structure.md` (reviewed)
- [x] Plan → `plan.md` (approved)
- [x] Commit planning docs on `v4_development`

---

## M0 — Repository restructure & Rust scaffolding 🟨
**Goal:** v3 safely parked in `legacy/`, an empty-but-building Rust project, and CI running.

Tasks
- [x] `git mv` all v3 files into `legacy/` (keep layout), plus `legacy/README.md` ("v3.4.0 reference snapshot")
- [x] Copy `legacy/public/assets/` → `web/assets/` in a **copy-only commit**
- [x] `Cargo.toml` (`nanocloud` 4.0.0-dev, release profile, features `thumbnails`, `tls` declared but empty), `rust-toolchain.toml`, `deny.toml`, `.gitignore` (target/, data/)
- [x] Module skeleton from `project_structure.md` (empty modules compile)
- [x] `nanocloud --version`, `nanocloud serve` stub that binds and answers `GET /healthz`
- [x] `.github/workflows/ci.yml`: fmt, clippy, test on Linux/macOS/Windows, cargo-deny. Legacy is excluded. The v3 `release.yml` is disabled until M9

Exit criteria: `cargo build` on all three OSes in CI · `curl /healthz` → `200 ok` · `legacy/` intact (`git log --follow` works on a moved file).

Notes (2026-12-07)
- Verified locally (Linux x86_64, Rust 1.97.1): `fmt`, `clippy -D warnings`, `cargo test` (2 tests), `cargo deny check` all pass.
- `nanocloud serve` binds, prints the banner, answers `/healthz` → `200 ok`, and exits cleanly on SIGTERM.
- `git log --follow legacy/src/Services/UploadService.php` shows the full v3 history.
- **Open:** macOS and Windows builds are checked by CI on the first push. **Nothing is pushed until the functionality has been fully tested on the Linux dev host** (user decision, 2026-12-07).
- Dependencies are kept minimal and added per milestone (M0: axum, tokio, tower-http, clap, anyhow, thiserror, tracing).
- Placeholder modules hold only doc comments naming their milestone, so the module map is visible from day one.

---

## M1 — Core server, config, database & migrator 🟨
**Goal:** a production-shaped server process with persistent state and safe schema evolution.

Tasks
- [x] `config.rs`: defaults < `data/config.toml` < `NANOCLOUD_*` env < CLI flags. Generate a commented `config.toml` on first run
- [x] Data dir init: `data/`, `storage/`, `storage/.nanocloud/uploads/`, `backups/`, with permission checks and clear errors
- [x] `db/mod.rs`: writer connection + reader pool, WAL pragmas, `db.read()/db.write()` async helpers over `spawn_blocking`
- [x] `db/migrate.rs`: ordered `MIGRATIONS` (SQL + Rust steps), `user_version` + `schema_migrations`, checksum verification, pre-migration `VACUUM INTO` backup (keep last N), **downgrade guard**
- [x] `migrations/0001_init.sql`: the tables settled so far (see notes)
- [x] `db/settings.rs` typed settings with defaults
- [x] `error.rs` (`AppError` → JSON error), `tracing` setup, request trace layer, body-limit default. Timeouts: see notes
- [x] Graceful shutdown (SIGINT/SIGTERM/Ctrl-C): drain, WAL checkpoint
- [x] Startup banner (as in the original rewrite brief), `GET /healthz`
- [x] CLI: `migrate --status | --dry-run`, `backup <file>`
- [x] `jobs.rs` janitor skeleton (periodic tick; first job: `PRAGMA optimize` every 6 h)

Tests: migrations from empty; a fake "future" schema triggers the downgrade guard; a failed migration rolls back and leaves the DB untouched; a backup file is created; config precedence.
Exit criteria: first start creates the data dir and DB and prints the banner. Restart is idempotent. Idle RSS is measured and recorded here.

Notes (2026-12-07)
- Verified locally (Linux x86_64): `fmt`, `clippy -D warnings`, `cargo test` (36 tests: 28 unit, 8 integration), `cargo deny check` all pass. Its only warnings are duplicate transitive crates (`syn`, `windows-sys`).
- **Idle RSS: 5.8 MB** (release build, x86_64, right after start, `VmRSS`). Release binary: 4.4 MB. To be re-measured on the Pi in M9.
- End to end with the release binary:
  - First start prints "Database initialized. / Storage directory created" and the localhost + LAN URLs.
  - Restart prints "Database ready." and takes no backup.
  - SIGTERM / Ctrl-C exits 0, and the WAL is checkpointed, so no `-wal`/`-shm` files are left behind.
  - The error paths stop startup with a clear message and exit code 1:
    - a DB with a newer schema (downgrade guard);
    - a typo'd or mistyped key in `config.toml`;
    - a missing DB for `migrate`/`backup`.
- **Design decisions (deviations from the original plan, docs updated):**
  - *One migration per milestone.* `0001_init` holds `users`, `sessions`, `user_prefs`, `settings`, `audit_log`. `uploads` comes in M6 and `shares` with the sharing milestone, so the upgrade path (backup + migrate) is exercised during development.
  - *All pending migrations run in one transaction.* This is stronger than one transaction per migration: the DB is either fully upgraded or unchanged. It ends with `PRAGMA foreign_key_check`. `requirements.md` MG-2 and `stack.md` §3.7 are updated.
  - *Backup name:* `backups/pre-migration-<UTC timestamp>-schema<NNNN>.db`. Timestamp-first sorts chronologically, and `NNNN` is the schema the backup contains. MG-3 is updated.
  - *New modules* (`project_structure.md` updated):
    - `bootstrap.rs`: the startup sequence, shared by `serve` and the tests.
    - `data_dir.rs`: directory creation and checks.
    - `clock.rs`: timestamps.
    - The console banner lives in `cli/serve.rs`.
  - `--data` / `NANOCLOUD_DATA` is a global flag, so `migrate`/`backup` find the same DB.
  - A relative `storage_dir` in `config.toml` is relative to the data dir. On the CLI or env it is relative to the working directory.
  - The config refuses a data dir inside the storage dir (the DB would be downloadable).
  - Log colours appear only on a terminal: journald and Docker get plain text.
- **Timeouts:**
  - There is no global request timeout, because it would cut off long downloads, streams and uploads.
  - On shutdown, in-flight requests get an 8 s drain window, so `docker stop` never hangs.
  - Slow-client (header read / idle connection) timeouts are moved to M10 hardening.

## M2 — Embedded frontend & cache busting 🟨
**Goal:** the existing UI is served from the binary with v3-equivalent (improved) cache busting.

Tasks
- [x] `web/mod.rs`: rust-embed of `web/`, asset handler with MIME, `ETag`, and cache rules (`immutable` when `?v=BUILD` matches, otherwise `no-cache`)
- [x] `web/render.rs`: build ID = hash of the embedded asset hashes. Render HTML templates once at startup: `{{BUILD}}` and a generated `{{IMPORTMAP}}` covering every `.js` module
- [x] `web/index.html` from `legacy/public/index.php` (anti-FOUC theme script kept)
- [x] `GET /api/v1/info` → `{version, build, installType, capabilities}`
- [x] `banners.js`: stale-build "NanoCloud was updated — reload" banner (polls `/info` when the tab becomes visible)
- [x] Dev mode: debug build reads `web/` from disk, so editing JS/CSS needs no rebuild

Tests: rendered HTML contains versioned URLs and an import map that covers all JS files; cache headers per case; build ID changes when an asset changes.
Exit criteria: the UI shell loads in the browser from the single binary. Changing a JS file + rebuild → the browser fetches the new file with no hard refresh.

Notes (2026-12-07)
- Verified locally: `fmt`, `clippy -D warnings`, 54 tests, `cargo deny check` pass. Release binary 5.1 MB (frontend embedded), idle RSS 4.4 MB.
- Release binary, with curl:
  - `/` → `text/html; charset=utf-8`, `no-cache`, ETag. All CSS/JS/image URLs and the import map carry `?v=<build>`.
  - `/assets/...?v=<current build>` → `public, max-age=31536000, immutable`. No stamp or an old stamp → `no-cache`. `If-None-Match` → `304`.
  - `/assets/../x` → 404. v3 bookmarks (`/index.php`, `/public/…`) redirect to the app.
  - `/api/v1/info` → `{version, build, installType, platform, capabilities}` with `no-store`.
- Every relative `import` in `web/assets/js` resolves to an embedded module (static check; 19 modules).
- **Open:** loading the shell in a real browser (no browser on the dev host). The v3 UI still calls `api.php`, so the file list stays empty until M4 ports the client to `/api/v1`. Check this during the full Linux-host test.
- **Design decisions:**
  - The build ID is a content hash: the first 12 hex chars of SHA-256 over the sorted (path, file SHA-256) pairs of every embedded file. Any asset change produces a new ID, even without a version bump. The version is available as `{{VERSION}}`.
  - Page templates are the top-level `web/*.html` files. An unknown or unterminated placeholder fails startup (and a unit test), so a typo cannot ship.
  - Debug builds run in *Live* mode: `web/` is read from disk and pages are re-rendered per request, and assets are never `immutable`. Release builds render once at startup.
  - All URLs stay relative (`assets/…`, `api/v1/…`), so NanoCloud works behind a reverse proxy under a sub-path.
  - README screenshots moved from `web/assets/images/` to `docs/images/`, so they are not embedded in the binary.
  - The stale-tab banner checks `/api/v1/info` when the tab becomes visible (at most once a minute) and every 30 min while visible.

---

## M3 — Authentication, setup & sessions 🟨
**Goal:** secure first-run setup, login/logout, and host-side recovery, working over HTTP and HTTPS.

Tasks
- [x] Setup token: generated when no admin exists, printed in the banner (`http://host:8080/setup?token=…`), stored hashed, invalidated after use. `nanocloud admin setup-token` re-issues it
- [x] Redirect everything to `/setup` until an admin exists. Add `setup.html` + `pages/setup.js`
- [x] `auth/password.rs` (Argon2id with Pi-tuned parameters, benchmarked on the Pi), `auth/token.rs`
- [x] Sessions: create/touch (sliding idle + absolute expiry)/revoke; cookie `HttpOnly; SameSite=Lax; Secure=auto` (direct TLS or trusted-proxy `X-Forwarded-Proto`); rotate on login
- [x] `POST /auth/login`, `POST /auth/logout`, `GET /me`. Add `login.html` + `pages/login.js` with the plain-HTTP notice (AU-11)
- [x] `Principal` extractor: session → Admin/User, no session → Public (if enabled) or 401 → login redirect for pages
- [x] CSRF middleware (Origin / `Sec-Fetch-Site`), login throttling (per IP, per username), security headers (CSP etc.)
- [x] CLI: `admin reset-password [--user]` (revokes that user's sessions), `admin create`, `user list`. Safe while the server runs
- [x] Janitor: purge expired sessions, GC throttle entries
- [x] Audit entries: setup, login ok/fail, logout, password reset

Tests: setup without/with a wrong/valid token; setup is impossible once an admin exists; login/logout; disabled user blocked; Secure flag on HTTPS and absent on HTTP; CSRF rejection on a cross-origin POST; throttle kicks in; CLI reset works while the server runs and kills old sessions.
Exit criteria: fresh install → setup → admin logged in, on both `http://LAN-IP` and through an HTTPS proxy.

---

Notes (2026-12-07)
- Verified locally: `fmt`, `clippy -D warnings`, 105 tests (70 unit + 35 integration, including `tests/auth.rs` and `tests/cli.rs`, which runs the real binary against a live instance), and `cargo deny check` pass.
- Release binary, with curl:
  - The banner prints the setup link. `/` → 303 `setup`.
  - Setup with a wrong token → 403. With the right token → 201 and a session cookie. A second setup → 409.
  - Login (case-insensitive username), `/me` and logout work. A cross-site logout → 403.
  - Pages carry the hashed-script CSP and the security headers.
  - `admin reset-password` while the server runs logged out both sessions; `/me` → 401 afterwards.
- **Open:**
  - A real browser check of the login and setup pages (no browser on the dev host).
  - Setup through an HTTPS reverse proxy. The Secure-cookie logic is covered by tests, but not by a real proxy.
  - Argon2 parameters: OWASP defaults (m = 19 MiB, t = 2, p = 1), with at most 2 hashes at a time. Benchmark on the Pi during M9 and tune if a login takes over about 0.5 s.
- **Design decisions:**
  - Session tokens are 32 random bytes; only their SHA-256 is stored. Idle timeout 7 days, absolute lifetime 30 days. `last_seen_at` is written at most once a minute.
  - Logging in revokes the session the browser already had (rotation).
  - Setup token: 16 random bytes, stored hashed in `settings`. A new token is issued on every start while no admin exists. It is consumed in the same transaction that creates the admin, and `admin create` consumes it too.
  - Errors don't reveal accounts. A wrong password and an unknown user get the same 401, and unknown users still pay for one Argon2 verify. A disabled account answers 403 only when the password is right.
  - Throttle: token buckets per IP (burst 10, one attempt per 30 s) and per username (burst 5, one per 60 s). A successful login refunds its attempt. Answers 429 with `Retry-After`.
  - CSRF applies to unsafe methods. `Sec-Fetch-Site` must be `same-origin` or `none`; otherwise `Origin`, if present, must match `Host` (or `X-Forwarded-Host` from a trusted proxy). Requests with neither header (curl, old browsers) pass, and `SameSite=Lax` still protects them.
  - Page CSP: `script-src 'self'` plus the hash of each inline script, computed at render time. API responses get `default-src 'none'`.
  - Public access (`public_enabled` + `public_permissions` settings) makes anonymous visitors a `Public` principal. The admin UI to change it comes in M7.
  - For M7: the last admin must never be deleted, demoted or disabled, or the server would be locked out. (Recovery is possible only through `admin create` on the host.)

---

## M4 — Filesystem API, permissions & search 🟨
**Goal:** v3 file-management parity on the new API, with permissions enforced.

Tasks
- [x] `fs/resolver.rs` + `fs/sanitize.rs`: traversal, NUL, absolute/UNC, Windows reserved names, `.nanocloud` reserved, symlink-escape checks (port the v3 `PathValidator`/`Sanitizer` rules)
- [x] `perms.rs`: `require(principal, Perm)` with the `read_only` override; public principal flags from settings; admin = all
- [x] `fs/ops.rs`: list (dirs first, size, mtime, child count, hidden filtering; `hidden=1` for admins only), mkdir, rename, move (many), recursive delete (many), atomic no-overwrite
- [x] `fs/disk.rs`: cached disk usage, refreshed by the janitor / after writes
- [x] `fs/search.rs` + `GET /fs/search`: streamed NDJSON, depth/result caps, cancel on disconnect
- [x] Frontend: `api.js` replaces `nanocloudClient.js`; `state.js` holds principal + perms; hide/disable actions per perms; header user menu / Login button; deep links `/#/a/b` (SH-1); deep search uses the server endpoint; existing keyboard/context-menu/long-press/drag-drop behaviour preserved
- [x] Audit entries: mkdir, rename, move, delete

Tests: permission matrix (admin/user-with-flags/user-without/public on/off/read-only) × every operation; traversal and symlink-escape attempts; name conflicts; out-of-band files appear; search streaming + caps.
Exit criteria: everything v3 could do with files (except upload and download) works through the v4 UI under the permission model.

Notes (2026-12-07)
- Verified locally: `fmt`, `clippy --all-targets -D warnings`, 140 tests (94 unit + 46 integration, including 11 in `tests/fs.rs`), and `cargo deny check` pass. `cargo test --release` passes too: the M2 Live-mode test is now skipped in release builds, where Live mode is not the default.
- Release binary, with curl:
  - Setup, then `/me` as admin.
  - List: folders first, child counts, storage meter. Hidden items appear only with `hidden=1`.
  - mkdir (201), rename, and a batch move with one missing item: two moved, one `not_found`.
  - Streamed search (`curl -N`) ends with a `done` line.
  - A batch delete of a folder plus a file inside it deletes the folder only.
  - `..` → 400, a cross-site POST → 403, anonymous with public access off → 401.
  - The page loads `api.js` and `nav.js` with build-stamped URLs.
- **Open:**
  - A real browser check of the ported UI (no browser on the dev host). There is no JS engine either, so the JS was checked only by a static import/export check and a bracket-balance heuristic.
  - Check during the Linux-host test: list, breadcrumbs, back button, deep links, rename/move/delete (single and batch), the move tree, deep search, the user menu, logout, and the admins' hidden-items toggle.
- **Deviations:**
  - Moving between two disks (e.g. a second drive mounted inside the storage) answers `conflict`: "Moving between different disks is not supported yet." A copy-then-delete fallback is in the backlog.
  - The admins' "Show hidden items" toggle (in View options, remembered in `localStorage`) arrived here instead of M7. M7 still moves it into the server-side preferences.
- **Interim states, until later milestones:**
  - Uploads are refused in `api.js` until M6.
  - Open and download links already point at `api/v1/files/content` (with `download=1`), which arrives in M5.
  - The header Admin link comes in M7.
  - The update check reads the version from `api/v1/info`, but the check and install still call v3's `update_api.php` until M8.
- **Design decisions:**
  - Paths are relative to the storage and use `/`. Path segments may not be empty, `.`, `..` or contain NUL (on Windows also `\`, `:` or a reserved name). The resolved path must stay inside the storage, even through symlinks, and outside the private `.nanocloud` folder at the root.
  - New names (mkdir, rename) are also refused if they contain control characters or characters Windows forbids, or are Windows reserved names, so that the storage stays portable.
  - Batches (move and delete) report each item: `{done, failed: [{path, code, message}]}`. Items inside another item of the same batch are dropped, so a folder and its contents count once.
  - Moves and renames never overwrite: they use an atomic no-replace rename, and a taken name answers `conflict`.
  - Search walks the tree on every request (no index). The walk stops at 500 results, 200,000 entries visited, depth 32, or 20 s, and the `done` line says which limit stopped it. The walk also stops when the browser disconnects.
  - The storage meter is cached for 5 s and dropped after every write made through NanoCloud.
  - `/me` returns permissions with read-only mode already applied, so the UI only checks one set of flags. The server enforces every rule again.

---

## M5 — Streaming / download engine 🟨
**Goal:** correct, efficient media streaming and downloads (fixing v3 defects #2 and #10).

Tasks
- [x] `stream/range.rs`: `a-b`, `a-`, `-n`, clamping, `416` + `Content-Range: */size`; multi-range → `200` full body
- [x] `stream/conditional.rs`: `ETag`, `Last-Modified`, `If-None-Match`, `If-Modified-Since`, `If-Range`, `HEAD`
- [x] `stream/mime.rs`: MIME overrides (port the v3 map), inline vs attachment policy (never inline HTML/JS/SVG), RFC 5987 filenames, `nosniff`
- [x] Bounded 64 KiB streaming; disconnect stops reading; `Cache-Control: private`
- [x] `stream/ratelimit.rs`: optional global/per-connection limit (setting)
- [x] Frontend: open/download through `/api/v1/files/content`
- [ ] Video/audio seeking verified in real players (Linux-host test, see notes)

Tests: range edge-case table (including the v3 bug cases); conditional request matrix; HTML files are never served inline; memory stays flat while streaming a multi-GB file (manual on the Pi, numbers recorded here).
Exit criteria: seeking works in Chrome, Firefox, Safari, and VLC (network stream) for MP4/WebM/MKV.

Notes (2026-12-07)
- Verified locally: `fmt`, `clippy --all-targets -D warnings`, 172 tests (109 unit + 63 integration, including 16 in `tests/streaming.rs`), and `cargo deny check` pass.
- Release binary, with curl:
  - `HEAD` returns all headers, including `Content-Length`, with no body.
  - `bytes=-1000` of a 3 GiB file → 206 with the right `Content-Range`.
  - An HTML file is sent as an attachment with `default-src 'none'`.
  - **Memory:** streaming the whole 3 GiB file (about 2.2 s over loopback) kept the server's RSS flat at 6.8 MB.
  - **Disconnect:** a client that went away after 1 s left the server reading nothing more.
- **Open:**
  - Seeking in real players: Chrome, Firefox, Safari, and VLC as a network stream, for MP4/WebM/MKV. This is the milestone's exit criterion.
  - The same memory measurement on the Pi.
  - Inline PDFs in Chrome and Firefox under the file CSP (it allows `object-src 'self'` for the built-in viewers).
- **Design decisions:**
  - Endpoint: `GET|HEAD /api/v1/files/content?path=…[&download=1]`. Any principal that may browse may open files; hidden files are for admins only, as in listings.
  - **Inline only for script-free types:** images except SVG, browser-playable video/audio, PDF, plain text and JSON. Everything else (HTML, SVG, JS, XML, unknown types) is an attachment, and `download=1` always is. The frontend's Download menu entry now uses `download=1`; a plain click still opens the file.
  - **Content type:** v3's override map, then `mime_guess`, then sniffing the first 512 bytes for extensionless names (common magic numbers, otherwise UTF-8 text → `text/plain`).
  - **CSP:** inline files get `default-src 'none'; img-src/media-src/object-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'self'` (no scripts, same-origin framing for future previews). Attachments keep the API default.
  - **Validators:** strong `ETag` = size and modification time in nanoseconds (hex). `Last-Modified` is in whole seconds.
  - **Conditional requests:**
    - `If-None-Match` takes precedence over `If-Modified-Since`.
    - `If-Range` needs a strong ETag match or the exact date; otherwise the whole file is sent.
    - `If-Match` and `If-Unmodified-Since` are not implemented; downloads are read-only, so they add nothing.
  - **Ranges:**
    - Single ranges only. Multi-range and malformed headers get the whole file (200).
    - `416` has a JSON error body (`range_not_satisfiable`) and `Content-Range: bytes */size`.
  - **Caching:** `Cache-Control: private, no-cache` (revalidate every time, never in shared caches).
  - **Rate limits:** settings `download_rate_limit` (all downloads together) and `download_rate_limit_per_download`, in bytes per second, 0 = off (the default). Token buckets with one second of burst; a new limit applies to downloads that start afterwards. The UI to set them comes in M7.
  - Downloads are not written to the audit log: every seek is a request, so it would flood the log.

---

## M6 — Upload engine (chunked, resumable) 🟨
**Goal:** reliable, bounded-memory uploads with cross-device resume (fixing v3 defects #1, #3–#8).

Tasks
- [x] `fs/platform.rs`: `rename_noreplace` (Linux `renameat2`, macOS `renamex_np`, link+unlink fallback elsewhere, Windows included), `preallocate`, `fsync` file + dir
- [x] `db/uploads.rs` + `upload/bitmap.rs`: session row, received bitmap, resume lookup by (principal, dir, name, fingerprint)
- [x] `upload/writer.rs`: stream body → positioned write, exact length check, optional `X-Chunk-CRC32C`
- [x] API: `POST /uploads`, `PUT /uploads/{id}/chunks/{n}`, `GET /uploads/{id}`, `POST /uploads/{id}/complete`, `DELETE /uploads/{id}`; single-request upload for small files (`POST /uploads/file`)
- [x] Checks: `upload` perm, disk space (+ preallocate), chunk size limits, global concurrency limit on the chunk route
- [x] Folder uploads: relative paths, intermediate dirs created safely
- [x] Janitor: expire stale sessions (setting, default 24 h), delete orphaned `.part` files
- [x] Frontend `upload/chunked.js` + adapted `uploader.js`: parallel chunks (3) and files (3), exponential back-off, resume after reload/another device, cancel, pause/resume (UP-12)
- [x] Audit entry: upload completed (records the uploader, SP-11)
- [ ] Browser test of the upload UI and the 5 GB Wi-Fi exit criterion (Linux-host test, see notes)

Tests: out-of-order and parallel chunks; duplicate chunk is idempotent; wrong length rejected; resume after a server restart; two concurrent uploads of the same name → exactly one wins, no overwrite; cancel frees the disk; public-principal uploads are session-bound; RSS stays flat during a 10 GB upload (Pi, recorded here).
Exit criteria: a 5 GB file uploaded over Wi-Fi to a Pi survives a forced disconnect and resumes from another browser.

Notes (2026-12-07)
- Verified locally: `fmt`, `clippy --all-targets -D warnings`, 209 tests (131 unit + 78 integration, including 16 in `tests/uploads.rs`), `cargo test --release` and `cargo deny check` pass.
- Release binary, with curl:
  - A 20 MiB file in 3 chunks of 8 MiB, sent out of order. Wrong-length, bad-checksum and out-of-range chunks get 400; an early complete gets 409 "1 chunk(s) are still missing".
  - After a server restart, the same `POST /uploads` resumes the same session (200, `resumed: true`, received chunks listed). Sending chunk 1 twice gives 204 twice. The completed file is byte-identical to the source.
  - Whole-file upload into `Docs/sub` with `createFolders` and `mtime` works; the same name again → 409; 9 MB in one request → 413.
  - Cancel deletes the preallocated `.part` file. Without a session (public access off) → 401. No warnings in the log.
- **Open:**
  - The upload UI in real browsers: progress, pause/resume, cancel, folder drops, resume after reload. There is no JS engine on this host, so the frontend only had static checks (imports resolve, brackets balance).
  - Exit criterion: 5 GB over Wi-Fi to a Pi, forced disconnect, resume from another browser.
  - RSS during a 10 GB upload on the Pi.
  - The browser does not send `X-Chunk-CRC32C` yet. CRC32C is not built into browsers, and hashing in JS costs CPU on every chunk while TCP and TLS already protect the data. The server supports the header for other clients.
  - If a whole-file upload succeeds but its response is lost, the retry gets 409 "already exists" (the file is there). Rare and harmless; chunked uploads do not have this problem.
- **Deviations:**
  - Windows uses the hard-link + unlink fallback for `rename_noreplace` instead of `MoveFileExW`. It is atomic for files as well and keeps one code path for every non-Linux/macOS system.
  - `upload/finish.rs` (placing the finished file) is a separate module from `session.rs`, so the chunked and whole-file paths share it.
- **Design decisions:**
  - **Storage:** chunks are written in place into a preallocated `<storage>/.nanocloud/uploads/<id>.part`, so completing needs no copy. A chunk's bit is set only after `sync_data`, so a crash never marks missing data as received.
  - **Idempotent chunks:** a chunk that is already stored gets 204 without its body being read, so retries are cheap.
  - **Locking:** each session has a fence. Chunks take it shared, complete and cancel take it exclusively, and the janitor only takes it if it is free, so an upload in progress is never expired.
  - **Limits:**
    - Chunks of 64 KiB to 64 MiB, 8 MiB by default.
    - At most 2^20 chunks.
    - At most 16 chunk bodies written at once; beyond that → 429 with `Retry-After: 1`.
    - 60 s idle timeout per body.
    - At most 100 open uploads per account (counted in the same transaction as the insert).
    - Whole-file uploads: ≤ 8 MiB, `Content-Length` required.
  - **Order of checks when opening:** destination name and permissions, then free disk space, then preallocation. The file is created before the row, so a crash leaves only an orphan file, which the janitor removes.
  - **Ownership:**
    - Someone else's session is a 404.
    - Public visitors' sessions have no owner and cannot be found by fingerprint, only by their 128-bit ID (kept in the browser's `localStorage`).
    - Seeing and cancelling one's own session needs no permission.
  - **Completing:**
    - Requires every chunk; otherwise 409, and the session is kept.
    - If the part file is gone, the row is deleted → 404.
    - The file is moved with `rename_noreplace`. If the name was taken meanwhile → 409, and the session is kept, so the user can rename or cancel.
    - The `mtime` is applied, then the file and its folder are fsynced.
  - **Janitor** (`expire stale uploads`, every 15 min): deletes sessions idle longer than `upload_stale_hours` (default 24), `.part` files with no row after 10 min, and leftover whole-upload `.tmp` files after 1 h.
  - **Client fingerprint:** `v1:size:lastModified:fnv1a(first + last 64 KiB)`. It is cheap, and it stops a different file with the same name, size and date from being mixed in. `crypto.subtle` is only available over HTTPS.
  - **Client retries:** network errors, 408, 429 and 5xx are retried up to 8 times with exponential back-off (1 s → 30 s, ±25 % jitter), or after the server's `Retry-After`. Other errors stop the file at once. Pausing aborts the requests in flight; they are sent again on resume.
  - **Client file names:** `sanitizeFilename`/`sanitizeSegment` now follow the server's rules (Windows-forbidden characters → `_`, trailing dots and spaces stripped, device names prefixed) and keep non-Latin letters, which v3 replaced.

---

## M7 — Admin console, preferences & audit 🟨
**Goal:** full administration from the browser, plus per-user preferences.

Tasks
- [x] Admin API: users CRUD, disable, role, permission flags, reset password (set new or generated; the one-time reset link is deferred, see notes), revoke sessions; settings (public access + public perms, default user perms, read-only, upload/download limits, stale TTL, audit retention, update check); overview stats; audit log query
- [x] `admin.html` + `pages/admin/*.js` (Users, Access & settings, Overview & sessions, Audit log), in the v3 look (same tokens, header gradient, buttons)
- [x] `GET/PUT /me/preferences` + `prefs.js` (theme incl. "system", view mode, sort, show hidden), `localStorage` mirror, no FOUC; anonymous → localStorage only
- [x] `POST /me/password`; list/revoke own sessions (AU-10), on the new `account.html`
- [x] "Show hidden files" toggle for admins in the main UI (done in M4; now synced with the account)
- [x] Janitor: audit log retention
- [ ] Browser test of the admin console, account page and preference sync (Linux-host test, see notes)

Tests: non-admin is denied every admin route; the last admin can't be demoted, disabled, or deleted; a permission change takes effect immediately; prefs round-trip and persist across a server restart and upgrade (migration fixture).
Exit criteria: all user and permission management can be done without the CLI. The theme follows the user across two browsers.

Notes (2026-12-07)
- Verified locally: `fmt`, `clippy --all-targets -D warnings`, 234 tests (143 unit + 91 integration, including 7 in `tests/admin.rs`, 5 in `tests/me.rs` and the new page-gating test in `tests/auth.rs`), `cargo test --release` and `cargo deny check` pass. JS static checks (imports resolve, brackets balance) pass for all 33 modules.
- Release binary, scripted over HTTP (28 checks):
  - `/admin` and `/account` are served to the admin. A user gets `./` for `/admin` and 403 from the admin API. Public visitors get `login` for `/account`.
  - Creating a user without a password returns a generated one, which logs in.
  - A permission change shows in the user's next `/me`.
  - The user's password change answers 204.
  - Settings validation answers 400, and enabling public access works.
  - The overview counts users; the audit log pages backwards; revoking a user's session from the admin list signs them out.
  - Self-disable is refused with 403.
- **Open:**
  - Real-browser checks:
    - all four admin tabs and the account page;
    - the generated-password dialog (and its Copy fallback over plain HTTP);
    - the exit criterion: the theme follows the user across two browsers.
  - Logging in on a second browser applies the account's theme before the file manager paints. The login page writes the mirror before redirecting.
- **Deviations:**
  - **No one-time reset link.** The admin sets a password or has one generated, which is shown once. A link needs a new token table and a new page for little gain on a home server. The user can change the password on the Account page afterwards.
  - **"Upgrade (migration fixture)" test:** `user_prefs` exists since the initial migration, so there is no older schema to upgrade from. The restart test covers persistence.
  - **Settings show download limits, not stream limits.** M5 has one rate limit for all content (global and per download), and both are editable.
- **Design decisions:**
  - **Lockout rules** (`auth/accounts.rs`, one transaction with the audit entry):
    - Admins cannot demote, disable or delete themselves → 403.
    - After every change at least one enabled admin must remain → 409, as defense in depth.
    - Disabling an account ends its sessions at once.
    - Role and permission changes need nothing extra: every request reads them afresh.
  - **Passwords:**
    - A wrong current password answers 403, not 401: the frontend treats 401 as "session ended" and redirects to login.
    - Changing one's own password signs out every *other* session. So does an admin resetting their own; for anyone else, a reset signs out every session.
    - Wrong current passwords count towards the login throttle.
  - **Session IDs** in lists are the hex token hash. It identifies the session but cannot be turned back into the token.
  - **Preferences:**
    - Stored per user on the server, with a `localStorage` mirror under the v3 keys, so the anti-flash script keeps working; "system" is stored as no value.
    - Server values win on `/me` and login.
    - Values only the browser has seed the account, so the first browser after upgrading from v3 keeps its choices.
    - Changes are saved 800 ms after the last one, and flushed with `keepalive` on `pagehide`.
    - `showHidden` is only stored for admins.
  - **Settings:**
    - `PATCH` takes only known fields (`deny_unknown_fields`).
    - Ranges: stale uploads 1–720 h, audit retention 0–3650 days (0 = forever).
    - Each change is audited with the patch as its detail.
    - The form only sends edited fields, so rounding MB values for display never changes a stored byte value.
  - **Audit log:** newest first, 100 per page (max 500), paged by entry ID (`before` / `nextBefore`), with an optional exact action filter. Retention is a daily job.
  - **Pages:** `/admin` and `/account` are gated server-side, like the other pages: before setup → `setup`, no account → `login`, non-admin on `/admin` → `./`. All DOM is built with `textContent`; no server value is parsed as HTML.

---

## M8 — Update check & guided CLI updater 🟨
**Goal:** a safe upgrade path for binary installs, with a hint in the UI (no background polling).

Tasks
- [x] `update/` (`release.rs`, `github.rs`, `check.rs`): GitHub latest release (ureq + rustls), semver compare, 1 h cache, `update_check` setting
- [x] `GET /api/v1/info/update` (admin), called **only when the Info dialog opens**. The Info dialog shows "vX.Y.Z available — run `nanocloud update`" or the `docker pull` hint (from `installType`)
- [x] `update/install.rs`: pick the asset for OS/arch, download with progress, verify against `SHA256SUMS`, DB backup, swap in the new binary with `nanocloud.old` kept, `--rollback`
- [x] `cli/update.rs`: guided flow (stack.md §3.8), `--check`, `--yes`, `--version`; systemd detection + restart offer; "not writable → use sudo" message; refusal + instructions in Docker; `--update` alias
- [x] Rollback safety: the downgrade guard (M1) explains how to restore the matching backup
- [ ] Exit criterion on a Pi with real releases (needs M9's release pipeline; see notes)

Tests: release JSON parsing and asset selection per target (fixtures); checksum mismatch aborts without touching the binary; rollback restores; Docker detection.
Exit criteria: updating a test release `v4.0.0-rc1 → v4.0.0-rc2` on a Pi via `nanocloud update` works end to end.

Notes (2026-12-07)
- **Verified locally:**
  - `fmt`, `clippy --all-targets -D warnings`, 278 tests (171 unit + 107 integration), `cargo test --release` and `cargo deny check` pass. The JS static checks pass for all 33 modules.
  - The new `tests/update.rs` (16 tests) runs against `tests/common/release_server.rs`, a small loopback HTTP server that plays the GitHub API and the downloads:
    - API: available, up to date (same or older version), no releases yet, failure with GitHub's message, setting off (GitHub not contacted), admins only, and the one-hour cache (a second request does not reach GitHub).
    - CLI (on a copy of the real binary): `--check` exits 3; `--yes` installs, keeps the original bytes as `nanocloud.old`, leaves nothing else next to the binary, and writes `pre-update-99.0.0-…db` into `data/backups`. A wrong checksum exits 1 with the binary untouched. With no terminal and no `--yes` the update is cancelled (exit 4). An unknown `--version` is refused. Docker exits 5 without contacting GitHub. Rollback swaps both ways and fails clearly without `.old`. `--update` runs the command.
  - Release binary, by hand, against `python3 -m http.server` as the release server and with the server running on the same data directory: the Info endpoint (401 anonymous, `no-store`, `available`, one GitHub request for two calls); `update --check` → 3; no terminal → 4; `--yes` → download, SHA-256, "it runs and reports 99.0.0", backup of the live database, install; `--rollback`; a release whose binary reports the wrong version is refused with nothing left behind; `NANOCLOUD_INSTALL=docker` → 5 with the pull commands.
  - The real GitHub API is reachable over TLS (ring), but this host's shared address had used up the anonymous limit (403, `x-ratelimit-remaining: 0`). That is now reported as "GitHub's limit of requests from this network is used up; try again in N minutes".
- **Bug found by the tests:** `args_conflicts_with_subcommands`, added for `--update`, made `--data` conflict with every command. It is gone; `--update` with another command, or options with no command, are usage errors (exit 2) instead.
- **Open:**
  - The Pi exit criterion needs published releases (M9). The flow is the same as above; only the asset name and TLS differ.
  - Browser check of the Info dialog: version line for everyone, the four states for admins, the release-notes link.
  - The systemd restart offer was not exercised here (no `nanocloud` unit on this host).
- **Deviations:**
  - **No `self-replace` crate.** The swap is small and explicit (`install.rs::replace`): on Unix, the running binary is copied to `nanocloud.old` (written as a temp file, then renamed) and the staged `nanocloud.new` is renamed over the binary, so the path never points at a missing or half-written file. On Windows the running binary is renamed out of the way first, and restored if the second rename fails.
  - **No restore command.** When a database is newer than the binary, the error explains how to restore: stop the server, move the database and its `-wal`/`-shm` aside, copy in the newest `pre-update-…` backup with a schema this binary understands (named in the message). A command that does this would have to be safe against a running server; instructions are enough for a rare case.
  - **The updater does not migrate the database.** It only backs it up (`pre-update-<version>-<time>-schemaNNNN.db`, pruned with the other backups); the new version migrates it on its first start, with its own backup, so there is one upgrade path for every install.
  - **TLS uses `ring`, not `aws-lc-rs`.** rustls marks its ring provider deprecated (no post-quantum key exchange). Everything fetched is public and checked against `SHA256SUMS`, and ring builds for armv6 and every other target without cmake.
- **Design decisions:**
  - **Releases:** assets are `nanocloud-<version>-<platform>.tar.gz` (`.zip` on Windows) plus one `SHA256SUMS`. Platforms: `linux-arm64`, `linux-x64`, `mac-arm64`, `win-arm64`, `win-x64` (32-bit ARM Linux and Intel Macs were dropped), derived from the build target (`build.rs` → `version::TARGET`). M9's release workflow must use these names.
  - **Which release:** a stable build asks `/releases/latest` (never a pre-release). A pre-release build (like `4.0.0-dev`, or an rc) looks through the newest 30 releases, pre-releases included. Versions compare by semver precedence, so pre-release tags should be numbered `rc.1`, `rc.2`… (`rc10` sorts before `rc2`).
  - **Safety order:** everything that can fail runs before the binary is touched: asset and checksum file present, directory writable, download (256 MiB cap), SHA-256, unpack only the executable, stage as `nanocloud.new` and run `--version` (it must report the expected version), database backup. Only then the swap.
  - **Questions:** without a terminal the answer is "no" (exit 4), so a script must say `--yes`. Exit codes: 0 done or up to date, 1 failed, 3 update available (`--check`), 4 cancelled, 5 not possible (Docker).
  - **Docker** is detected by `NANOCLOUD_INSTALL=docker` (set in the image) or `/.dockerenv`. `NANOCLOUD_INSTALL=binary` overrides the file. Containers get pull instructions and are never changed in place.
  - **`NANOCLOUD_RELEASES_URL`** points the check and the updater at another repository API (forks, mirrors, tests) and then also allows plain HTTP. By default only HTTPS is used, redirects included.
  - **The server's check:** one request at a time (concurrent callers wait for it), one hour cache, five minutes for failures, notes cut at 4000 characters. No credentials and nothing about the install are sent (User-Agent `nanocloud/<version>`).
  - **Info dialog:** the running version, install type and platform for everyone; the update status only for admins. All text is set with `textContent`; the release link must be http(s). Removed the v3 in-browser install UI and its CSS.

---

## M9 — Packaging, cross-platform release & Pi validation 🟨
**Goal:** one tag push produces every artifact. Performance targets are verified on real hardware.

Tasks
- [x] `release.yml`: matrix (Linux arm64/x86_64/armv7/armv6 musl via cargo-zigbuild; macOS arm64/x86_64; Windows x86_64), archives, `SHA256SUMS`, GitHub release with changelog
- [x] `packaging/Dockerfile` (`scratch`, non-root, `VOLUME /data`, `NANOCLOUD_INSTALL=docker`, `HEALTHCHECK`), multi-arch push to GHCR — **changed:** the image goes to Docker Hub (`souvikranju/nanocloud`), built and pushed by hand; the release workflow does nothing for Docker
- [x] `docker-compose.yml`, `nanocloud.service`, `install.sh` (download + verify + systemd), `Caddyfile.example`
- [x] Smoke test of every artifact in CI (run `--version`, start, `/healthz`)
- [ ] Pi 4 (and Pi Zero 2 / armv6 if available) validation: binary size, idle RSS, RSS under 3 concurrent uploads + 2 streams, upload/download throughput, Argon2 login latency (tune `auth/password.rs` parameters if a login exceeds ~0.5 s). Record the numbers here — measured on the x86_64 Linux host so far (see notes); the Pi is still open

Exit criteria: `git tag v4.0.0-rc1` → all artifacts published. Targets from `stack.md` §4 met or deviations documented.

Notes (2026-12-07)
- **Verified locally:**
  - `fmt`, `clippy --all-targets -D warnings`, 281 tests (173 unit + 108 integration; one more is debug-only), `cargo test --release` and `cargo deny check` pass. The JS static checks pass for all 33 modules.
  - New `nanocloud health` command (for Docker's `HEALTHCHECK`; the image has no curl): finds the port the way `serve` does (`--port`, `NANOCLOUD_PORT`, `config.toml`), asks `GET /healthz` on loopback, exit 0 or 1. Integration test against a real `serve` process (fails before the start, then `ok (http://127.0.0.1:<port>)`).
  - `packaging/smoke-test.sh` (the CI smoke test) on the glibc and the static musl release binaries: version, start on an empty data directory, `health`, setup link. A wrong expected version fails.
  - `install.sh --no-service --prefix <tmp>` against a fake release server (`NANOCLOUD_RELEASES_URL`) with a real archive: newest release, `--version v…`, missing tag, unknown option (exit 2), unwritable prefix, service without root, wrong checksum (nothing changed), a binary reporting the wrong version (refused), piped `| sh -s --`. Under `dash`, with only `wget`, and with a BusyBox userland (`sh`, `wget`, `tar`, `awk`, `sha256sum`).
  - `systemd-analyze verify` accepts the unit (with the path pointed at a real binary, as `--prefix` does).
  - Docker (amd64, the musl binary built here): image 9.05 MB, user 10001, healthy within seconds; `/healthz` 200; `nanocloud update` inside exits 5 with the compose commands; `docker stop` exits 0 in 0.4 s; restart on the same volume works; a host directory owned by someone else fails with the clear "not writable … Docker" hint, and `--user` fixes it. `docker-compose.yml` (with a local-image override) comes up healthy.
  - Both workflow files parse (PyYAML). The release workflow itself only runs on GitHub (on the tag push).
- **Measured on this x86_64 Linux host** (release builds; data on tmpfs, so throughput is not disk speed):

  | | musl (release artifact) | glibc (`cargo build`) |
  |---|---|---|
  | Binary | 9.05 MB | 8.9 MB |
  | Idle RSS | 6.5 MB | 8.1 MB |
  | Login (Argon2, m = 19 MiB, t = 2) | 28–31 ms; 4 at once: 32/32/62/62 ms | 25–30 ms |
  | RSS after 9 logins | 7.0 MB | 8.6 MB (160 MB before the fix below) |
  | 3 × 256 MiB uploads + 2 × 512 MiB streams | peak 12.1 MB (+5.0 MB), 575 MB/s per upload, 415 MB/s per stream | peak 16.2 MB (+7.6 MB) |
  | 3 × 1 GiB uploads + 2 streams | — | peak 19.2 MB (+6.2 MB), ~970 MB/s per upload |

  stack.md §4 targets (binary ≤ 15 MB, idle RSS ≤ 20 MB, growth < 10 MB for 1 GB) are met here. The Pi numbers (and whether Argon2 needs tuning there) are still open.
- **Bugs found:**
  - **glibc kept Argon2's memory.** After the first freed 19 MiB block, glibc raises its mmap threshold, so later hashes come from per-thread malloc arenas and are never returned: nine logins took the server from 8 MB to 160 MB. `main.rs` now sets `M_MMAP_THRESHOLD` (1 MiB) on glibc Linux, which turns the raising off (the crate's only `unsafe`, one `mallopt` call before any thread exists). musl (all Linux release builds) never had the problem.
  - **The I/O error was printed twice** ("not writable: Permission denied …  hint: …: Permission denied …"): the `source` field of `DataDirError` was both in the message and in anyhow's chain. Renamed to `cause`.
  - **Setup link in a container** pointed at the container's own IP. In Docker the banner now shows `localhost` and says to use the host's address and published port.
- **Open:**
  - The release workflow has not run (no push until the Linux-host testing is done). First run: `v4.0.0-rc.1`. Things only CI can show: cargo-zigbuild for the four musl targets (ring and SQLite through zig cc), QEMU smoke tests for ARM, Rosetta on the macOS runner, Git Bash on Windows, the buildx multi-arch push.
  - Pi validation (table above on a Pi 4 / Zero; disk throughput; Argon2 latency on a Cortex-A53/A72).
  - `install.sh` with the service (needs root and systemd): user creation, unit install, start, setup link from the journal. `nanocloud update`'s systemd restart offer and its new fallback to the service's data directory.
  - The `ci.yml` packaging job (shellcheck is not installed here).
- **Deviations:**
  - **No busybox helper stage in the Dockerfile.** `WORKDIR /data` after `USER` creates the data directory owned by the server's user, so the image is only `scratch` plus the binary, and building it pulls nothing. SQLite's temporary files go to the working directory (`/data`), as the image has no `/tmp`.
  - **The local musl build used the host's gcc** (`CC_…=gcc` with `-U_FORTIFY_SOURCE -DSQLITE_DISABLE_LFS`), because zig and musl-gcc are not installed and Docker Hub is blocked here. CI uses cargo-zigbuild, whose zig ships musl headers.
  - **No `TZ` option in the compose file:** `scratch` has no time zone data, and logs are in UTC.
- **Design decisions:**
  - **Tag = version.** The workflow fails unless the tag minus `v` equals `Cargo.toml`'s version (the updater requires the new binary to report its release's version). A tag with `-` is a pre-release: no `latest` image tag, not marked latest on GitHub.
  - **Nothing is published unless everything passed:** the release job needs every build (each smoke-tested) and the image, which must report healthy before the multi-arch push.
  - **Archives** contain `nanocloud-<ver>-<platform>/` with the binary, LICENSE, README.md and, on Linux, `nanocloud.service`; install.sh installs the unit from the archive, so the unit always matches the binary.
  - **Image tags:** `ghcr.io/<owner>/nanocloud:<version>` and `:latest` (stable releases only); platforms linux/amd64, linux/arm64, linux/arm/v7 from the same musl binaries as the archives.
  - **Release notes:** the version's `## [X.Y.Z]` section of CHANGELOG.md, else the commits since the previous tag; install, update and image lines appended.
  - **systemd unit:** user `nanocloud`, `StateDirectory=nanocloud` (`/var/lib/nanocloud`), strict sandboxing (`ProtectSystem=strict`, empty capability set, `MemoryDenyWriteExecute`, …); other storage needs `ReadWritePaths=` via `systemctl edit` (explained in the file).
  - **`install.sh`** is POSIX sh (BusyBox works), needs curl or wget and sha256sum or shasum, verifies before installing, and swaps the binary by rename. Re-running it updates. `nanocloud update` backs up the service's database even when run without `--data`: it reads `NANOCLOUD_DATA` from the `nanocloud` unit.

---

## M10 — Documentation, hardening & v4.0.0 release 🟨
**Goal:** ship.

Tasks
- [x] Docs: README (v4), QUICK_START (binary, Docker, systemd), CONFIGURATION, API, ARCHITECTURE, SECURITY, HTTPS (Caddy/nginx), UPGRADING_FROM_V3 (point `storage_dir` at the old `storage/`, config mapping), TROUBLESHOOTING, CHANGELOG
- [x] ~~Optional `nanocloud import-v3-config <local.php>` (MG-7)~~ — **removed** (owner's decision): moving from v3 is manual, described in `docs/UPGRADING_FROM_V3.md`. The v3 bookmark redirects stay.
- [x] Security review pass (auth, path resolver, upload, headers); `cargo audit`/`deny` clean
- [x] Slow-client protection: header-read and idle-connection timeouts (deferred from M1; a global request timeout would break long transfers)
- [ ] Full regression run on Pi + desktop browsers + mobile (iOS Safari, Android Chrome)
- [ ] Merge `v4_development` → `main`, tag **v4.0.0**, release

Notes (2026-12-07)
- **Verified locally:**
  - `fmt`, `clippy --all-targets -D warnings`, 308 tests (197 unit + 111 integration; one is debug-only, so 307 under `--release`), `cargo deny check` and the JS checks (33 modules) pass. All relative links and anchors in README, CHANGELOG and `docs/` resolve.
  - **Slow clients** (release binary): partial headers closed after 29.8 s; an idle keep-alive connection closed after 29.8 s; headers sent slowly over 2.7 s still served (200); a 200 MB download byte-identical at about 1 GB/s, Range → 206; on SIGTERM the idle connection closed at once and a 1 MB/s download was cut at the 8 s drain (exit after 8.01 s).
  - **import-v3-config** (release binary, against a running server): `--dry-run` without a database; the real import stores the settings (visible in `GET /admin/settings`) with a `settings.change` audit entry by `(command line)`; a file without `$STORAGE_ROOT` prints the `storage_dir = "<v3>/storage"` line to add. The config file keeps its mode (unit test, 0640).
  - **v3 links:** `/download.php?path=…&file=…` and `/public/download.php?…` redirect (303, relative) to `api/v1/files/content?path=…` with the path percent-encoded; the file arrives (integration test and live run).
  - **Security review** of auth (sessions, setup token, throttle, CSRF), the path resolver, uploads, headers, download types and the frontend's HTML sinks (all escaped or constant). One finding, fixed (below). Everything else is in docs/SECURITY.md.
- **Bugs found:**
  - **The private folder under another name.** `Storage::entry` compared the last segment lexically, so on Windows (trailing dots or spaces) and on FAT disks (8.3 short names such as `NANOCL~1`) `.nanocloud` could be renamed or deleted through an alias. An existing, non-symlink entry is now resolved to its real name and refused if it is the private folder. Windows test added; FAT is not live-tested (below).
  - **`import-v3-config` under sudo** replaced `config.toml` with a root-owned file with root's umask, which the service user might not read. The new file now gets the old one's mode and owner.
  - **Docker docs:** `--user` together with the *named* volume cannot work (the volume belongs to 10001). QUICK_START and the compose file now use host directories for both `/data` and the storage in that case.
  - **Pages lost their CSP after a reload** (found in the first browser test). The security-header middleware gave `304` responses the strict default `default-src 'none'`, and browsers copy a 304's headers onto the cached page, so from the second visit on every script, stylesheet and image was blocked. Inline file previews had the same problem (their CSP, and `X-Frame-Options: SAMEORIGIN` became `DENY`). Now the middleware leaves 304s alone, pages' 304s repeat the page's CSP (which repairs copies already stored with the wrong one), and file 304s repeat the file's type, disposition and policy. The revalidation tests check these headers.
  - **The file list's import map was refused by its own CSP.** The inline-script scanner that computes the CSP hashes did not skip HTML comments, and `index.html` has one that mentions `<script type="module">`, so the import map's hash was taken from the comment onwards. The browser then ignored the import map (modules still loaded, but without their `?v=` cache-busting). The scanner skips comments now. The integration test had used the same scanner to check its own output; it now extracts the scripts independently and requires the import map to be JSON. Found with headless Chromium 148 (Playwright, present in the user's `~/.cache`), which also showed v3 and v4 both playing `sample.mkv` (H.264, 4096×2160) when opened directly or clicked in the list.
  - (Earlier in M10, in 82a36ac: the updater retries running a just-written binary on `ETXTBSY`, which a concurrently forked process can briefly cause.)
- **Open:**
  - Full regression run on the Pi, desktop browsers and phones (iOS Safari, Android Chrome), together with the M9 Pi numbers.
  - The FAT/8.3 alias check on a real vfat mount (needs root here); a sub-path deployment behind a real Caddy/nginx.
  - At release: replace "Unreleased" in CHANGELOG's `## [4.0.0]` heading with the date, bump `Cargo.toml` from `4.0.0-dev`, then merge, tag and release (after the Linux-host testing; nothing is pushed until then).
- **Deviations:**
  - The old root `CHANGELOG.md` (v3 code-review notes) moved to `legacy/docs/CODE_REVIEW_CHANGELOG.md`; the new CHANGELOG starts at 4.0.0 in the format `release.yml` extracts.
  - Old `download.php` links get a redirect, which the plan did not list: v3 handed such links out, and they would otherwise be 404.
- **Design decisions:**
  - **Hyper's header timer also closes quiet keep-alive connections** after 30 s; there is no separate keep-alive setting. The 120 s idle limit applies while a request is in progress, and only when no byte moves, so long transfers are never cut.
  - **`import-v3-config` never guesses `storage_dir`.** Without `$STORAGE_ROOT` it prints the likely line instead of writing it: the file may have been copied away from its v3 folder.
  - **Docs are task-oriented** (what to type, what goes wrong), and every error text they quote is the program's exact text.

---

## Post-4.0 backlog ⏸
| Item | Req | Notes |
|---|---|---|
| Share links (token, expiry, password, drop-box upload) + management | SH-2, SH-3 | target v4.1 |
| Folder/selection ZIP download (streamed, store mode) | FM-10 | v4.1 |
| In-browser viewers (lightbox, player page) | ST-7 | v4.1 |
| Image thumbnails (`thumbnails` feature) | ST-8 | |
| Built-in TLS (`tls` feature, rustls) | NF-11 | |
| Copy, trash / restore | FM-8, FM-9 | |
| Moves between disks (copy, then delete) | FM-3 | answers `conflict` in 4.0, see M4 notes |
| `nanocloud doctor` | OP-5 | |

---

## Change log of this plan
- 2026-12-07 — Initial plan created after review of requirements/stack/structure.
- 2026-12-07 — M0 implemented.
- 2026-12-07 — M1 implemented: one migration per milestone; pending migrations applied in a single transaction.
- 2026-12-07 — M2 implemented: content-hash build ID; Live mode for debug builds.
- 2026-12-07 — M3 implemented: hashed session and setup tokens, rotation on login, hashed-script page CSP; Argon2 tuning on the Pi moved to M9.
- 2026-12-07 — M4 implemented: per-item batch results, streamed search with caps, hidden-items toggle pulled forward from M7; cross-disk moves deferred to the backlog.
- 2026-12-07 — M5 implemented: inline only for script-free types, sniffing for extensionless names, `private, no-cache`; the real-player seeking check stays open for the Linux-host test.
- 2026-12-07 — M6 implemented: in-place writes into a preallocated part file, fsync before a chunk counts, no-owner public sessions resumable by ID only; browser checks and the Pi exit criterion stay open for the Linux-host test.
- 2026-12-07 — M7 implemented: no-self-lockout rules plus last-admin guard, 403 for a wrong current password, server-synced preferences with a localStorage mirror that seeds new accounts, gated /admin and /account pages; the one-time reset link is deferred, and browser checks stay open for the Linux-host test.
- 2026-12-07 — M8 implemented: update check cached server-side and asked only from the Info dialog; CLI updater verifies, test-runs and backs up before an atomic swap with `nanocloud.old` kept; restore instructions instead of a restore command; asset naming fixed for M9; the Pi exit criterion waits for M9's releases.
- 2026-12-07 — M9 implemented: tag-driven release workflow with per-artifact smoke tests and a health-gated multi-arch image; scratch-only Dockerfile, hardened systemd unit, POSIX install.sh; `nanocloud health`; glibc allocator fix for Argon2's memory; host numbers recorded, Pi validation and the first real release run stay open.
- 2026-12-07 — M10 implemented up to the release: hyper accept loop with header and idle timeouts, `import-v3-config`, v3 download-link redirects, security review (private-folder alias fixed), all v4 docs, README and CHANGELOG; the device regression run, merge and tag stay open.
- 2026-12-07 — Cleanup: requirements.md and stack.md removed, no file refers to plan.md any more; `import-v3-config` dropped for a manual upgrade guide; the release workflow's Docker job removed (Docker Hub, manual build).
