# Architecture

This page is for people who want to change NanoCloud. It explains how the
parts fit together and why they are built the way they are. Each module's
own documentation (`//!` at the top of each file) has the details. The
full file map is in [PROJECT_STRUCTURE.md](PROJECT_STRUCTURE.md).

## The big picture

NanoCloud is one Rust program. It serves a web interface and a JSON API
over HTTP, keeps accounts and settings in an SQLite database, and stores
files as ordinary files in one folder.

```
browser ──HTTP──▶ server (hyper + axum)
                    │
                    ├─ middleware: security headers, CSRF check
                    │
                    ├─ web/   pages and assets, embedded in the binary
                    └─ api/   JSON handlers
                          │
                          ├─ auth/  perms   who is asking, what they may do
                          ├─ fs/            the storage folder: paths, listing, changes, search
                          ├─ upload/        resumable uploads
                          ├─ stream/        downloads: ranges, caching, rate limits
                          ├─ thumbs/        photo previews, made in a helper process
                          └─ update/        release check
                                │
                                ▼
                          db/  (SQLite)       fs::platform  (the OS)
```

Dependencies point downwards only. The HTTP handlers in `api/` hold no
logic: they extract the request, call a service module and turn the
result into a response. The service modules know nothing about HTTP,
except `stream/`, whose job is building response bodies.

Each concern has exactly one gatekeeper:

| Concern | Only here |
|---|---|
| Turning a client's path into a file-system path | `fs::resolver` |
| Deciding whether something is allowed | `perms` |
| Decoding pictures for thumbnails | the helper process (`thumbs`) |
| SQL | `db::*` |
| Who the client is (address, HTTPS), proxy headers | `net` |

A reviewer can check a rule in one place and know it holds everywhere.

## Source layout

| Path | What it holds |
|---|---|
| `src/main.rs` | Parses the command line and hands over to `cli`. |
| `src/lib.rs` | The module tree. The integration tests use the library directly. |
| `src/cli/` | One file per command: `serve`, `admin`, `user`, `migrate`, `backup`, `restore`, `health`, `update`, `doctor`, and the internal `thumbnail-worker`. |
| `src/bootstrap.rs` | Startup, shared by `serve` and the tests: data directory, config, storage, database and migrations, page templates, setup token. |
| `src/config.rs`, `src/data_dir.rs` | `config.toml`, environment, flags; the data directory layout. |
| `src/install_record.rs`, `src/cli/location.rs` | Which data directory a command uses: `--data`/`NANOCLOUD_DATA`, else the installers' record `install.env`, else `./data`. |
| `src/server/` | The accept loop (`conn.rs`: header and idle timeouts), background jobs, graceful shutdown. |
| `src/api/` | Routes and handlers. `api/admin/` is the admin console's API. |
| `src/web/` | The embedded frontend, page access rules, cache headers, CSP. |
| `src/auth/` | Passwords, sessions, cookies, the setup token, the login throttle, CSRF, account rules. |
| `src/perms.rs` | Permissions, read-only mode, hidden items. |
| `src/fs/` | Path validation, names, listing, changes, search, disk usage, permissions of new items (`modes`), the access scan behind `nanocloud doctor` (`access`), OS-specific calls. |
| `src/upload/` | Upload sessions, the chunk bitmap, writing bodies, putting finished files in place. |
| `src/stream/` | Ranges, conditional requests, content types, rate limits. |
| `src/thumbs/` | Thumbnails: the server's queue, and the helper process that decodes and resizes. |
| `src/update/` | GitHub releases, the update check, installing and rolling back. |
| `src/backup/` | Backup archives (the manifest, writing and checking the zip) and restoring them. |
| `src/db/` | The connection pool, migrations, backups, and one file per table. |
| `src/jobs.rs` | The janitor (periodic clean-up). |
| `migrations/` | The schema, one SQL file per change. Never edited once released. |
| `web/` | HTML, CSS and JavaScript modules (no build step, no framework). |
| `tests/` | Integration tests, one file per area. |
| `packaging/` | Dockerfile, compose file, systemd unit, installers and uninstallers, the CI smoke tests and binary checks, the release version helper, a Caddy example. |

## A request, step by step

