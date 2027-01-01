# Configuration

NanoCloud works without any configuration. This page covers what you
can change and where to change it.

There are two kinds of settings:

- **Server settings** (address, port, storage folder, ...) are read once
  at start. They live in `config.toml`, environment variables and
  command-line flags. Restart NanoCloud after changing them.
- **Runtime settings** (public access, read-only mode, rate limits, ...)
  are changed in the admin console and apply immediately, with no restart.
  They are kept in the database.

## The data directory

Everything NanoCloud keeps is in one directory:

```text
data/
├── config.toml        server settings (written with commented defaults on first start)
├── nanocloud.db       accounts, sessions, runtime settings, audit log (SQLite)
├── nanocloud.lock     held while NanoCloud runs (one server, no restore meanwhile)
├── backups/           database copies taken before each schema upgrade or restore
├── restore/           only during a restore: the backup, unpacked and checked
└── storage/           your files (the default; it can live elsewhere)
    └── .nanocloud/    in-progress uploads (never listed or served)
```

Where it is:

| How NanoCloud was installed | Data directory |
|---|---|
| Installer script, run as your user | `~/.local/share/nanocloud` (or the folder you chose) |
| Installer script, run as root | `/var/lib/nanocloud` (or the folder you chose) |
| Windows installer | `%LOCALAPPDATA%\NanoCloud\data`, or `C:\ProgramData\NanoCloud\data` as Administrator (or the folder you chose) |
| Docker | `/data` in the container (the `nanocloud-data` volume) |
| Plain binary | `./data`, relative to the directory you start it in |

