# NanoCloud — Project Structure

Principles:
- **One crate, one binary.** A modular monolith: `src/lib.rs` holds all modules (so integration tests can drive the app in-process), and `src/main.rs` is a thin CLI entry point. No cargo workspace until something actually needs to be reused separately.
- **Layering** (dependencies point downward only):
  `api` (HTTP handlers) → `auth` / `perms` / `fs` / `upload` / `stream` / `thumbs` / `update` (services) → `db` + `fs::platform` (I/O).
  Handlers hold no business logic, and services know nothing about HTTP (except `stream`, which builds HTTP bodies by nature).
- **One gatekeeper per concern:** only `fs::resolver` turns user input into storage paths, only `perms` decides what's allowed, and only `db::*` contains SQL.

---

## 1. Repository layout

```
nanocloud/
├── Cargo.toml                    # package "nanocloud"
├── build.rs                      # passes the target triple to the code (release platform names)
├── Cargo.lock                    # committed (binary crate)
├── rust-toolchain.toml           # pinned stable toolchain
├── deny.toml                     # cargo-deny: licences & advisories
│
├── migrations/                   # embedded via include_str!, IMMUTABLE once released
│   ├── 0001_init.sql             # users, sessions, user_prefs, settings, audit_log
│   └── 0002_uploads.sql          # upload sessions and the received-chunk bitmap
│
├── src/
│   ├── main.rs                   # parse CLI → dispatch to cli::*
│   ├── lib.rs                    # module tree, pub fn build_app(state) -> Router (used by tests)
│   ├── version.rs                # VERSION, TARGET → release platform name, install type detection
│   ├── config.rs                 # Config struct; defaults < config.toml < env NANOCLOUD_* < CLI
│   ├── config_template.toml      # commented config.toml written on first run
│   ├── data_dir.rs               # create/check data, storage, uploads, backups dirs; nanocloud.lock
│   ├── install_record.rs         # read the installers' install.env (user, then system)
│   ├── bootstrap.rs              # startup sequence shared by `serve` and tests:
│   │                             #   data dir → config → storage → DB open + migrate → AppState
│   ├── clock.rs                  # unix-seconds timestamps and their formatting
│   ├── hash.rs                   # SHA-256 + hex helpers (checksums, build ID, tokens)
│   ├── net.rs                    # Client { ip, https }: peer address + trusted-proxy headers
│   ├── error.rs                  # AppError (thiserror) + IntoResponse → JSON {error:{code,message}}
│   ├── state.rs                  # AppState { config, db, storage, web, throttle, downloads, uploads,
│   │                             #   setup, updates, started_at, lifecycle }
│   ├── server/
│   │   ├── mod.rs                # tower layers, janitor, graceful shutdown (drain timeout, WAL checkpoint)
│   │   ├── lifecycle.rs          # Lifecycle: the stop signal, and a restore waiting for the restart
│   │   └── conn.rs               # hyper accept loop: 30 s header timeout (also ends idle keep-alive),
│   │                             #   120 s idle timeout while a request is in progress
│   ├── jobs.rs                   # janitor: expired sessions, stale uploads, old audit
│   │                             #   entries, PRAGMA optimize; one pass at most daily
│   │
│   ├── cli/
│   │   ├── mod.rs                # clap definitions (Cli, Command enum, `--update` alias)
│   │   ├── location.rs           # which data directory a command uses: --data / NANOCLOUD_DATA, install.env, ./data
│   │   ├── serve.rs              # lock → [bootstrap → bind → banner → server::run → apply a restore]…
│   │   ├── admin.rs              # admin reset-password | create | setup-token
│   │   ├── user.rs               # user list
│   │   ├── migrate.rs            # migrate --status | --dry-run
│   │   ├── backup.rs             # backup [file]
│   │   ├── restore.rs            # restore <file> [--check] [--keep-config] [--yes]
│   │   ├── prompt.rs             # yes/no questions, aligned summaries
│   │   ├── health.rs             # `nanocloud health`: GET /healthz on loopback (optional Docker health check)
│   │   ├── doctor.rs             # `nanocloud doctor`: process identity, storage owner/mode/ACL, items it cannot change
│   │   ├── thumbnail_worker.rs   # internal: the helper process that `serve` starts
│   │   └── update.rs             # `nanocloud update`: guided flow, --check/--yes/--version/--rollback, exit codes
│   │
│   ├── db/
│   │   ├── mod.rs                # Db { writer: Mutex<Connection>, readers: pool }, pragmas,
│   │   │                         #   async helpers: db.read(|c| ...), db.write(|tx| ...)
│   │   ├── migrate.rs            # MIGRATIONS table, runner, checksum verify, pre-backup, downgrade guard
│   │   ├── backup.rs             # VACUUM INTO snapshots, pre-migration backups + pruning, restore SQL
│   │   ├── users.rs              # CRUD, permission flags, password hash
│   │   ├── sessions.rs           # create/touch/revoke by token hash
│   │   ├── settings.rs           # typed get/set of runtime settings (public access, flags, limits…)
│   │   ├── prefs.rs              # per-user preferences JSON
│   │   ├── uploads.rs            # upload sessions + received-chunk bitmap
│   │   └── audit.rs              # audit log insert/query/prune
│   │
│   ├── auth/
│   │   ├── mod.rs                # username rules
│   │   ├── password.rs           # argon2id hash/verify, tuned params
│   │   ├── token.rs              # random tokens, sha256-at-rest helpers
│   │   ├── session.rs            # cookie build/parse, Secure=auto (HTTPS via a trusted proxy)
│   │   ├── principal.rs          # Principal { Admin(User) | User(User) | Public(perms) } + Axum
│   │   │                         #   extractors (Principal, CurrentSession, SignedIn, Admin)
│   │   ├── accounts.rs           # admin account changes: no self-lockout, an enabled admin remains, audited
│   │   ├── csrf.rs               # Origin / Sec-Fetch-Site check middleware
│   │   ├── throttle.rs           # password attempt limits (per client, per username)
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
│   │   ├── modes.rs              # new_file_mode / new_dir_mode: "system" or an exact mode, setgid kept
│   │   ├── access.rs             # scan: items the process cannot list, write in or read (doctor, start-up)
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
│   ├── thumbs/
│   │   ├── mod.rs                # size, quality and time limits, the URL revision
│   │   ├── thumbnailer.rs        # the server's side: queue → one helper; failures, pause, idle exit
│   │   ├── queue.rs              # newest-first bounded queue, shared jobs; files not to try again
│   │   ├── helper.rs             # start, feed and stop the helper process
│   │   ├── protocol.rs           # the messages between server and helper
│   │   ├── worker.rs             # the helper process: lowest priority, CPU-time watchdog
│   │   └── render.rs             # decode (JPEG at reduced size) → central square → upright → JPEG/PNG
│   │
│   ├── update/
│   │   ├── mod.rs                # UpdateError, Docker update instructions
│   │   ├── release.rs            # release JSON, asset per platform, semver choice of the newest
│   │   ├── github.rs             # release API + downloads over HTTPS (ureq, rustls/ring), rate-limit errors
│   │   ├── check.rs              # the server's cached check (1 h; failures 5 min) for the Info dialog
│   │   └── install.rs            # SHA256SUMS, unpack, stage + test-run, swap with nanocloud.old, rollback
│   │
│   ├── backup/
│   │   ├── mod.rs                # BackupError, create (snapshot + config.toml → zip)
│   │   ├── manifest.rs           # manifest.json: format, versions, origin, directories, checksums
│   │   ├── archive.rs            # zip writer; reader that checks entries against the manifest
│   │   └── restore.rs            # prepare (unpack, check, upgrade a copy) → apply (back up, move in, undo)
│   │
│   ├── web/
│   │   ├── mod.rs                # rust-embed `web/`, asset handler, cache headers, pages
│   │   │                         #   (/, /login, /setup, /account, /admin) with access redirects and per-page CSP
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
│       ├── files.rs              # GET|HEAD /files/content?path=… (download/stream), /files/thumbnail
│       ├── uploads.rs            # /uploads…
│       ├── admin/
│       │   ├── mod.rs            # /admin/* routes (Admin extractor on every handler)
│       │   ├── users.rs          # users CRUD, role, disable, permissions, password reset, sign out
│       │   ├── sessions.rs       # every active session, revoke
│       │   ├── settings.rs       # runtime settings view + validated PATCH
│       │   ├── overview.rs       # GET /admin/overview (stats), GET /admin/audit (paged)
│       │   └── backup.rs         # GET /admin/backup (download), POST /admin/restore[/check] (raw body)
│
├── web/                          # frontend — vanilla HTML/CSS/ES modules, embedded at build time
│   ├── index.html                # file manager (template: {{BUILD}}, {{IMPORTMAP}})
│   ├── login.html                # sign-in form
│   ├── setup.html                # first-run setup (needs the token printed on the console)
│   ├── admin.html                # admin console (admins only, gated in src/web/mod.rs)
│   ├── account.html              # own password and sessions (signed-in users)
│   └── assets/
│       ├── css/                  # every page: variables + base + components (+ utilities)
│       │   ├── variables.css     # design tokens: palette, light and dark theme, spacing, type, z-index
│       │   ├── base.css          # reset and element defaults
│       │   ├── components.css    # buttons, header nav, list and grid, modals, forms, upload panel,
│       │   │                     #   toasts, search, context menu
│       │   ├── utilities.css     # .hidden, text alignment, animations, reduced motion
│       │   ├── layout.css        # file manager: container, main area, selection bar
│       │   ├── viewer.css        # file manager: the viewer overlay
│       │   ├── responsive.css    # file manager: every breakpoint, the viewer's included
│       │   ├── auth.css          # login and setup: the centred card
│       │   └── console.css       # admin console and account page: tabs, cards, forms, tables
│       ├── images/
│       │   ├── icons.svg         # Lucide icon sprite (`<use href="…#i-name">`)
│       │   ├── logo.png
│       │   └── favicon.ico
│       └── js/
│           ├── main.js           # entry point of the file manager: wires the modules, loads visitor and folder
│           ├── constants.js      # API base, upload and timing limits, keyboard shortcuts
│           ├── state.js          # current folder, its names, the list as shown, refreshes, the visitor
│           │                     #   and their permissions, optional features
│           ├── api.js            # every /api/v1 call, ApiError, streamed search, ranged text reads
│           ├── nav.js            # deep links `#/a/b` (`?view=` for the viewer), history entries for the back button
│           ├── fileTypes.js      # file types: list icon, and how the viewer shows each
│           ├── prefs.js          # server-synced prefs ↔ localStorage mirror
│           ├── utils.js          # pure helpers: sizes, dates, paths, names, dropped files
│           ├── banners.js        # stale-build reload banner
│           ├── updateChecker.js  # Info dialog: running version; update status for admins
│           ├── uploader.js       # orchestrator: validation, panel, 3 files at a time
│           ├── upload/
│           │   └── chunked.js    # UploadTask: whole or chunked, parallel chunks, resume, retry, pause/cancel
│           ├── ui/               # file manager UI (nav.js and theme.js serve every page)
│           │   ├── list.js       # grid and list rendering, clicks, breadcrumbs, storage meter, empty state
│           │   ├── selection.js  # selected items, Shift range selection, selection bar
│           │   ├── itemActions.js # open, download, share, rename, move, delete: permission checks and
│           │   │                 #   outcomes, shared by the list and the viewer
│           │   ├── filterSort.js # sort, quick filter of the folder, deep search streamed from the server
│           │   ├── contextMenu.js # the item menu (right click, long press, the viewer's ⋯ menu)
│           │   ├── inputHandlers.js # the one keyboard dispatcher, key layers for overlays, long press
│           │   ├── modal.js      # open and close every .modal, focus save and restore
│           │   ├── dialog.js     # in-page confirm and prompt, in place of the browser's
│           │   ├── viewport.js   # the visible viewport as CSS variables, so modals clear the keyboard
│           │   ├── busy.js       # busy buttons, rows being changed
│           │   ├── progress.js   # upload panel and button, one row per file
│           │   ├── toast.js      # toasts, "still working" notices
│           │   ├── fileIcons.js  # icon per file type (list and viewer)
│           │   ├── thumbnails.js # photo previews in the grid: dwell, newest first, two requests at most
│           │   ├── nav.js        # header nav: dropdowns on wide screens, ☰ panel on narrow ones
│           │   ├── theme.js      # light / dark / system preference → data-theme
│           │   └── viewer/
│           │       ├── launcher.js   # loads with the page: which files open, loads the rest on first use
│           │       ├── viewer.js     # the overlay: gallery, history entry, keys, following list changes
│           │       ├── toolbar.js    # the bar: title, position, actions, ⋯ menu on narrow screens
│           │       ├── gestures.js   # swipe, tap, double tap
│           │       └── renderers/
│           │           ├── image.js  # <img>: fit or zoom with panning, preloads the neighbours
│           │           ├── media.js  # <video> and <audio>: no-picture notice, download stops on leave
│           │           ├── text.js   # plain text via textContent, read in pieces (up to 8 MiB), wrap toggle
│           │           └── fallback.js # "can't be shown": Download and Open in new tab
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
│                   ├── settings.js   # public access, read-only, limits, retention, update check, thumbnails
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
│   ├── admin.rs                  # admin-only routes, last-admin guard, accounts, settings, sessions, audit, backup/restore
│   ├── me.rs                     # preferences (incl. restart), password change, own sessions
│   ├── update.rs                 # /info/update states and cache; `nanocloud update` end to end on a binary copy
│   ├── cli.rs                    # admin/user/health/doctor/backup/restore commands run as a process against a live server
│   ├── fs.rs                     # list, hidden items, bad paths, symlinks, ops, audit, permission matrix, search
│   ├── uploads.rs                # chunked and whole-file uploads, resume, limits, new item modes
│   ├── streaming.rs              # ranges, 304/If-Range, types and disposition, access, rate limit
│   ├── thumbnails.rs             # the helper process, the queue, the endpoint and its setting
│   └── fixtures/thumbnails/      # small pictures of every supported kind, and broken ones
│
├── packaging/
│   ├── Dockerfile                # FROM scratch + musl binary, user 10001, VOLUME /data
│   ├── docker-compose.yml        # host directories, user 1000:1000, host networking
│   ├── nanocloud.service         # hardened systemd unit (StateDirectory=/var/lib/nanocloud)
│   ├── DOCKERHUB.md              # Docker Hub description
│   ├── install.sh / install.ps1  # installers: download, SHA256SUMS, version check, service setup
│   ├── uninstall.sh / uninstall.ps1
│   ├── smoke-test.sh             # CI check of a binary: --version, serve, health, setup link
│   ├── smoke-test-docker.sh      # CI check of the container image: version, user, health, port, clean stop
│   ├── check-binary.py           # CI check of binaries CI can't trust a run for: macOS signature, Windows DLLs
│   ├── set-version.sh            # release helper: bumps Cargo.toml/Cargo.lock, prints the tag steps
│   └── Caddyfile.example         # HTTPS reverse proxy in 3 lines
│
├── docs/                         # user and contributor documentation (this file included)
│   └── images/                   # README screenshots (not embedded in the binary)
├── .github/workflows/
│   ├── ci.yml                    # on pull requests: lockfile, fmt, clippy, tests, cargo-deny, packaging lint,
│   │                             #   debug build + smoke test of all platforms, Docker image test
│   ├── build.yml                 # reusable: build, package and smoke-test all platforms (debug or release)
│   ├── docker-test.yml           # reusable: build and run the container image, push nothing
│   ├── release.yml               # on tag v*: tag check, release build, image test, GitHub release
│   └── docker.yml                # pushes the image to Docker Hub from a published release
│
└── README.md · LICENSE
```

---

## 2. Runtime data directory

```
data/                             # --data DIR | NANOCLOUD_DATA | install.env DATA_DIR | ./data (Docker: /data)
├── config.toml                   # optional; generated with commented defaults on first run
├── nanocloud.db (+ -wal, -shm)
├── nanocloud.lock                # locked by `serve` while it runs; `restore` takes it too
├── backups/                      # pre-migration / pre-update DB snapshots, pre-restore archives (last N each),
│                                 #   and `nanocloud backup` archives (never pruned)
├── restore/                      # only during a restore: work-<pid>-<n>/ with the unpacked backup
├── storage/                      # default storage_dir — THE shared space
│   └── .nanocloud/uploads/       # in-progress upload files <id>.part (always inside storage_dir)
```

---

## 3. Data model (sketch)

Each change to the schema is a new, immutable migration in `migrations/` (`0001_init`, `0002_uploads`). `schema_migrations` is created by the migrator itself.

| Table | Key columns | Notes |
|---|---|---|
| `schema_migrations` | `version` PK, `name`, `checksum`, `applied_at` | migrator bookkeeping (+ `PRAGMA user_version`) |
| `users` | `id` PK, `username` UNIQUE COLLATE NOCASE, `password_hash`, `role` (`admin`/`user`), `disabled`, `perm_upload`, `perm_rename`, `perm_move`, `perm_delete`, `created_at`, `updated_at`, `last_login_at`, `password_changed_at` | |
| `sessions` | `token_hash` PK, `user_id` FK→users ON DELETE CASCADE, `created_at`, `last_seen_at`, `expires_at`, `ip`, `user_agent` | only `sha256(token)` stored |
| `user_prefs` | `user_id` PK FK, `prefs` JSON, `updated_at` | theme, view, sort, show_hidden |
| `settings` | `key` PK, `value` JSON | `public_enabled`, `public_perms`, `default_user_perms`, `read_only`, limits, `update_check`, `thumbnails`, hashed `setup_token` |
| `uploads` | `id` PK (128 random bits, hex), `owner_user_id` NULL (public), `dir`, `name`, `create_folders`, `size`, `mtime`, `fingerprint`, `chunk_size`, `total_chunks`, `received` BLOB, `created_at`, `updated_at` | resume index on `(owner_user_id, dir, name, fingerprint)`; `updated_at` index for expiry. Public sessions are found by ID only |
| `audit_log` | `id` PK, `ts`, `actor_user_id` NULL, `ip`, `action`, `target`, `detail` JSON | pruned by janitor |

Timestamps are unix seconds (INTEGER). Paths are stored relative to the storage root with `/` separators on every OS.

---

## 4. HTTP surface (overview — details in [API.md](API.md))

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
| `/api/v1/files/thumbnail` | principal | small previews of photos |
| `/api/v1/uploads/*` | principal + `upload` | chunked & single uploads |
| `/api/v1/admin/*` | admin | users, sessions, settings, overview, audit, backup, restore |

Conventions: JSON in and out; errors are `{ "error": { "code": "permission_denied", "message": "…" } }` with matching HTTP status; paths are passed as `path=` query or body fields (`/`-separated, relative to the storage root).
