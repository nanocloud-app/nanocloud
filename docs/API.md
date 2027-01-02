# HTTP API

NanoCloud's web interface uses this API, and scripts can use it too. Every
endpoint is under `/api/v1/` and speaks JSON, except where noted. Field
names are `camelCase`. Times are Unix seconds, sizes are bytes, and paths
are relative to the storage folder, with `/` between folders (`""` is
the top level).

The API is versioned: `v1` only gains fields and endpoints. Anything that
would break a client gets a new version.

## Logging in from a script

The API uses the same cookie as the browser. Log in once and keep the
cookie:

```sh
curl -c jar -H 'Content-Type: application/json' \
     -d '{"username":"alice","password":"…"}' \
     http://localhost:8080/api/v1/auth/login

curl -b jar 'http://localhost:8080/api/v1/fs/list?path=Photos'
```

- **The cookie** is `nc_session`. A session ends after 7 days without
  use, and after 30 days in any case. Then requests get `401` and you log
  in again.
- **Cross-site protection:** a request that changes something and carries
  `Sec-Fetch-Site` or `Origin` must come from NanoCloud's own page.
  Otherwise it gets `403`. Scripts send neither header, so they are not
  affected.
- **Without a cookie**, requests act as a public visitor when public
  access is on, and get `401` when it is off.
- **Rights are checked again** once a request's body has arrived. A request
  that was allowed when it began gets `401` or `403` if the session has
  ended or the permission is gone by then.
- **Request bodies** are limited to 1 MiB, except for uploads. A JSON body
  has 30 seconds to arrive.

## Errors

Every error has the same shape:

```json
{ "error": { "code": "not_found", "message": "No such file or folder." } }
```

`message` is meant for people and may change. `code` is stable and meant
for programs:

