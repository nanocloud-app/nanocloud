# Database

NanoCloud keeps its own state in one SQLite file, `nanocloud.db`, in the
data directory. This page describes what is stored there and why.

The schema is defined in [`migrations/`](../migrations), and all SQL lives
in [`src/db/`](../src/db). If this page and those disagree, the code is
right.

## What is not in the database

**Your files and folders.** The storage folder is the only record of them.
There is no file table, so there is nothing to fall out of step with the
disk, and files added or removed by other programs show up as they are.

Also not in the database:

| Data | Where it is | Why |
|------|-------------|-----|
| Server configuration (ports, directories, ...) | `config.toml` | Needed before the database can be opened. |
| The bytes of unfinished uploads | `<storage>/.nanocloud/uploads/` | Large data belongs on the storage disk. The database only tracks progress. |
| Login throttling counters | Memory | Short-lived; a restart resets them. |
| Public visitors' UI preferences | Their browser | There is no account to attach them to. |

## Overview

| Table | One row per | Why it exists |
|-------|-------------|---------------|
| [`users`](#users) | account | Who may sign in and what they may change. |
| [`sessions`](#sessions) | signed-in device | Keeps people signed in, and lets a sign-in be revoked. |
| [`user_prefs`](#user_prefs) | user | The interface looks the same on every device. |
| [`settings`](#settings) | changed setting | What an admin can change while the server runs. |
| [`audit_log`](#audit_log) | event | Answers "who did what, and when?". |
| [`uploads`](#uploads) | upload in progress | Uploads can be resumed. |
| [`schema_migrations`](#schema_migrations) | applied migration | Safe upgrades. |

```text
users ─┬─< sessions      deleted with the user
       ├── user_prefs    deleted with the user
       ├─< uploads       deleted with the user
       └─< audit_log     kept; actor_user_id becomes NULL

settings, schema_migrations    standalone
```

## Conventions

- Tables are `STRICT`, so SQLite rejects values of the wrong type.
- Times are Unix seconds (UTC) in `INTEGER` columns.
- Booleans are `INTEGER` 0 or 1, enforced with `CHECK`.
- JSON is `TEXT`, checked with `json_valid()`.
- Foreign keys are enforced on every connection.

## Tables

### `users`

| Column | Holds | Why |
|--------|-------|-----|
| `id` | Account number | What other tables refer to. It survives a rename. |
| `username` | Login name, unique ignoring case | `Alice` and `alice` cannot both exist. |
| `password_hash` | Argon2id hash | The password itself is never stored. |
| `role` | `admin` or `user` | Admins have every permission and the admin console. |
| `disabled` | 0 or 1 | Blocks an account without deleting it. |
| `perm_upload`, `perm_rename`, `perm_move`, `perm_delete` | 0 or 1 | What a user may change in the shared storage. `perm_upload` includes making folders. Viewing is always allowed. |
| `created_at`, `updated_at` | Times | Account history. |
| `password_changed_at` | Time | When the password was last set. |
| `last_login_at` | Time, or `NULL` | Shows unused accounts. |

Public (anonymous) visitors have no row. What they may do is in
[`settings`](#settings).

### `sessions`

| Column | Holds | Why |
|--------|-------|-----|
| `token_hash` | SHA-256 of the session cookie | A copy of the database or a backup cannot be used to sign in as someone. |
| `user_id` | The account | Deleting the user ends the session. |
| `created_at` | Sign-in time | Shown in the session list. |
| `last_seen_at` | Last request, updated at most once a minute | Drives the idle timeout without a write on every request. |
| `expires_at` | Hard end of the session | No session lasts forever, however active. |
| `ip`, `user_agent` | Where the sign-in came from (`user_agent` cut to 256 characters) | Lets people recognise their devices and spot a stranger's. |

A session ends after 7 days unused or 30 days in total. It also ends on
logout, revocation, a password change or reset (the device that made the
change stays signed in), or when the account is disabled or deleted. The
janitor removes expired rows at least once a day.

### `user_prefs`

| Column | Holds |
|--------|-------|
| `user_id` | The account |
| `prefs` | A JSON object, any of `theme`, `viewMode`, `sort`, `showHidden` |
| `updated_at` | Time of the last change |

It is one JSON object so that a new preference needs no migration. Only
choices the user has made are stored. The rest use the defaults.

### `settings`

A key and value store: `key`, `value` (JSON) and `updated_at`. A setting has
a row only once it has been written. A missing or unreadable value means the
default. Keys, types and defaults are declared in
[`src/db/settings.rs`](../src/db/settings.rs), so a new setting needs no
migration.

| Key | Default | Purpose |
|-----|---------|---------|
| `read_only` | `false` | Stops changes to the storage by everyone except admins. |
| `public_enabled` | `false` | Lets visitors browse without an account. |
| `public_permissions` | none | What those visitors may do besides browsing. |
| `default_user_permissions` | upload only | Permissions preselected for new accounts. |
| `upload_max_size` | `0` (no limit) | Largest file accepted, in bytes. |
| `upload_stale_hours` | `24` | When an idle upload is cancelled. |
| `download_rate_limit` | `0` (no limit) | Bytes per second for all downloads together. |
| `download_rate_limit_per_download` | `0` (no limit) | Bytes per second for each download. |
| `audit_retention_days` | `90` | How long audit entries are kept. `0` keeps them forever. |
| `update_check` | `true` | Whether the Info dialog may ask GitHub for a newer release. |
| `thumbnails` | `true` | Whether photos show a preview in the grid view. |
| `setup_token_hash` | `null` | SHA-256 of the one-time first-run setup token. Internal. |

### `audit_log`

A history of security-relevant events, shown in the admin console.

| Column | Holds | Why |
|--------|-------|-----|
| `id` | Increasing number | Ordering and paging. |
| `ts` | When | |
| `actor_user_id` | Account that acted, or `NULL` | Link to the account while it exists. |
| `actor_name` | Its name at the time. `(command line)` for the CLI, `NULL` for anonymous visitors. | The entry stays readable after the account is renamed or deleted. |
| `ip` | Client address, if there was a request | Where it came from. |
| `action` | Kind of event, see below | Filtering, e.g. `login` matches `login.ok` and `login.fail`. |
| `target` | The username, path or backup acted on (cut to 128 characters) | What was affected. The limit stops one request from bloating the log. |
| `detail` | JSON, or `NULL` | Extra facts that differ per action. |

| Actions | Recorded in `target` and `detail` |
|---------|------------------------------------|
| `setup` | The first admin's name. |
| `login.ok`, `logout` | Nothing extra. |
| `login.fail` | The name that was typed, and the reason. |
| `password.change`, `password.reset` | For a reset, the account. Both record how many sessions ended. |
| `user.create`, `user.update`, `user.delete` | The account, and its role, permissions or changes. |
| `session.revoke` | How many sessions ended. |
| `settings.change` | The new values. |
| `fs.mkdir`, `fs.rename`, `fs.upload` | The path, plus the new path or the size. |
| `fs.move`, `fs.delete` | The destination (move) or first path (delete), a count, and up to 50 paths. |
| `backup.create`, `backup.restore` | The backup, and for a restore its version and date. |

The janitor deletes entries older than `audit_retention_days` at least once a day.

Entries for file operations are written after the file operation has
happened. If that write fails, the operation stands and the failure is only
logged.

### `uploads`

One row for each upload in progress. The data goes to
`<storage>/.nanocloud/uploads/<id>.part`; this row records what has arrived.
So an upload survives a page reload or a server restart, and a signed-in
user can continue it from another device.

| Column | Holds | Why |
|--------|-------|-----|
| `id` | 128 random bits, in hex | Names the temporary file. For a public visitor, knowing it is the only proof the upload is theirs. |
| `owner_user_id` | The account, or `NULL` for a public visitor | Nobody else can touch the upload. |
| `dir`, `name` | Destination folder and file name | Where the finished file goes. |
| `create_folders` | 0 or 1 | Folder uploads create missing folders at the end. |
| `size` | Full size in bytes | Checks, and the disk space reserved. |
| `mtime` | The file's modification time, or `NULL` | Applied to the finished file. |
| `fingerprint` | Text chosen by the client | Offering the same file again resumes instead of restarting. |
| `chunk_size`, `total_chunks` | How the file is split | |
| `received` | One bit per chunk | A compact record of what is safely on disk. |
| `created_at`, `updated_at` | Times | `updated_at` decides when an upload is stale. |

The row is deleted when the upload completes, is cancelled, or has been idle
for `upload_stale_hours`. Each owner can have 100 unfinished uploads, and all
public visitors share one such limit. Temporary files left without a row are
removed by the janitor.

### `schema_migrations`

`version`, `name`, `checksum` and `applied_at` for each migration that ran.
The current version is also in `PRAGMA user_version`. NanoCloud uses the two
to refuse a database from a newer release, and to detect a released
migration that was edited.

## Sensitive data

The database holds no plain passwords and no usable session or setup tokens.
It does hold usernames, password hashes, IP addresses, browser names, and
file paths in the audit log. Treat the database and its backups as private.

A failed sign-in records the name that was typed. If someone types a password
into the username box by mistake, it is stored as plain text in the audit
log until the entry is deleted.

## On disk

SQLite runs in WAL mode, so `nanocloud.db-wal` and `nanocloud.db-shm` may sit
next to the database. Do not copy `nanocloud.db` alone while the server
runs; use [`nanocloud backup`](CLI.md#backup). Restoring a backup empties
`sessions` and `uploads`: everyone signs in again, and unfinished uploads
start over.

To change the schema, add a migration. Never edit a released one. See
[`src/db/migrate.rs`](../src/db/migrate.rs).