After an installation, every `nanocloud` command finds this directory by
itself, from any directory: the installer records it in `install.env`
(see [CLI.md](CLI.md#global-option)). Choose another with `--data <dir>`
or the `NANOCLOUD_DATA` environment variable. **Every command takes it**,
not just `serve`: maintenance commands such as `nanocloud admin
reset-password` need to find the same database.

To back the whole installation up, copy the data directory. While the
server runs, use `nanocloud backup` for a consistent copy of the database
and `config.toml` (the storage files are not included; see
[CLI.md](CLI.md#backup)).

## Server settings

Each setting can come from four places. The first one that sets it wins:

1. command-line flags, e.g. `nanocloud serve --port 9000`
2. environment variables, e.g. `NANOCLOUD_PORT=9000`
3. `config.toml` in the data directory
4. the built-in default

### config.toml

On the first start NanoCloud writes a `config.toml` in which every
setting is commented out and shows its default. Remove the `#` to change
a setting. Unknown keys are an error, so a typo stops the start instead of
being ignored.

| Key | Default | Meaning |
|---|---|---|
| `bind` | `"0.0.0.0"` | IP address to listen on. `"0.0.0.0"` is the whole network; `"127.0.0.1"` is this machine only (behind a reverse proxy). Use `"::"` for IPv6. |
| `port` | `8080` | TCP port. |
| `storage_dir` | `"storage"` | The folder that holds the files. A relative path is relative to the data directory. |
| `backups_to_keep` | `3` | How many automatic backups of each kind to keep (before a migration, an update, a restore; at least 1). |
| `cookie_secure` | `"auto"` | When the login cookie gets the `Secure` flag: `"auto"` (when the browser connected over HTTPS), `"always"` or `"never"`. See [HTTPS.md](HTTPS.md). |
| `trusted_proxies` | `["127.0.0.1", "::1"]` | Reverse proxies (addresses or CIDR ranges) whose `X-Forwarded-For`, `X-Forwarded-Proto` and `X-Forwarded-Host` headers are believed. See [HTTPS.md](HTTPS.md). |
| `new_file_mode` | `"system"` | Permissions of the files NanoCloud creates (uploads): `"system"` (the umask or the folder's default ACL decides, as for any program), or an octal mode in quotes such as `"0664"` (group-writable). Linux and macOS; ignored on Windows. See [STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md). |
| `new_dir_mode` | `"system"` | Permissions of the folders NanoCloud creates: `"system"` or a mode such as `"0775"`. The setgid bit of a folder is kept. Linux and macOS; ignored on Windows. |

An example:

```toml
bind = "127.0.0.1"
port = 9000
storage_dir = "/mnt/usb/media"
trusted_proxies = ["127.0.0.1", "::1", "172.16.0.0/12"]
```

**Windows paths.** In TOML a backslash inside `"..."` is an escape character,
so `"C:\dropbox"` is an error. Use single quotes (no escaping at all), forward
slashes, or doubled backslashes:

```toml
storage_dir = 'C:\dropbox'
storage_dir = "C:/dropbox"
storage_dir = "C:\\dropbox"
```

(The `--storage-dir` flag and `NANOCLOUD_STORAGE_DIR` take the path as is.)

### Flags and environment variables

| Flag | Environment variable | Same as |
|---|---|---|
| `--data <dir>` | `NANOCLOUD_DATA` | (where the data directory is; default: the installation's, else `./data`) |
| `serve --bind <ip>` | `NANOCLOUD_BIND` | `bind` |
| `serve --port <n>`, `-p` | `NANOCLOUD_PORT` | `port` |
| `serve --storage-dir <dir>` | `NANOCLOUD_STORAGE_DIR` | `storage_dir` |
| `serve --new-file-mode <mode>` | `NANOCLOUD_NEW_FILE_MODE` | `new_file_mode` |
| `serve --new-dir-mode <mode>` | `NANOCLOUD_NEW_DIR_MODE` | `new_dir_mode` |

A relative `--storage-dir` is relative to the directory you run the command
in, as you would expect on a command line. In `config.toml` it is relative
to the data directory, so the data directory can be moved as a whole.

Further environment variables:

| Variable | Meaning |
|---|---|
| `RUST_LOG` | Log detail: a level (`error`, `warn`, `info`, `debug`, `trace`, `off`) or `target=level` pairs separated by commas, e.g. `debug` or `nanocloud=debug,tower_http=debug`. The default, also used for an empty or invalid value, is `nanocloud=info,tower_http=info`. |
| `NANOCLOUD_INSTALL` | `docker` in the container image: `nanocloud update` then explains how to update the image instead of replacing the binary. |
| `NANOCLOUD_RELEASES_URL` | Where `nanocloud update` looks for releases instead of GitHub (for testing, or a mirror). |

## Runtime settings

Change these in the admin console (☰ → Admin → Access & settings). Changes apply
from the next request and are recorded in the audit log.

| Setting | Default | Meaning |
|---|---|---|
| Read-only | off | Nobody but administrators can change anything in the storage. A safety switch, for example while a disk is being moved. |
| Public access | off | Visitors without an account can browse and download. |
| Public permissions | none | What visitors may do besides browsing: upload, rename, move, delete. |
| Default permissions for new accounts | upload | Preselected when you create an account. You can choose others for each account. |
| Largest upload | no limit | Larger files are refused before any data is sent. Without a limit, the free disk space is the limit. |
| Unfinished uploads kept for | 24 hours | Uploads that received nothing for this long (1 to 720 hours) are cancelled and their partial files deleted at the next clean-up, at most a day later. Until that clean-up an interrupted upload can be resumed. |
| Download speed limit (total) | no limit | All downloads together, in bytes per second. |
| Download speed limit (each) | no limit | Each download on its own. |
| Thumbnails | on | Photos (JPEG, PNG, GIF, WebP) show a small preview in the grid view. Making them takes CPU time, at the lowest priority. Turn this off on very slow hardware. |
| Keep the audit log for | 90 days | 0 keeps it forever (at most 3650). |
| Check for updates | on | Whether the Info dialog may ask GitHub for a newer release. It only asks when you open the dialog. NanoCloud makes no other outgoing request. |

### Accounts and permissions

There are two kinds of accounts:

- **Administrators** can do everything, also while the storage is
  read-only. Only they see hidden items: names starting with a dot, such
  as `.git`.
- **Users** can always browse and download. Each one also has their own
  set of permissions: **upload** (which includes creating folders),
  **rename**, **move** and **delete**.

Public visitors, when public access is on, get the public permissions.

## Keeping the files on another disk

Point `storage_dir` at the folder, for example on a USB disk mounted at
`/mnt/usb`:

```toml
storage_dir = "/mnt/usb/media"
```

The folder must be writable by the user NanoCloud runs as. NanoCloud
creates it if it does not exist. The data directory must not be inside the
storage folder; otherwise the database would be listed as a file, so
NanoCloud refuses to start that way.

Files you add to the folder by other means (SMB, rsync, scp, a file
manager) appear in NanoCloud right away; there is no index to rebuild.
Copy them in as the NanoCloud user, or make sure that user can write
them, so they can also be renamed and deleted through NanoCloud. To share
the folder with other programs (an FTP server, a downloader, an older
NanoCloud), see [STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md);
`nanocloud doctor` lists the items NanoCloud cannot change.

### With the systemd service

The service is hardened: it may write only to its data directory and the
storage folder chosen at installation (`ReadWritePaths=` in the unit).
When you change `storage_dir` later, the service fails to start with
`Read-only file system` until you allow the new folder, too. `nanocloud
doctor` checks this. Add an override:

```sh
sudo systemctl edit nanocloud
```

```ini
[Service]
ReadWritePaths=/mnt/usb/media
# Only for a folder under /home:
# ProtectHome=no

[Unit]
# Wait for the disk at boot (if it is in /etc/fstab):
RequiresMountsFor=/mnt/usb
```

Give the service user the folder, then restart:

```sh
sudo mkdir -p /mnt/usb/media
sudo chown -R nanocloud:nanocloud /mnt/usb/media
sudo systemctl restart nanocloud
```

(Alternatively, when other programs use the folder too, share a group
instead of changing the owner: see
[STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md).) `systemctl edit` keeps the override in
`/etc/systemd/system/nanocloud.service.d/`, so reinstalling or updating
NanoCloud does not undo it.

### With Docker

Mount the folder as `/data/storage`, and keep the data in a host folder
too, both owned by the user given with `--user`. See
[QUICK_START.md](QUICK_START.md#docker).

## A port below 1024

To listen on port 80 directly (rather than behind a reverse proxy), the
systemd service needs one capability. In `sudo systemctl edit nanocloud`:

```ini
[Service]
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
```

Then set `port = 80` in `config.toml`. With Docker, publish the port
instead: `-p 80:8080`.

## Maintenance commands

| Command | What it does |
|---|---|
| `nanocloud admin reset-password [--user <name>]` | New password for an administrator (printed, or read with `--password-stdin`); logs out all their sessions. |
| `nanocloud admin create --user <name>` | Creates another administrator. |
| `nanocloud admin setup-token` | A new first-run setup link, while no administrator exists. |
| `nanocloud user list` | Lists the accounts. |
| `nanocloud backup [file]` | The database and `config.toml` in one `.zip` file; safe while the server runs. |
| `nanocloud migrate --status` | The schema version and its history. NanoCloud upgrades the schema by itself on start, after taking a backup. |
| `nanocloud health` | Exit code 0 if the server on this machine answers (for an optional Docker health check). |
| `nanocloud update` | Updates the binary to the newest release. See `nanocloud update --help`. |
| `nanocloud doctor` | Lists the items in the storage NanoCloud cannot change (owner, permissions), with advice; changes nothing. Run it as NanoCloud's user. See [CLI.md](CLI.md#doctor). |

On a systemd install, run it with `sudo` (it finds the data directory
itself):

```sh
sudo nanocloud admin reset-password
```

With Docker, run it inside the container:

```sh
docker exec -it nanocloud /nanocloud admin reset-password
```