| Status | `code` | Meaning |
|---|---|---|
| 400 | `bad_request` | Invalid input: a bad path or name, a missing field, an unknown setting. |
| 401 | `unauthorized` | Not logged in (and public access is off), or the session has ended. |
| 401 | `invalid_credentials` | Wrong username or password. |
| 403 | `forbidden` | Not allowed: missing permission, read-only mode, admin-only, cross-site request, file-system permissions. |
| 404 | `not_found` | No such item, user, session or upload. Hidden items count as missing for non-admins. |
| 408 | `request_timeout` | A JSON body took more than 30 seconds to arrive. |
| 409 | `conflict` | The name is taken, the move crosses disks, an upload is incomplete, setup has already been done, a restore is under way. |
| 413 | `payload_too_large` | Larger than the upload limit, the request limit or the backup limit. |
| 416 | `range_not_satisfiable` | The `Range` lies beyond the end of the file. |
| 429 | `too_many_requests` | Too many wrong passwords, or too many searches at once. `Retry-After` gives the seconds to wait. |
| 500 | `internal` | A bug or an unexpected server error. The log has the details. |
| 503 | `thumbnail_busy`, `restart_needed` | No [thumbnail](#get-apiv1filesthumbnail) right now. |
| 507 | `insufficient_storage` | The disk is full. |

Flags in query strings (`hidden`, `download`, `createFolders`) are true for
`1`, `true`, `yes` or `on`.

## Objects

**Item**: one entry in a folder.

```json
{ "name": "a.jpg", "type": "file", "size": 123456, "mtime": 1733500000 }
{ "name": "2024", "type": "dir", "mtime": 1733500000, "count": 12 }
```

`size` is given only for files, and `count` (the visible items inside)
only for folders. `mtime` is `null` if the system cannot tell.

**Permissions**: `{ "upload": true, "rename": false, "move": false, "delete": false }`.
`upload` also covers creating folders. Browsing and downloading need no
permission.

**User**:

```json
{
  "id": 2, "username": "alice", "role": "user", "disabled": false,
  "permissions": { "upload": true, "rename": true, "move": false, "delete": false },
  "createdAt": 1733500000, "lastLoginAt": 1733600000
}
```

`role` is `admin` or `user`. For admins, the stored `permissions` do not
matter: they may do everything.

**Session**:

```json
{
  "id": "9f2c…", "userId": 2, "username": "alice",
  "createdAt": 1733500000, "lastSeenAt": 1733600000, "expiresAt": 1736092000,
  "ip": "192.168.1.20", "userAgent": "Mozilla/5.0 …", "current": false
}
```

`id` is a hash of the session token. It identifies the session but grants
no access. `current` marks the session making the request.

## Server

### `GET /healthz`

`200` with the text `ok` while the server runs. It is outside `/api/v1/`
and needs no login. `nanocloud health` uses it.

### `GET /api/v1/info`

Needs no login.

```json
{
  "version": "4.0.0", "build": "3f9a…", "installType": "binary",
  "platform": "linux-arm64",
  "capabilities": { "thumbnails": true }
}
```

`installType` is `binary` or `docker`. `build` changes when the web
interface changes. Open pages compare it to reload after an update.
`capabilities.thumbnails` says whether the grid view shows
[thumbnails](#get-apiv1filesthumbnail), as set in the admin console.

### `GET /api/v1/info/update` (admin)

Asks GitHub whether a newer release exists. The answer is cached for an
hour.

```json
{
  "currentVersion": "4.0.0", "installType": "binary",
  "status": "available",
  "latest": { "version": "4.1.0", "url": "https://github.com/…",
              "publishedAt": "2027-01-10T12:00:00Z", "notes": "…", "newer": true },
  "checkedAt": 1733600000, "error": null
}
```

`status` is `disabled` (switched off in the settings, so GitHub is not
asked), `upToDate`, `available` or `failed` (then `error` says why).

## Setup and login

### `POST /api/v1/setup`

Creates the first administrator and logs them in. It works only once.

```json
{ "token": "…", "username": "admin", "password": "…" }
```

The token is the one in the setup link the server printed. The answer is
the same as for `GET /me`, plus the session cookie. Errors: `403` for a
wrong token, `409` once an administrator exists, `400` for an invalid
username or password.

### `POST /api/v1/auth/login`

```json
{ "username": "alice", "password": "…" }
```

The answer is the same as for `GET /me`, with the `nc_session` cookie.
Every login creates a new session. Errors:

- `401 invalid_credentials` for an unknown username or a wrong password.
  The two are indistinguishable.
- `403` for a disabled account, but only when the password is right.
- `429` after too many failures: 10 per client address and 5 per
  username, then one more every 30 or 60 seconds.

### `POST /api/v1/auth/logout`

Ends the current session and clears the cookie. Always `204`.

### `GET /api/v1/me`

Who is asking, and what they may do now:

```json
{
  "principal": "user",
  "user": { …User… },
  "permissions": { "upload": true, "rename": true, "move": false, "delete": false },
  "readOnly": false,
  "preferences": { "theme": "dark", "viewMode": "list" }
}
```

`principal` is `admin`, `user` or `public`. For a public visitor, `user`
and `preferences` are `null`. `permissions` already takes read-only mode
into account.

## Your account

These endpoints need a login. Public visitors get `401`.

### `GET /api/v1/me/preferences`, `PUT /api/v1/me/preferences`

Display preferences, kept for every device. The body of `PUT` contains
the preferences to change, and the answer contains all of them:

| Field | Values |
|---|---|
| `theme` | `light`, `dark`, `system` |
| `viewMode` | `grid`, `list` |
| `sort` | `name-asc`, `name-desc`, `date-asc`, `date-desc`, `size-asc`, `size-desc` |
| `showHidden` | `true` or `false` (stored for admins only) |

A preference that was never set is left out. Unknown fields or values
give `400`.

### `POST /api/v1/me/password`

```json
{ "current": "…", "new": "…" }
```

`204`. It ends every other session of the account; this one stays.
A wrong `current` password gives `403`. Wrong passwords are
[throttled](SECURITY.md#accounts-and-logins), apart from logins. New
passwords are 8 to 1024 characters long.

### `GET /api/v1/me/sessions`

The account's active sessions (a list of Sessions), most recently used
first.

### `DELETE /api/v1/me/sessions/{id}`

Ends one session: `204`. If it is the current one, the cookie is cleared
as well.

### `DELETE /api/v1/me/sessions`

Ends every other session: `{ "revoked": 2 }`.

## Files and folders

Hidden items (names starting with a dot) exist only for administrators:
for everyone else they are `404`, and new names starting with a dot are
refused. Changes need the permission named, and fail with `403` in
read-only mode (except for administrators).

### `GET /api/v1/fs/list?path=Photos&hidden=1`

```json
{
  "path": "Photos",
  "items": [ …Items… ],
  "storage": { "totalBytes": 500107862016, "freeBytes": 123456789012, "usedBytes": 376651072994 }
}
```

Folders come first, then files, each sorted by name. `hidden=1` includes
hidden items, for administrators only. `storage` describes the disk, and
is `null` if the system cannot tell.

### `GET /api/v1/fs/search?q=tax+2024&path=Docs`

Finds items whose name contains every word of `q`, ignoring case, in
`path` and below it. `q` is at most 200 characters long. `hidden=1` works
as in listings.

The answer is streamed as newline-delimited JSON
(`application/x-ndjson`), so results show up while the search runs:

```
{"hit":{"path":"Docs/Taxes-2024.pdf","name":"Taxes-2024.pdf","type":"file","size":1234,"mtime":1733500000}}
{"done":{"truncated":null,"visited":1234}}
```

`done` comes last. `truncated` is `null` if everything was searched;
otherwise it names the limit that ended the search early: `results`
(500 hits), `visited` (200,000 items looked at) or `time` (20 seconds).
Folders more than 32 levels deep are not searched. If `done` is missing,
the search failed midway. Four searches run at once at most. A fifth one
gets `429`.

### `POST /api/v1/fs/mkdir` (upload)

```json
{ "path": "Photos", "name": "2024" }
```

`201` with the new folder's Item. `409` if the name is taken.

### `POST /api/v1/fs/rename` (rename)

```json
{ "path": "Photos/old.jpg", "newName": "new.jpg" }
```

Answers `{ "path": "Photos/new.jpg" }`. Renaming never replaces an
existing item (`409`). Changing only the case of a name works on every
system.

### `POST /api/v1/fs/move` (move)

```json
{ "paths": ["a.txt", "Old"], "to": "Archive" }
```

### `POST /api/v1/fs/delete` (delete)

```json
{ "paths": ["a.txt", "Old"] }
```

Folders are deleted with their contents.

Both take up to 1000 paths and act on each one separately. One failure
does not stop the others:

```json
{
  "done": ["a.txt"],
  "failed": [ { "path": "Old", "code": "conflict", "message": "…" } ]
}
```

A missing destination folder fails the whole move. Moving never replaces
an existing item. Moving between two disks is not supported yet
(`409`).

### `GET /api/v1/files/content?path=Videos/film.mp4`

The file itself. `HEAD` gives just the headers. Add `download=1` to save
it instead of showing it.

- **Ranges:** one byte range per request (`Range: bytes=1000-`,
  `bytes=-500`) gets `206`. Players use this to seek and downloads use it
  to resume. A request for several ranges gets the whole file.
- **Caching:** `ETag` and `Last-Modified`, with `If-None-Match`,
  `If-Modified-Since` and `If-Range` (`304` when unchanged).
- **Shown or downloaded:** images (but not SVG), audio, video, PDF and
  plain text are shown in the browser. Everything else, and every file
  with `download=1`, is sent as an attachment with its name.
- **Speed:** the download limits in the settings apply.

### `GET /api/v1/files/thumbnail`

A small square preview of a photo, for the grid view:
`?path=Photos/beach.jpg&v=…`. It is a JPEG, or a PNG if the picture has
see-through parts, at most 384 pixels wide and high: the central square of
the picture, turned upright. Smaller pictures are not enlarged. `HEAD`
gives just the headers.

- **Files:** names ending in `.jpg`, `.jpeg`, `.jpe`, `.png`, `.gif` (the
  first frame) or `.webp`, in any case. The content decides the format.
  There is no thumbnail for a file over 64 MiB, for a picture over 32
  megapixels (200 megapixels for a JPEG that is not progressive), or for
  one that would take more than 192 MiB to decode.
- **Waiting:** thumbnails are made one at a time, the newest request
  first, so a request can wait for its turn, for 60 seconds at most. Send
  only a few at a time.
- **`v`** names the version of the file the caller knows:
  `<size>-<mtime>-1`, from its item in a listing. The last number changes
  when a release changes how thumbnails look. `v` only decides the
  caching.

Nothing is stored on the server: each request is made anew, unless the
browser kept the answer.

| Status | `code` | `Cache-Control` | When |
|---|---|---|---|
| 200 | | `private, max-age=31536000, immutable` | `v` matches the file. |
| 200 | | `private, no-cache` | `v` is missing or names another version. |
| 404 | `thumbnails_off` | `no-store` | Thumbnails are turned off. |
| 404 | `no_thumbnail` | `private, max-age=86400` | No thumbnail for this file: another format, damaged, too large, or the helper failed on it. |
| 503 | `thumbnail_busy` | `no-store` | Not now: it waited too long, too many were waiting, or thumbnails are paused after repeated failures. `Retry-After: 5`. |
| 503 | `restart_needed` | `no-store` | NanoCloud was updated and has to be restarted first. |

The other errors are those of `files/content`: `404 not_found` for a
missing or hidden file, `400` for a folder.

## Uploads (upload)

A file up to 8 MiB can be sent in one request. Larger files are sent in
chunks, so an interrupted upload can continue where it stopped.

### `POST /api/v1/uploads/file?path=Docs&name=a.txt`

The file is the raw request body, at most 8 MiB. Optional parameters:
`mtime` (the file's modification time) and `createFolders=1` (create
`path` if it is missing, for folder uploads). Answers
`201 { "path": "Docs/a.txt", "entry": …Item… }`.

### Chunked uploads

1. **Open a session:**

   ```http
   POST /api/v1/uploads
   { "path": "Videos", "name": "film.mp4", "size": 4294967296,
     "fingerprint": "film.mp4|4294967296|1733500000" }
   ```

   `fingerprint` identifies the file (1 to 256 bytes, chosen by the
   client; the web interface uses name, size and modification time).
   Optional: `chunkSize` (64 KiB to 64 MiB; default 8 MiB), `mtime` and
   `createFolders`.

   The answer is `201` for a new session. If this account already has an
   unfinished upload of the same file to the same place, it is `200` with
   `"resumed": true`, and the upload continues where it stopped, also
   from another device:

   ```json
   {
     "id": "…", "path": "Videos/film.mp4", "size": 4294967296,
     "chunkSize": 8388608, "totalChunks": 512,
     "received": [[0, 41], [43, 43]], "bytesReceived": 360710144,
     "complete": false, "resumed": true
   }
   ```

   `received` lists the chunks already stored, as inclusive ranges. Use
   the `chunkSize` from the answer: very large files get larger chunks.
   The whole size is reserved on the disk at once, so a full disk fails
   here (`507`) and not near the end. The upload limit gives `413`, and
   the name being taken gives `409`.

2. **Send the chunks**, in any order and in parallel:

   ```http
   PUT /api/v1/uploads/{id}/chunks/{n}
   ```

   The body is chunk `n` (counting from 0), exactly `chunkSize` bytes,
   except the last chunk. The optional header `X-Chunk-CRC32C` (8 hex
   digits) is checked against the data. `204`. Sending a chunk again is
   harmless. The server writes 16 request bodies at once at most, across
   all clients. Beyond that it answers `429`, and the chunk is sent again
   after `Retry-After`.

3. **Finish:** `POST /api/v1/uploads/{id}/complete` gives
   `201 { "path", "entry" }`. If chunks are missing, or the name was
   taken in the meantime, it is `409` and the session stays.

`GET /api/v1/uploads/{id}` shows a session's progress (the same object,
without `resumed`). `DELETE /api/v1/uploads/{id}` cancels it and frees the
disk space (`204`). Neither needs the upload permission, so an upload can
always be cleaned up.

A session belongs to the account that opened it (all public visitors
share one). For anyone else it is `404`. Each account can have 100
unfinished uploads at most. Unfinished uploads are removed after the time
set in the admin console (24 hours by default).

## Administration (admin)

Every endpoint here needs an administrator. Others get `403`.

### Users

| Request | Answer |
|---|---|
| `GET /api/v1/admin/users` | All accounts (Users), administrators first. |
| `POST /api/v1/admin/users` | `201 { "user", "generatedPassword" }` |
| `PATCH /api/v1/admin/users/{id}` | The changed User. |
| `DELETE /api/v1/admin/users/{id}` | `204` |
| `POST /api/v1/admin/users/{id}/password` | `{ "user", "generatedPassword" }` |
| `DELETE /api/v1/admin/users/{id}/sessions` | `{ "revoked": 3 }` |

Creating an account:

```json
{ "username": "bob", "password": "…", "role": "user",
  "permissions": { "upload": true, "rename": false, "move": false, "delete": false } }
```

Only `username` is required. Without `password`, a random one is
generated and returned once as `generatedPassword`. It is never shown
again. Without `role`, the account is a `user`. Without `permissions`,
it gets the default permissions from the settings.

`PATCH` takes any of `username`, `role`, `disabled` and `permissions`, and
changes only those. Disabling an account ends its sessions. You cannot
delete or disable your own account or remove your own administrator
role, and at least one enabled administrator always remains (`403` or
`409` otherwise).

Resetting a password takes `{ "password": "…" }`, or `{}` for a random
one. It ends every session of that account (except your own, if you
reset your own password).

### Sessions

`GET /api/v1/admin/sessions` lists every active session (Sessions).
`DELETE /api/v1/admin/sessions/{id}` ends one (`204`).

### Settings

`GET /api/v1/admin/settings`:

```json
{
  "readOnly": false,
  "publicEnabled": false,
  "publicPermissions": { "upload": false, "rename": false, "move": false, "delete": false },
  "defaultUserPermissions": { "upload": true, "rename": false, "move": false, "delete": false },
  "uploadMaxSize": 0,
  "uploadStaleHours": 24,
  "downloadRateLimit": 0,
  "downloadRateLimitPerDownload": 0,
  "auditRetentionDays": 90,
  "updateCheck": true,
  "thumbnails": true
}
```

`PATCH /api/v1/admin/settings` takes any of these fields, changes only
those, and answers with all settings. Unknown fields give `400`. Sizes
and rates are bytes and bytes per second, and `0` means no limit.
`uploadStaleHours` is 1 to 720, and `auditRetentionDays` is 0 (keep
forever) to 3650. See [CONFIGURATION.md](CONFIGURATION.md#runtime-settings)
for what each one does. Turning `thumbnails` off takes effect at once:
waiting requests are answered and the helper process stops.

### Overview

`GET /api/v1/admin/overview`:

```json
{
  "version": "4.0.0", "installType": "binary", "platform": "linux-arm64",
  "startedAt": 1733500000, "uptimeSeconds": 86400,
  "disk": { "totalBytes": …, "freeBytes": …, "usedBytes": … },
  "uploads": { "count": 1, "reservedBytes": 4294967296 },
  "activeSessions": 3,
  "users": { "total": 4, "admins": 1, "disabled": 0 },
  "thumbnails": { "enabled": true, "helper": "idle" }
}
```

`helper` is the state of the process that makes thumbnails: `off`
(switched off), `idle` (none is running; one starts when there is
work), `running`, `paused` (it failed too often; nothing is made for 10
minutes) or `restartNeeded` (NanoCloud was updated and has to be
restarted).

### Backups

The same backups as [`nanocloud backup`](CLI.md#backup) and
[`nanocloud restore`](CLI.md#restore): one `.zip` with the database,
`config.toml` and a manifest. A backup holds every account's password
hash and session data, so keep downloads private.

| Request | Answer |
|---|---|
| `GET /api/v1/admin/backup` | `200`, the backup as a download. |
| `POST /api/v1/admin/restore/check` | `200`, what a restore would do. Changes nothing. |
| `POST /api/v1/admin/restore` | `202`, what the restore does; then the server restarts to apply it. |

`GET /api/v1/admin/backup` answers with `Content-Type: application/zip`
and `Content-Disposition: attachment; filename="nanocloud-backup-<time>.zip"`,
and records `backup.create` in the audit log.

`POST /api/v1/admin/restore` also needs the password of the admin making
the request, base64-encoded (of its UTF-8 bytes) in the
`X-Current-Password` header. Wrong passwords are
[throttled](SECURITY.md#accounts-and-logins), apart from logins.
`restore/check` does not need it, nor does `nanocloud restore`.

```sh
curl --cookie "nc_session=$SESSION" \
  -H "X-Current-Password: $(printf %s "$PASSWORD" | base64 | tr -d '\n')" \
  --data-binary @backup.zip https://nas.example/api/v1/admin/restore
```

The two `POST`s take a backup (a `.zip`, or a `.db` snapshot from
`backups/`) as the raw request body, with a `Content-Length`, at most
1 GiB. They restore the database only: the current `config.toml` is always
kept, as it holds settings of the host, such as `storage_dir`, `bind` and
`port`. To restore the backup's `config.toml` too, use
[`nanocloud restore`](CLI.md#restore). They run the checks of
`nanocloud restore --keep-config` and answer:

```json
{
  "manifest": { "format": 1, "version": "4.0.0", "schema": 2, "platform": "linux-x64",
    "install": "binary", "createdAt": 1733600000, "origin": { "via": "admin", "user": "alice" },
    "dataDir": "/var/lib/nanocloud", "storageDir": "/srv/files", "files": […] },
  "schemaFrom": 2, "schemaTo": 2, "replacesConfig": false,
  "storageDir": "/srv/files",
  "warnings": ["The backup comes from the data directory /home/pi/nanocloud, not /var/lib/nanocloud."]
}
```

`replacesConfig` is always `false` here. `manifest` is `null` for a `.db`
snapshot. `warnings` are those of
[`nanocloud restore`](CLI.md#restore), each worth checking first.

After `202`, the server finishes the requests in flight, stops, restores
the backup as `nanocloud restore --keep-config` does, and starts again in
the same process, on the restored data. Every session ends, so everyone
logs in again. What the restore replaced is backed up to
`backups/pre-restore-<time>.zip`. If the restore fails, the server
starts again on the current data and logs why.

Errors:

| Status | Message |
|---|---|
| 400 | `Restoring a backup needs your password, in the X-Current-Password header.` |
| 400 | `The X-Current-Password header must be the password in base64.` |
| 400 | `The backup must be sent with a Content-Length header.` |
| 400 | `The uploaded file is not a NanoCloud backup: <reason>`, and the other errors of [`nanocloud restore`](CLI.md#restore), about `the uploaded file`. |
| 400 | `Expected <N> bytes, but received <M>.` |
| 403 | `The current password is wrong.` |
| 409 | `A restore is already under way.` |
| 413 | `A backup may be at most 1024 MiB large.` |
| 429 | Too many wrong passwords; `Retry-After` says when to try again. |

### Audit log

`GET /api/v1/admin/audit?action=login&before=1234&limit=100`, newest first:

```json
{
  "entries": [
    { "id": 1240, "ts": 1733600000, "actor": "alice", "ip": "192.168.1.20",
      "action": "fs.delete", "target": "Old", "detail": { "count": 1, "paths": ["Old"] } }
  ],
  "nextBefore": 1141
}
```

All parameters are optional. `limit` is 1 to 500 (default 100). To get
the next older page, pass `nextBefore` as `before`. It is `null` on the
last page. `action` filters by an action or a group: `login` matches
`login.ok` and `login.fail`. `actor` is `null` for visitors without an
account, and `(command line)` for the `nanocloud` command.

The actions:

| Group | Actions |
|---|---|
| Accounts | `setup`, `login.ok`, `login.fail`, `logout`, `password.change`, `password.reset`, `session.revoke`, `user.create`, `user.update`, `user.delete` |
| Settings | `settings.change` |
| Files | `fs.upload`, `fs.mkdir`, `fs.rename`, `fs.move`, `fs.delete` |
| Backups | `backup.create`, `backup.restore` |