1. **Accepting.** `server::conn` accepts the TCP connection and serves it
   with hyper. It closes connections whose request headers take more than
   30 seconds, and connections on which nothing moves for 120 seconds.
2. **Middleware.** Every response gets the security headers
   (`api::security`). Every request that changes something passes the
   CSRF check (`auth::csrf`).
3. **Routing.** `/api/v1/…` goes to `api/`, `/healthz` answers directly,
   and everything else goes to `web/`.
4. **Who is asking.** Handlers name what they need as an argument, an
   axum *extractor*:

   | Extractor | Gives | Fails with |
   |---|---|---|
   | `Principal` | an admin, a user, or the public visitor (if public access is on) | `401` |
   | `SignedIn` | a logged-in user and their session | `401` |
   | `Admin` | a logged-in administrator | `401` / `403` |
   | `Client` | the client's address and whether it uses HTTPS | – |

   The session cookie is looked up by its SHA-256 hash. The lookup also
   updates "last seen" at most once a minute, so most requests do not
   write to the database.
5. **May they?** The handler calls `perms::require(…, Perm::Rename)` and
   `visible_path(…)`. They apply the account's permissions, read-only mode
   and the hidden-items rule.
6. **Doing it.** File work is blocking, so it runs on Tokio's blocking
   pool (`spawn_blocking`) and never holds up other requests.
7. **Audit.** Every change is recorded in the audit log together with
   who made it.
8. **Errors.** Everything returns `AppError`, which becomes
   `{"error":{"code","message"}}` with a matching status. An internal error
   is logged in full and shown to the client only as "Internal server
   error".

## The database

SQLite in WAL mode, in `nanocloud.db` in the data directory. The tables,
and why each exists, are in [DATABASE.md](DATABASE.md).

- **One writer, a few readers** (`db::Db`). Writes queue up behind one
  connection in Rust instead of failing with `SQLITE_BUSY`. Reads use a
  pool of three read-only connections, which see a consistent snapshot
  and never wait for a write. `db.read(|conn| …)` and
  `db.write(|tx| …)` run the closure on the blocking pool, so a write is
  always one transaction.
- **Migrations** (`db::migrate`). They are compiled into the binary. The
  schema version is `PRAGMA user_version`. On start, NanoCloud:
  1. refuses a database newer than itself;
  2. checks that applied migrations were not edited (checksums);
  3. backs up the database if anything is pending;
  4. applies everything pending in one transaction.
  The unit tests in `db::migrate` apply the real migrations to an empty
  database and cover the backup, edited migrations, failures and the
  downgrade guard.
- **Automatic backups** (`db::backup`). These are `VACUUM INTO` snapshots
  in `backups/`, taken before migrations and updates. The newest
  `backups_to_keep` of each kind are kept.
- **Backups** (`backup`). `nanocloud backup` writes a `.zip` with a
  database snapshot, `config.toml` and `manifest.json` (versions, origin,
  directories, checksums). Opening one checks it against its manifest:
  only the listed files, at the listed sizes, and the checksums when
  unpacking. Entry names are fixed, so no name in an archive becomes a
  path.
- **Restore** (`backup::restore`). It works in two steps. `prepare` unpacks
  the backup into `restore/` in the data directory and checks it there:
  the database's integrity, its upgrade to the current schema, and the
  config. `apply` needs the data directory's lock (`nanocloud.lock`, held
  by `serve` while it runs). It records the restore in the restored
  audit log, ends its sessions, and backs up the current files to
  `backups/pre-restore-<time>.zip`. Then it renames the new files into
  place, on the same filesystem, and renames the old ones back if a step
  fails.
- **Restore from the API** (`api::admin::backup`, `server::Lifecycle`).
  The uploaded backup is written to `restore/` and prepared there, so
  every check runs before the server answers `202`. The prepared restore
  is handed to `Lifecycle`, which stops the server. `serve` then shuts its
  runtime down (every database connection closes), applies the restore
  holding the lock it already has, and starts again in the same process.
  No exit code or service manager is involved, so it works the same under
  systemd, in Docker and in a terminal.
- **Runtime settings** (`db::settings`). They are typed constants such as
  `settings::READ_ONLY`, each with a default. A setting that has never
  been changed is not stored.

## The storage folder

Files are plain files, so they can also be copied in over SMB or a USB
disk, and backed up with any tool.

