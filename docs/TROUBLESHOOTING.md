# Troubleshooting

## Where the log is

| Installation | Log |
|---|---|
| systemd service | `journalctl -u nanocloud` (add `-f` to follow it) |
| Docker | `docker logs nanocloud` |
| Plain binary | the terminal it runs in |

For more detail, start NanoCloud with `RUST_LOG=debug`. For the service,
add `Environment=RUST_LOG=debug` in `sudo systemctl edit nanocloud`.

A failed start always ends with a line starting `Error:` that says what
is wrong. Most of them are listed below.

## NanoCloud does not start

**`failed to listen on 0.0.0.0:8080 (is the port already in use?)`**
Another program uses the port, often a second NanoCloud or another web
server. Find it with `sudo ss -ltnp | grep 8080`, or choose another port
(`--port 8081`, or `port = 8081` in `config.toml`).

**`directory … is not writable: Permission denied`**
NanoCloud runs as a user that may not write there. Check the owner with
`ls -ld <directory>`:

- systemd service: the user is `nanocloud`. For a storage folder outside
  `/var/lib/nanocloud`, also allow it with `ReadWritePaths=` (see
  [CONFIGURATION.md](CONFIGURATION.md#with-the-systemd-service)).
  Otherwise the folder is read-only for the service even when the owner
  is right.
- Docker: the user is `10001`, or the one given with `--user`. A host
  folder must be writable by that user.

**`directory … is not writable: Read-only file system (os error 30)`**
With the systemd service, this almost always means the folder is not in
the unit's `ReadWritePaths=`: the service may write only there, whatever
the permissions say. It happens after changing `storage_dir` in
`config.toml`. The message ends with the lines to add with `sudo systemctl
edit nanocloud`, and `nanocloud doctor` reports it too (see
[CONFIGURATION.md](CONFIGURATION.md#with-the-systemd-service)). Without the
service, the disk itself is mounted read-only.

**`Warning: NanoCloud cannot change N item(s) at the top of the storage`**
Some folders or files in the storage belong to another user, or are not
writable for NanoCloud's user. NanoCloud still starts. Run
`sudo -u nanocloud nanocloud doctor` for the list and the fix, and see
[STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md).

**`cannot create directory …`**
Usually the disk is not mounted yet, so its parent folder does not exist
or is read-only. For a disk mounted at boot, add `RequiresMountsFor=` to
the service (see [CONFIGURATION.md](CONFIGURATION.md#with-the-systemd-service)).

**`invalid configuration in …/config.toml: …`**
The message names the line. Common causes are a typo in a key name
(unknown keys are refused), a missing quote around a path or address, or
a key placed after a `[section]` line.

**`the data directory (…) must not be inside the storage directory (…)`**
`storage_dir` points at a folder that contains the data directory, for
example `/`. Choose the folder that holds only the files.

**`the database uses schema version N, but this NanoCloud build only supports up to version M`**
A newer NanoCloud has upgraded the database, and an older one was started
afterwards (after `nanocloud update --rollback`, say). Either run the
newer version again, or restore a backup that the older version can read:
the message names the matching backup in `backups/` and the
[`nanocloud restore`](CLI.md#restore) command that restores it.

**The service keeps restarting**
Look at `journalctl -u nanocloud -n 50` for the `Error:` line.

## Commands do not find the data

**`no database found at …`**
The message's next line says which data directory was used and why:

- `(from …/install.env)`: the installation's. The data directory has moved
  or NanoCloud has never started; correct `DATA_DIR` in that file, or pass
  `--data`.
- `(given with --data or NANOCLOUD_DATA)`: check the path, and that
  `NANOCLOUD_DATA` is not set in your shell by mistake.
- `(the default: no --data, and no installation record)`: NanoCloud was not
  installed with the installer, so `./data` of the current directory was
  used. Pass `--data`.

**`cannot read the database …: permission denied`**
The data directory belongs to the service's user. Run the command as that
user, as the message shows (`sudo -u nanocloud nanocloud user list`), or
with `sudo`.

**`the installation record … has no DATA_DIR`**
`install.env` was edited or cut short. Fix the `DATA_DIR='…'` line, run the
installer again, or pass `--data`.

## The setup link

**Lost, or it has already been used.** While no administrator exists,
get a new one (the old link stops working):

```sh
sudo nanocloud admin setup-token
docker exec nanocloud /nanocloud admin setup-token     # Docker
```

**The link says `localhost`, but you are on another device.** Replace
`localhost` with the server's address. With Docker, use the host's
address and the published port.

## Logging in

**Forgotten administrator password:**

```sh
sudo nanocloud admin reset-password
```

This prints a new random password and logs that account out everywhere.
If there is more than one administrator, add `--user <name>`. Users who
forgot theirs: an administrator sets a new one in Admin → Users.

**"Too many attempts. Try again in N seconds."**
After repeated wrong passwords, NanoCloud refuses further attempts for a
while: from your address, or, if many addresses are guessing at once, for
your username. Wait, then try again. Behind a reverse proxy, see "Every
visitor shows up as 127.0.0.1" below.

If others keep guessing your password, sign in from the server itself,
where the limit per username does not apply. From another computer, open
an SSH tunnel, then go to `http://localhost:8080`:

```sh
ssh -L 8080:127.0.0.1:8080 you@your-server
```

Use your own port if it is not 8080. With Docker this needs host networking,
as in the shipped `docker-compose.yml`. If you forgot the password too,
reset it first (see above).

**The login succeeds, but the next page asks for it again.**
The browser did not keep the login cookie. This happens when
`cookie_secure = "always"` is set while you use `http://`. Use the
`https://` address, or set `cookie_secure = "auto"`.

## Behind a reverse proxy

**Every change fails with "403: Cross-site requests are not allowed"**
The proxy does not pass the address the browser asked for. nginx needs
`proxy_set_header Host $host;`. A proxy on another machine must also be
listed in `trusted_proxies`. See [HTTPS.md](HTTPS.md#nginx).

**Uploads fail with 413 "Request Entity Too Large"**
The message comes from the proxy, not from NanoCloud. nginx needs
`client_max_body_size 0;` (its default is 1 MB).

**Every visitor shows up as 127.0.0.1 (or as the proxy's address)**
The proxy does not send `X-Forwarded-For`, or NanoCloud does not trust
it. Add the proxy's address to `trusted_proxies` in `config.toml`.

**Downloads or uploads stall or start only after a long wait**
The proxy buffers them. For nginx, set `proxy_buffering off;` and
`proxy_request_buffering off;`.

## Files

**Files copied into the storage folder do not show up.**
They show up at once in the right place. Check that you copied them
into the folder NanoCloud serves: the log prints it at start
(`Storage: …`). Names starting with a dot are hidden from everyone
except administrators. Administrators also have to switch hidden items on
in the view settings.

**"The server's file permissions do not allow this" when renaming, moving or deleting files copied in by hand.**
NanoCloud's user may not write to the folder that holds them.
`sudo -u nanocloud nanocloud doctor` lists every such item. If only
NanoCloud uses the files, give them to it
(`sudo chown -R nanocloud:nanocloud <folder>`). If other programs (FTP, a
downloader) use them too, share a group instead: see
[STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md).

**Other programs cannot rename or delete files uploaded through NanoCloud.**
NanoCloud creates items with the system default permissions, which are
not writable by the group (`0640` / `0750` for the systemd service). Set
`new_file_mode = "0664"` and `new_dir_mode = "0775"` in `config.toml` and
put the programs in one group. See
[STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md).

**A move fails with "Moving between different disks is not supported yet."**
The two folders are on different disks: one of them is a separate mount
point. NanoCloud 4.0 moves by
renaming, which works only within one disk. Download and upload the
file instead.

**An upload fails with "There is not enough free space on the disk."** The disk is full.
NanoCloud reserves the whole file's size at the start of an upload, so
the upload fails at once instead of near the end.

**An interrupted upload starts from the beginning.**
To resume, upload the same file into the same folder again, logged in as
the same account. NanoCloud then continues where it stopped, also from
another device. Unfinished uploads are removed after the time set in
Admin → Access & settings (24 hours by default).

## Thumbnails do not appear

Thumbnails show only in the grid view (View menu). Then check:

- **Switched off.** Admin → Access & settings → "Show thumbnails of photos
  in the grid view". The Overview tab shows the state. After switching
  them on, reload the page.
- **No thumbnail for that file.** They are made for JPEG, PNG, GIF and
  WebP; SVG drawings up to 1 MiB are shown as they are. Everything else,
  HEIC (iPhone photos) included, keeps its icon. So do damaged files,
  files over 64 MiB and very large pictures (over 32 megapixels, or 200
  for a JPEG that is not progressive). With `RUST_LOG=debug`, the log says
  why (`no thumbnail`, with a `reason`).
- **`thumbnails are paused for 10 minutes: the helper failed 5 times; see
  the warnings above`** in the log. The warnings before it say what went
  wrong: `could not start the thumbnail helper` or `the thumbnail helper
  failed on a file`. NanoCloud tries again after 10 minutes.
- **`could not start the thumbnail helper`.** NanoCloud makes thumbnails
  in a second copy of its own program, so it must be allowed to start
  itself: check AppArmor or SELinux profiles and limits on the number of
  processes.
- **`the NanoCloud program was replaced (an update?); restart NanoCloud to
  get thumbnails back`.** Restart NanoCloud.

## Backups and restores

**`NanoCloud is running on the data directory …`**
`nanocloud restore` needs NanoCloud stopped. Stop it as the message says,
or let an administrator restore over the [API](API.md#backups): the
server then restarts itself to apply the backup.

**Everyone was logged out after a restore.** That is intended: a restore
ends every session, so everyone logs in again (with the passwords in the
backup).

**After a restore, NanoCloud listens on another port, or finds no files.**
The backup's `config.toml` replaced the current one, with its own `port`,
`bind` and `storage_dir`. Edit `config.toml` and restart NanoCloud. To
restore the database only, use `--keep-config` (a restore over the API
always does). What the restore replaced is in
`backups/pre-restore-<time>.zip`.

**`restore failed, starting on the current data: …`** in the log, after
a restore over the API. The backup could not be put in place (often a
full disk or a permission problem). Nothing was replaced, and NanoCloud
runs on the data it had.

## Updates

**`nanocloud update` says the binary cannot be replaced.**
The folder of the binary is not writable for you. Run the command it
suggests, with `sudo`.

**Docker:** `nanocloud update` does nothing inside a container. Pull the
new image instead:

```sh
docker compose pull && docker compose up -d
```

**After an update, the browser shows the old page.** Reload it once. Pages
are always revalidated, so a plain reload is enough; there is no need to
clear the cache.

**Going back to the previous version:**

```sh
sudo nanocloud update --rollback
```

## Still stuck?

Open an issue at https://github.com/nanocloud-app/nanocloud/issues with the
output of `nanocloud --version`, how you installed it, and the log lines
around the problem. Remove the setup link from the log before you share it.
