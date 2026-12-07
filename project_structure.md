# NanoCloud v4 — Project Structure

Status: **REVIEWED v2** — v3 code goes to `legacy/`, development on branch `v4_development`
Companion docs: `requirements.md` (what), `stack.md` (with what), `plan.md` (in what order — next).

Principles:
- **One crate, one binary.** A modular monolith: `src/lib.rs` holds all modules (so integration tests can drive the app in-process), and `src/main.rs` is a thin CLI entry point. No cargo workspace until something actually needs to be reused separately.
- **Layering** (dependencies point downward only):
  `api` (HTTP handlers) → `auth` / `perms` / `fs` / `upload` / `stream` / `update` (services) → `db` + `fs::platform` (I/O).
  Handlers hold no business logic, and services know nothing about HTTP (except `stream`, which builds HTTP bodies by nature).
- **One gatekeeper per concern:** only `fs::resolver` turns user input into storage paths, only `perms` decides what's allowed, and only `db::*` contains SQL.

---

## 1. Repository layout

```
nanocloud/
├── Cargo.toml                    # package "nanocloud", version 4.0.0, features: thumbnails, tls
├── build.rs                      # passes the target triple to the code (release platform names)
├── Cargo.lock                    # committed (binary crate)
├── rust-toolchain.toml           # pinned stable toolchain + targets
├── deny.toml                     # cargo-deny: licences & advisories
├── .cargo/config.toml            # target-specific flags (static musl, linker settings)
│
├── migrations/                   # embedded via include_str!, IMMUTABLE once released
│   ├── 0001_init.sql             # M1: users, sessions, user_prefs, settings, audit_log
│   └── 0002_uploads.sql          # M6 (one migration per milestone that changes the schema)
│
├── src/
│   ├── main.rs                   # parse CLI → dispatch to cli::*
│   ├── lib.rs                    # module tree, pub fn build_app(state) -> Router (used by tests)
│   ├── version.rs                # VERSION, TARGET → release platform name, install type detection
│   ├── config.rs                 # Config struct; defaults < config.toml < env NANOCLOUD_* < CLI
│   ├── config_template.toml      # commented config.toml written on first run
│   ├── data_dir.rs               # create/check data, storage, uploads, backups dirs
│   ├── bootstrap.rs              # startup sequence shared by `serve` and tests:
│   │                             #   data dir → config → storage → DB open + migrate → AppState
│   ├── clock.rs                  # unix-seconds timestamps and their formatting
│   ├── hash.rs                   # SHA-256 + hex helpers (checksums, build ID, tokens)
│   ├── net.rs                    # Client { ip, https }: peer address + trusted-proxy headers
│   ├── error.rs                  # AppError (thiserror) + IntoResponse → JSON {error:{code,message}}
│   ├── state.rs                  # AppState { cfg, db, disk_cache, throttle, assets, build_id }
│   ├── v3_config.rs              # reads a v3 config/local.php without running it (import-v3-config)
│   ├── server/
│   │   ├── mod.rs                # tower layers, janitor, graceful shutdown (drain timeout, WAL checkpoint)
│   │   └── conn.rs               # hyper accept loop: 30 s header timeout (also ends idle keep-alive),
│   │                             #   120 s idle timeout while a request is in progress
│   ├── jobs.rs                   # janitor: expired sessions, stale uploads, throttle GC, disk cache
│   │
│   ├── cli/
│   │   ├── mod.rs                # clap definitions (Cli, Command enum, `--update` alias)
│   │   ├── serve.rs              # bootstrap → setup token → bind → startup banner → server::run
│   │   ├── admin.rs              # admin reset-password | create | setup-token
│   │   ├── user.rs               # user list
│   │   ├── migrate.rs            # migrate --status | --dry-run
│   │   ├── backup.rs             # backup <file>
│   │   ├── health.rs             # `nanocloud health`: GET /healthz on loopback (Docker HEALTHCHECK)
│   │   ├── import_v3.rs          # `nanocloud import-v3-config <local.php>` [--dry-run]: settings into
│   │   │                         #   the DB, $STORAGE_ROOT into config.toml (mode and owner kept)
│   │   └── update.rs             # `nanocloud update`: guided flow, --check/--yes/--version/--rollback, exit codes
│   │
│   ├── db/
│   │   ├── mod.rs                # Db { writer: Mutex<Connection>, readers: pool }, pragmas,
│   │   │                         #   async helpers: db.read(|c| ...), db.write(|tx| ...)
│   │   ├── migrate.rs            # MIGRATIONS table, runner, checksum verify, pre-backup, downgrade guard
│   │   ├── backup.rs             # VACUUM INTO snapshots, pre-migration backups + pruning
│   │   ├── users.rs              # CRUD, permission flags, password hash
│   │   ├── sessions.rs           # create/touch/revoke by token hash
│   │   ├── settings.rs           # typed get/set of runtime settings (public access, flags, limits…)
│   │   ├── prefs.rs              # per-user preferences JSON
│   │   ├── uploads.rs            # upload sessions + received-chunk bitmap
│   │   ├── shares.rs             # share links (milestone "sharing")
│   │   └── audit.rs              # audit log insert/query/prune
│   │
│   ├── auth/
│   │   ├── mod.rs                # username rules
│   │   ├── password.rs           # argon2id hash/verify, tuned params
│   │   ├── token.rs              # random tokens, sha256-at-rest helpers
│   │   ├── session.rs            # cookie build/parse, Secure=auto (direct TLS / trusted proxy)
│   │   ├── principal.rs          # Principal { Admin(User) | User(User) | Public(perms) } + Axum
│   │   │                         #   extractors (Principal, CurrentSession, SignedIn, Admin)
│   │   ├── accounts.rs           # admin account changes: no self-lockout, an enabled admin remains, audited
│   │   ├── csrf.rs               # Origin / Sec-Fetch-Site check middleware
│   │   ├── throttle.rs           # login rate limiting (per IP, per username)
│   │   └── setup.rs              # first-run setup token lifecycle
│   │
│   ├── perms.rs                  # enum Perm {Upload, Rename, Move, Delete}; effective() applies read-only;
│   │                             #   require(&state, &Principal, Perm); hidden items for admins only
│   │
│   ├── fs/
│   │   ├── mod.rs
│   │   ├── resolver.rs           # RelPath (validated) → absolute path under storage root;
│   │   │                         #   rejects .., NUL, abs/UNC, reserved names, `.nanocloud`, symlink escape
│   │   ├── sanitize.rs           # filename/segment sanitisation (cross-platform reserved names)
│   │   ├── ops.rs                # list, mkdir, rename, move, delete (async, spawn_blocking where needed)
│   │   ├── search.rs             # walkdir-based search with caps, hits via callback → NDJSON stream
│   │   ├── disk.rs               # cached disk usage (total/free/used)
│   │   └── platform.rs           # rename_noreplace, preallocate, fsync_dir — per-OS with fallbacks
│   │
│   ├── upload/
│   │   ├── mod.rs                # Uploads (part-file dir, per-session fences, write slots), IDs, limits
│   │   ├── session.rs            # open/resume, status, write_chunk, complete, cancel, whole-file, janitor sweeps
│   │   ├── bitmap.rs             # compact received-chunk bitmap
│   │   ├── writer.rs             # stream body → positioned write, length / CRC32C validation, idle timeout
│   │   └── finish.rs             # destination checks, create folders, mtime + fsync + no-replace rename
│   │
│   ├── stream/
│   │   ├── mod.rs                # respond(Outgoing{file, name, download, …}, req headers) -> Response
│   │   ├── range.rs              # RFC 9110 single-range parser
│   │   ├── conditional.rs        # ETag, Last-Modified, If-None-Match/-Modified-Since/-Range
│   │   ├── mime.rs               # overrides + mime_guess + sniffing; inline/attachment policy, RFC 8187 names
│   │   └── ratelimit.rs          # token buckets (all downloads / each download), throttled body stream
│   │
│   ├── update/
│   │   ├── mod.rs                # UpdateError, Docker update instructions
│   │   ├── release.rs            # release JSON, asset per platform, semver choice of the newest
│   │   ├── github.rs             # release API + downloads over HTTPS (ureq, rustls/ring), rate-limit errors
│   │   ├── check.rs              # the server's cached check (1 h; failures 5 min) for the Info dialog
│   │   └── install.rs            # SHA256SUMS, unpack, stage + test-run, swap with nanocloud.old, rollback
│   │
│   ├── web/
│   │   ├── mod.rs                # rust-embed `web/`, asset handler, cache headers, pages
│   │   │                         #   (/, /login, /setup) with access redirects and per-page CSP
│   │   └── render.rs             # build ID, render HTML templates once: {{BUILD}} + import map
│   │
│   └── api/                      # HTTP layer — thin handlers, request/response DTOs (serde)
│       ├── mod.rs                # router(): mounts everything under /api/v1 + pages
│       ├── extract.rs            # Json<T> with JSON-shaped rejections, header helpers
│       ├── security.rs           # security headers on every response (nosniff, CSP, …)
│       ├── health.rs             # GET /healthz
│       ├── info.rs               # GET /info, GET /info/update
│       ├── setup.rs              # POST /setup (first admin; the page is in web/)
│       ├── auth.rs               # POST /auth/login, /auth/logout, GET /me
│       ├── me.rs                 # GET/PUT /me/preferences, POST /me/password, sessions
│       ├── fs.rs                 # GET /fs/list, POST /fs/mkdir|rename|move|delete, GET /fs/search
│       ├── files.rs              # GET|HEAD /files/content?path=… (download/stream)
│       ├── uploads.rs            # /uploads… (see stack.md §3.3)
│       ├── admin/
│       │   ├── mod.rs            # /admin/* routes (Admin extractor on every handler)
│       │   ├── users.rs          # users CRUD, role, disable, permissions, password reset, sign out
│       │   ├── sessions.rs       # every active session, revoke
│       │   ├── settings.rs       # runtime settings view + validated PATCH
│       │   └── overview.rs       # GET /admin/overview (stats), GET /admin/audit (paged)
│       └── shares.rs             # /shares…, /s/{token} (milestone "sharing")
│
├── web/                          # frontend — vanilla HTML/CSS/ES modules, embedded at build time
│   ├── index.html                # file manager (template: {{BUILD}}, {{IMPORTMAP}})
│   ├── login.html
│   ├── setup.html
│   ├── admin.html                # admin console (admins only, gated in src/web/mod.rs)
│   ├── account.html              # own password and sessions (signed-in users)
│   └── assets/
│       ├── css/                  # existing files moved here unchanged (+ auth.css, console.css)
│       ├── images/
│       └── js/
│           ├── main.js           # existing, adapted
│           ├── constants.js      # API base, chunk defaults
│           ├── state.js          # + session (principal, permissions), hidden-items choice
│           ├── api.js            # replaces nanocloudClient.js — every /api/v1 call, ApiError, streamed search
│           ├── nav.js            # deep links `#/a/b` (SH-1), history entries for the back button
│           ├── prefs.js          # server-synced prefs ↔ localStorage mirror
│           ├── banners.js        # stale-build reload banner
│           ├── updateChecker.js  # Info dialog: running version; update status for admins
│           ├── uploader.js       # orchestrator (existing file, adapted): validation, panel, 3 files at a time
│           ├── upload/
│           │   └── chunked.js    # UploadTask: whole or chunked, parallel chunks, resume, retry, pause/cancel
│           ├── ui/               # existing ui/*.js modules, adapted for permissions
│           └── pages/
│               ├── authForm.js   # shared helpers of the login and setup pages
│               ├── login.js
│               ├── setup.js
│               ├── console.js    # shared by admin + account: DOM builder, page frame, sessions table
│               ├── account.js    # password change, own sessions
│               ├── admin.js      # console shell: tabs selected by the URL hash
│               └── admin/
│                   ├── permissions.js # the four permission checkboxes
│                   ├── users.js      # add / rename / role / disable / permissions / reset / delete
│                   ├── settings.js   # public access, read-only, limits, retention, update check
│                   ├── overview.js   # stats and every active session
│                   └── audit.js      # audit log, filter by action, paging
│
├── tests/                        # integration tests (in-process via tower::ServiceExt + tempdir)
│   ├── common/mod.rs             # TestApp: temp data dir, seeded admin/user, http helpers
│   ├── common/release_server.rs  # loopback stand-in for the GitHub release API and downloads
│   ├── routing.rs                # healthz, 404s, JSON error shape
│   ├── startup.rs                # first start, restart, downgrade guard, config errors
│   ├── web.rs                    # page rendering, import map, cache headers, /info
│   ├── auth.rs                   # setup, login/logout, sessions, CSRF, throttle, headers, page gating
│   ├── admin.rs                  # admin-only routes, last-admin guard, accounts, settings, sessions, audit
│   ├── me.rs                     # preferences (incl. restart), password change, own sessions
│   ├── update.rs                 # /info/update states and cache; `nanocloud update` end to end on a binary copy
│   ├── cli.rs                    # admin/user/health commands run as a process against a live server
│   ├── fs.rs                     # list, hidden items, bad paths, symlinks, ops, audit, permission matrix, search
│   ├── uploads.rs
│   ├── streaming.rs              # ranges, 304/If-Range, types and disposition, access, rate limit
│   ├── migrations.rs             # empty → latest, and every released schema fixture → latest
│   └── fixtures/                 # schema snapshots per released version (added from v4.0.0 on)
│
├── packaging/
│   ├── Dockerfile                # FROM scratch + musl binary, user 10001, VOLUME /data, HEALTHCHECK
│   ├── docker-compose.yml        # named volume, optional host storage mount
│   ├── nanocloud.service         # hardened systemd unit (StateDirectory=/var/lib/nanocloud)
│   ├── install.sh                # POSIX installer: download, SHA256SUMS, version check, systemd setup
│   ├── smoke-test.sh             # CI check of a release binary: --version, serve, health, setup link
│   └── Caddyfile.example         # HTTPS reverse proxy in 3 lines
│
├── docs/                         # v4 docs: QUICK_START, CONFIGURATION, HTTPS, UPGRADING_FROM_V3,
│                                 #   TROUBLESHOOTING, SECURITY, API, ARCHITECTURE
│   └── images/                   # README screenshots (not embedded in the binary)
├── .github/workflows/
│   ├── ci.yml                    # fmt, clippy, test (linux/mac/windows), cargo-deny, packaging lint
│   └── release.yml               # on tag v*: version check, 7-target build + smoke test, image, release
│
├── legacy/                       # v3.4.0 PHP snapshot — reference only (§5)
├── requirements.md · stack.md · project_structure.md · plan.md
└── README.md · LICENSE · CHANGELOG.md   # CHANGELOG starts at 4.0.0; release.yml extracts its section
```

---

## 2. Runtime data directory

```
data/                             # --data DIR | NANOCLOUD_DATA | default ./data (Docker: /data)
├── config.toml                   # optional; generated with commented defaults on first run
├── nanocloud.db (+ -wal, -shm)
├── backups/                      # pre-migration / pre-update DB snapshots (last N)
├── storage/                      # default storage_dir — THE shared space
│   └── .nanocloud/uploads/       # in-progress upload files <id>.part (always inside storage_dir)
└── previews/                     # thumbnail cache (optional feature)
```

---

## 3. Data model (sketch)

Each milestone that needs new tables adds its own migration (`0001_init` in M1, `uploads` in M6, `shares` with the sharing milestone), so the upgrade path is exercised during development rather than only after release. `schema_migrations` is created by the migrator itself.

| Table | Key columns | Notes |
|---|---|---|
| `schema_migrations` | `version` PK, `name`, `checksum`, `applied_at` | migrator bookkeeping (+ `PRAGMA user_version`) |
| `users` | `id` PK, `username` UNIQUE COLLATE NOCASE, `password_hash`, `role` (`admin`/`user`), `disabled`, `perm_upload`, `perm_rename`, `perm_move`, `perm_delete`, `created_at`, `updated_at`, `last_login_at`, `password_changed_at` | |
| `sessions` | `token_hash` PK, `user_id` FK→users ON DELETE CASCADE, `created_at`, `last_seen_at`, `expires_at`, `ip`, `user_agent` | only `sha256(token)` stored |
| `user_prefs` | `user_id` PK FK, `prefs` JSON, `updated_at` | theme, view, sort, show_hidden |
| `settings` | `key` PK, `value` JSON | `public_enabled`, `public_perms`, `default_user_perms`, `read_only`, limits, `update_check`, hashed `setup_token` |
| `uploads` | `id` PK (128 random bits, hex), `owner_user_id` NULL (public), `dir`, `name`, `create_folders`, `size`, `mtime`, `fingerprint`, `chunk_size`, `total_chunks`, `received` BLOB, `created_at`, `updated_at` | resume index on `(owner_user_id, dir, name, fingerprint)`; `updated_at` index for expiry. Public sessions are found by ID only |
| `shares` | `token_hash` PK, `path`, `kind`, `created_by`, `expires_at`, `password_hash`, `allow_upload`, `created_at` | sharing milestone |
| `audit_log` | `id` PK, `ts`, `actor_user_id` NULL, `ip`, `action`, `target`, `detail` JSON | pruned by janitor |

Timestamps are unix seconds (INTEGER). Paths are stored relative to the storage root with `/` separators on every OS.

---

## 4. HTTP surface (overview — details go in `docs/API.md`)

| Path | Who | Purpose |
|---|---|---|
| `GET /`, `/login`, `/setup`, `/account`, `/admin` | per page | rendered HTML pages. Before setup everything redirects to `/setup` |
| `GET /assets/**?v=BUILD` | anyone | embedded static assets (immutable when `v` matches) |
| `GET /healthz` | anyone | liveness |
| `/api/v1/setup` | setup token | create first admin |
| `/api/v1/auth/*`, `/api/v1/me/*` | users | login, logout, current principal, prefs, password, sessions |
| `/api/v1/info`, `/api/v1/info/update` | principal / admin | capabilities, build ID, version, install type / on-demand update check |
| `/api/v1/fs/*` | principal + perms | list, search, mkdir, rename, move, delete |
| `/api/v1/files/content` | principal | download / stream (Range, conditional) |
| `/api/v1/uploads/*` | principal + `upload` | chunked & single uploads |
| `/api/v1/admin/*` | admin | users, sessions, settings, overview, audit |
| `/api/v1/shares/*`, `/s/{token}` | users / anyone with token | share links (S) |

Conventions: JSON in and out; errors are `{ "error": { "code": "permission_denied", "message": "…" } }` with matching HTTP status; paths are passed as `path=` query or body fields (`/`-separated, relative to the storage root).

---

## 5. What happens to the v3 (PHP) code (decided)

- Development branch: **`v4_development`** (already created from `main` @ `a6eff7f`, v3.4.0), merged to `main` at v4.0.0.
- All v3 files are moved with **`git mv` into `legacy/`**, keeping their v3 layout (`legacy/public/`, `legacy/src/`, `legacy/config/`, `legacy/docs/`, `legacy/index.php`, `.htaccess`, `lighttpd.conf`, `version.json`, …). Git history follows the moves.
- `legacy/` is a **read-only reference snapshot**: not built, not embedded, not served, and excluded from v4 CI. A `legacy/README.md` explains that it is v3.4.0 and how to run it.
- The v4 frontend starts as a **copy** of `legacy/public/assets/` → `web/assets/` (one commit that only copies, so later diffs show exactly what v4 changed). `public/index.php` becomes `web/index.html` (template).
- Root files kept and updated for v4: `README.md`, `LICENSE`, `.gitignore`, `.github/workflows/release.yml` (rewritten). The v3 `docs/` move to `legacy/docs/`, and new v4 docs are written in `docs/`. The v3 root `CHANGELOG.md` (code-review notes) moved to `legacy/docs/CODE_REVIEW_CHANGELOG.md`; a new `CHANGELOG.md` starts at 4.0.0.

Resulting top level:
```
nanocloud/
├── legacy/          # v3.4.0 PHP implementation (reference only)
├── migrations/  src/  web/  tests/  packaging/  docs/
├── Cargo.toml  Cargo.lock  rust-toolchain.toml  deny.toml
└── requirements.md  stack.md  project_structure.md  plan.md  README.md  CHANGELOG.md  LICENSE
```