- **`RelPath`** is a validated path: `/`-separated, no `..`, no empty
  segments, names that are valid on every system. It can be built only
  through `RelPath::parse`.
- **`Storage`** is the only code that turns a `RelPath` into a real path.
  - `existing()` resolves symbolic links and makes sure the result is
    still inside the storage and outside `.nanocloud`. A link that leads
    outside is reported as missing.
  - `entry()`, for creating, renaming, moving and deleting, resolves the
    parent folder but not the item itself, so acting on a link affects
    the link, not its target.
- **No overwriting.** Renames, moves and finished uploads use
  `fs::platform::rename_noreplace`. On Linux this is
  `renameat2(RENAME_NOREPLACE)` and on macOS `renamex_np(RENAME_EXCL)`:
  the check and the rename are one step, so two requests at once cannot
  overwrite each other. On other systems, and on file systems without
  that call, a file is hard-linked to its new name and then unlinked
  from the old one, which is just as safe. A folder is checked first and
  then renamed, which leaves a tiny race.
- **`.nanocloud/`** inside the storage holds unfinished uploads. Keeping
  them on the same disk as their destination means finishing an upload
  is a rename, not a copy. The API cannot reach this folder.

## Uploads

The design goals: resume from any device, never hold a file in memory,
never overwrite, and fail early.

1. **Open.** `POST /uploads` checks everything that could fail later
   (permission, name, limit, free space). It then creates
   `.nanocloud/uploads/<id>.part` at the file's full size, so the disk
   space is reserved. It also creates a row in `uploads` with a bitmap of
   the chunks received. If the same account already has a session for
   the same file and place, that session is resumed instead.
2. **Chunks.** Each `PUT` streams its body through a 64 KiB buffer
   straight to the chunk's position in the `.part` file (`upload::writer`).
   The length must be exact, and a CRC32C is checked when the client sends
   one. The data is synced to disk before the chunk is marked as
   received. Chunks may arrive in any order and in parallel. A per-session
   lock lets chunks write side by side, but makes "complete" wait until
   they are done.
3. **Complete** (`upload::finish`). The `.part` file is synced and gets
   the client's modification time. It is then renamed into place without
   overwriting, and the folder is synced, so the file survives a power
   cut.
4. **Clean-up.** The janitor removes sessions that have been idle longer
   than the setting allows, together with their `.part` files. It also
   removes `.part` files that have no session.

Files up to 8 MiB skip the session and arrive in one request.

On the browser side, `web/assets/js/upload/chunked.js` sends three files
at a time, with several chunks of each in parallel. It retries failed
chunks, and resumes using the `received` list from the server.

## Downloads

`stream::respond` serves a file:

- **Ranges.** One byte range per request (`stream::range`). Requests for
  several ranges get the whole file.
- **Caching.** `ETag` (from size and modification time) and
  `Last-Modified`, with `If-None-Match`, `If-Modified-Since` and
  `If-Range` (`stream::conditional`).
- **Content types** (`stream::mime`). The type comes from the name, or
  from the first bytes when the name does not tell. Only types that cannot
  run script are shown in the browser, under a CSP that forbids scripts.
  Everything else is a download. Names are encoded per RFC 8187.
- **Rate limits** (`stream::ratelimit`). Two token buckets: one shared by
  all downloads and one per download. A chunk that overdraws a bucket
  waits.

## Thumbnails

`GET /files/thumbnail` (`thumbs`) makes small previews of photos for the
grid view. The goals: cost nothing until someone looks, stay out of the
way of the server's real work, and survive broken or hostile files.

- **A helper process.** Pictures are decoded in a second process: the same
  binary, run as `nanocloud thumbnail-worker` (an internal command, left
  out of the help; on Linux `top` shows it as `nanocloud-thumb`). Release
  builds abort on a panic, and a bad file can make a decoder loop or run
  out of memory; a process can be killed and started again. It runs at the
  lowest CPU priority: nice 19, which it sets itself, or on Windows the
  idle class, which the server starts it in. It starts with the first
  request and ends after 5 quiet minutes, which gives its memory back.
- **Bytes over pipes.** The server reads the file and sends its content to
  the helper, which answers with the thumbnail (`thumbs::protocol`). The
  helper gets no paths and opens no files, so every path and permission
  check stays in the server. After an update, the helper's hello shows
  that the program file holds another release, and thumbnails wait for a
  restart. On Linux the running program is started (`/proc/self/exe`), so
  this does not happen there.
- **One at a time, newest first.** A bounded queue (64) serves the latest
  request first: after scrolling, that is what is on screen. Requests for
  the same file share one job, and a job nobody waits for any more is
  skipped.
- **Failures.** A file that could not be made into a thumbnail is
  remembered (the last 512) and not tried again until it changes or
  NanoCloud restarts. A picture may cost 30 seconds of CPU time, then the
  helper ends itself. If the helper crashes or cannot start five times
  within 10 minutes, thumbnails pause for 10 minutes.
- **No server cache.** Nothing is written to disk. The URL carries the
  file's size and modification time, so the browser may keep each answer
  for good, and a changed file gets a new URL.
- **Less work for JPEG.** The decoder rebuilds the picture at 1/2, 1/4 or
  1/8 of its size straight from the compressed data. A progressive JPEG
  still takes memory for every pixel, so it is held to 32 megapixels, like
  PNG, GIF and WebP.
- **In the browser** (`ui/thumbnails.js`), a tile asks only after 150 ms
  on screen, and at most two requests run at once: over HTTP/1.1 a browser
  opens only six connections to a server, and waiting thumbnails must not
  use them up.

## Authentication

- **Passwords:** Argon2id (`auth::password`). At most two hashes run at
  once, on the blocking pool. Unknown usernames are checked against a
  dummy hash, so they take as long as real ones.
- **Sessions:** 256-bit random tokens, sent as the `nc_session` cookie and
  stored only as SHA-256 hashes. Logging in replaces any earlier session
  of that browser.
- **Throttle** (`auth::throttle`): failure counters in memory, per client,
  per client and username, per username, and apart from those for signed-in
  users giving their password again. An attempt is counted before the
  password is checked, so parallel guesses cannot get around the limit.
- **Setup:** while no administrator exists, a random setup token is kept
  (hashed) in the settings and printed in the log. `/setup` needs it.

## The frontend

Plain HTML, CSS and JavaScript modules, without a framework or a build
step. `web/` is compiled into the release binary (`rust-embed`). Debug
builds read it from disk, so a change to JS or CSS needs no rebuild.

- **Cache busting** (`web::render`). The *build ID* is a hash of every
  embedded file. Pages refer to assets as `…?v=<build>`, which is cached
  for a year. Pages themselves are always revalidated. ES modules import
  each other by plain relative URLs. Each page gets an *import map* that
  adds `?v=` to every module, so a new release is picked up on the next
  page load.
- **CSP.** Scripts may come only from NanoCloud. The few inline scripts
  (the import map, the theme snippet) are allowed by their hash.
- **Access.** `web::mod` decides per page whether to show it or redirect
  (to `setup`, `login` or the file list). All URLs and redirects are
  relative, so NanoCloud works under a sub-path behind a proxy.
- **Modules.** `main.js` starts the file manager and wires the modules
  together. `api.js` makes every API call. `state.js` holds the current
  folder, the list as shown and the visitor with their permissions.
  `nav.js` keeps the folder (and the open file) in the URL fragment, so
  Back and bookmarks work. `prefs.js` keeps the display preferences, and
  `fileTypes.js` is the one extension table. `uploader.js` and
  `upload/chunked.js` send uploads.
- **`ui/`** is the file manager's interface. `list.js` draws the folder;
  `selection.js`, `filterSort.js` and `contextMenu.js` act on it;
  `itemActions.js` carries out the file actions and checks they are
  allowed. `thumbnails.js` loads the grid's photo previews.
  `inputHandlers.js` is the only keyboard dispatcher: an
  overlay such as the viewer takes the keyboard by pushing a key layer.
  Questions are asked in page dialogs (`dialog.js`, built on `modal.js`),
  never with `window.confirm` or `prompt`, which iOS Safari does not
  always show. `viewport.js` publishes the visible part of the window, so
  modals stay above an on-screen keyboard. `ui/nav.js` (the header menu)
  and `ui/theme.js` also serve the other pages.
- **`pages/`** holds the login, setup, account and admin pages. The
  account page and the admin console share `console.js` for the page
  frame, the DOM helper and the sessions table.
- **Viewer** (`ui/viewer/`). Photos, video, audio and text open in an
  overlay over the list, read from the same `files/content` endpoint as a
  download, so it needs nothing from the server. `fileTypes.js` says
  which files it shows and how. Only `launcher.js` loads with the page;
  the overlay and each renderer (image, media, text) are fetched the first
  time they are needed. The overlay has a history entry (`#/folder?view=`),
  so Back closes it. Its actions are the list's own (`itemActions.js`),
  with the same permission checks, and it follows the list as files are
  renamed, moved or deleted. Nothing is rendered as HTML: images go
  through `<img>` (no script runs from an SVG) and text through
  text nodes.

## Background work and shutdown

- **The janitor** (`jobs.rs`) cleans up in *passes*, each running every job
  once: expired sessions, stale uploads and orphaned temporary files, old
  audit entries, and `PRAGMA optimize`. The first pass is a minute after
  startup. Later ones are `upload_stale_hours` apart, at most a day, so with
  the default of 24 hours it wakes once a day. Saving that setting makes it
  plan again, which can only bring the next pass closer. A failing job is
  logged and tried again at the next pass.
- **Login throttle counters** need no timer: recovered ones are dropped
  whenever a login attempt is admitted.
- **Shutdown** on Ctrl-C or SIGTERM, or for a restore from the API:
  1. stop accepting connections, answer the waiting thumbnail requests
     and stop the helper;
  2. give running requests 8 seconds;
  3. stop the janitor;
  4. checkpoint the WAL, so the database is a single file again.

## Updating

`nanocloud update` (`update::install`) proceeds as follows:

1. find the release asset for this platform;
2. download it and check it against `SHA256SUMS`;
3. unpack it next to the running binary;
4. run it once (`--version`);
5. back up the database;
6. swap the binaries: the old one is kept as `nanocloud.old` for
   `--rollback`, and the new one moves in with a single rename.

The server's Info dialog uses `update::check`, which caches GitHub's
answer for an hour.

## Testing

- **Unit tests** sit next to the code (`#[cfg(test)]`).
- **Integration tests** in `tests/` start the whole application in the
  test process (`tests/common::TestApp`, with a temporary data directory)
  and send it real HTTP requests. `tests/cli.rs` and `tests/update.rs` run
  the built binary as a separate process. Updates are tested against a
  local stand-in for GitHub.
- **CI** (`.github/workflows/ci.yml`) runs on pull requests only; `main`
  accepts changes only through a pull request that passed it. It checks
  that `Cargo.lock` matches `Cargo.toml`, runs `cargo fmt`, `clippy -D
  warnings` and the tests on Linux (x64 and ARM) and Windows, then
  `cargo deny` and the packaging checks. It also builds a debug flavour of
  every released platform, all cross-compiled on Linux, and smoke-tests it
  (`packaging/smoke-test.sh`; Windows on an ARM64 runner, x64 through
  emulation). No Mac runs in CI: `packaging/check-binary.py` checks the
  macOS binary's architecture, minimum macOS version, code signature and
  libraries instead, and the Windows binaries' DLLs. It also builds and
  runs the container image (`packaging/smoke-test-docker.sh`).
- **Releases** (`.github/workflows/release.yml`) run when a `v*` tag is
  pushed. They check that the tag matches `Cargo.toml` and is on `main`,
  then build the release flavour with the same `build.yml` the pull
  requests use, test the image, publish the GitHub release and push the
  image. They do not run the tests again. `packaging/set-version.sh
  <version>` bumps `Cargo.toml` and `Cargo.lock` and prints the commit,
  tag and push steps.

Before a change is done:

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
cargo deny check
```

## Adding things

- **An API endpoint.** Add a handler in `src/api/`, using the extractors
  above, and a route in `api::router`. Put the logic in a service module,
  and add an integration test in `tests/`.
- **A runtime setting.** Add a constant in `db::settings`, a field in
  `api::admin::settings` (`Settings` and `Patch`), and a control in
  `web/assets/js/pages/admin/settings.js`.
- **A schema change.** Add a new file `migrations/NNNN_name.sql` and an
  entry in `db::migrate::MIGRATIONS`. Never edit a released migration.
- **A command.** Add a file in `src/cli/` and a variant in
  `cli::Command`.
