# Command-line reference

```
nanocloud [--data <DIR>] <COMMAND> [OPTIONS]
```

Run `nanocloud --help` or `nanocloud <command> --help` for the built-in help,
and `nanocloud --version` for the version.

| Group | Commands |
|-------|----------|
| Run | [`serve`](#serve), [`health`](#health) |
| Maintain | [`migrate`](#migrate), [`backup`](#backup), [`restore`](#restore), [`update`](#update), [`doctor`](#doctor) |
| Accounts | [`admin`](#admin), [`user`](#user) |

## Global option

| Option | Environment | Default | Description |
|--------|-------------|---------|-------------|
| `--data <DIR>` | `NANOCLOUD_DATA` | the installation's, else `data` | Data directory: database, `config.toml`, backups and (by default) the storage. Works with every command. |

Every command finds the data directory the same way; the first that
applies wins:

1. `--data <DIR>`, or the `NANOCLOUD_DATA` environment variable. The
   systemd service and the Docker image set it, so `docker exec nanocloud
   /nanocloud …` finds `/data`.
2. The installation record, `install.env`, written by the installer:
   `~/.config/nanocloud/install.env` (`$XDG_CONFIG_HOME/nanocloud`) for a
   user installation, then `/etc/nanocloud/install.env` for a system-wide
   one; on Windows `%APPDATA%\nanocloud\install.env`, then
   `%ProgramData%\nanocloud\install.env`. Its `DATA_DIR` is the data
   directory. So after an installation, `nanocloud user list` works from any
   directory, and after a reboot or an update too.
3. `./data`, relative to the current directory, when NanoCloud was never
   installed (a plain binary).

The storage folder and the other settings then come from that directory's
`config.toml`. `serve` and `doctor` print the data directory they use and
where it came from. If you move the data directory of an installation,
correct `DATA_DIR` in `install.env` (or pass `--data`).

Maintenance commands (`migrate`, `backup`, `admin`, `user`) never create a
database. If they report "no database found", the message says which data
directory was used and why. If they report "permission denied", run them as
NanoCloud's user, as the message shows (`sudo -u nanocloud nanocloud user
list`), or with `sudo`.

Unless noted, commands exit with `0` on success and `1` on error. Usage
errors exit with `2`.

---

## Run

### serve

Start the web server. On first run it creates the data directory, the
database and a commented `config.toml`.

| Option | Environment | Default | Description |
|--------|-------------|---------|-------------|
| `--bind <IP>` | `NANOCLOUD_BIND` | `0.0.0.0` | Address to listen on. Use `127.0.0.1` for local connections only. |
| `-p`, `--port <PORT>` | `NANOCLOUD_PORT` | `8080` | TCP port. |
| `--storage-dir <DIR>` | `NANOCLOUD_STORAGE_DIR` | `<data>/storage` | The shared storage directory. |
| `--new-file-mode <MODE>` | `NANOCLOUD_NEW_FILE_MODE` | `system` | Permissions of new files: an octal mode such as `0664`, or `system` (the umask or default ACL decides). Linux and macOS; ignored on Windows. |
| `--new-dir-mode <MODE>` | `NANOCLOUD_NEW_DIR_MODE` | `system` | Permissions of new folders, such as `0775`, or `system`. Linux and macOS; ignored on Windows. |

These override `config.toml` (see [CONFIGURATION.md](CONFIGURATION.md)).
The two modes are explained, with examples, in
[STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md). At start-up the server
prints them, and warns when it cannot change some items at the top of the
storage (run [`doctor`](#doctor) for the details).

```sh
nanocloud serve                                    # defaults
nanocloud serve --port 9000                        # another port
nanocloud --data /srv/nc serve --bind 127.0.0.1    # behind a reverse proxy
nanocloud serve --storage-dir /mnt/disk/files      # store files elsewhere
nanocloud serve --new-file-mode 0664 --new-dir-mode 0775   # group-writable
RUST_LOG=debug nanocloud serve                     # verbose logging
```

### health

Check that the server on this machine answers (`GET /healthz`). Meant for
an optional Docker health check and monitoring scripts. Exit code `0` if healthy,
`1` otherwise.

| Option | Environment | Default | Description |
|--------|-------------|---------|-------------|
| `-p`, `--port <PORT>` | `NANOCLOUD_PORT` | port in `config.toml`, else `8080` | Port to probe. |
| `--timeout <SECONDS>` | | `5` | How long to wait for an answer. |

```sh
nanocloud health
nanocloud health --port 9000 --timeout 2 || echo "server down"
```

---

## Maintain

### migrate

Show or apply database schema migrations. Without options it applies any
pending migrations (taking a backup of the previous version first). The
server also does this on start-up.

| Option | Description |
|--------|-------------|
| `--status` | Show the schema version and migration history; change nothing. |
| `--dry-run` | List the migrations that would be applied; change nothing. |

`--status` and `--dry-run` cannot be combined.

```sh
nanocloud migrate --status
nanocloud migrate --dry-run
nanocloud migrate
```

### backup

Back up the database and `config.toml` into one `.zip` file. Safe while the
server is running: the database is copied from a consistent snapshot. The
files in the storage directory are **not** included; they are plain files,
so back them up with any tool.

| Argument | Description |
|----------|-------------|
| `[FILE]` | Where to write the backup. Must not exist yet. Default: `backups/nanocloud-backup-<time>.zip` in the data directory, e.g. `nanocloud-backup-20261223T101500Z.zip` (UTC). |

```sh
nanocloud backup
nanocloud backup /backups/nanocloud-$(date +%F).zip
```

The archive holds `nanocloud.db`, `config.toml` (if the data directory has
one) and `manifest.json`: the NanoCloud and schema versions, the platform,
when and by whom the backup was made, the data and storage directories, and
the size and SHA-256 checksum of each file. On Linux and macOS only its
owner may read it. Keep it private: it contains the accounts (passwords
only as Argon2 hashes) and the audit log, with IP addresses.

Backups made this way are never deleted automatically, not even in
`backups/`. Up to NanoCloud 4.0, this command wrote a bare database file
instead.

### restore

Restore a backup made by `backup`, or one of the automatic database
snapshots in `backups/` (`pre-migration-…db`, `pre-update-…db`, which hold
the database only). NanoCloud must be stopped. The data directory may be
new and empty: on a new machine, restore first, then start NanoCloud.
An administrator can also restore the database, but not `config.toml`,
while NanoCloud runs, over the [HTTP API](API.md#backups): the server then
restarts itself to apply it.

| Argument / option | Description |
|-------------------|-------------|
| `<FILE>` | The backup: a `.zip` or a `.db` file. |
| `--check` | Check the backup and show what a restore would do; change nothing. Works while NanoCloud runs. |
| `--keep-config` | Restore the database only, and keep the current `config.toml`. |
| `-y`, `--yes` | Do not ask for confirmation. |

```sh
nanocloud restore --check /backups/nanocloud-2026-12-07.zip
sudo systemctl stop nanocloud
sudo nanocloud restore /backups/nanocloud-2026-12-07.zip
sudo systemctl start nanocloud
```

Before asking, it checks the whole backup without changing anything: the
archive against its manifest, the database's integrity, its upgrade to this
version's schema (an older backup is upgraded; one from a newer NanoCloud
is refused), and the backup's `config.toml`. It then shows what it found:

```text
Backup          : /backups/nanocloud-2026-12-07.zip
Made            : 2026-12-07 10:15:00 UTC by NanoCloud 4.1.0 (linux-x64)
Database schema : 2
config.toml     : replaced by the backup's
Storage         : /srv/nanocloud/files
Restore into    : /var/lib/nanocloud (from /etc/nanocloud/install.env)
Warning: The backup comes from the data directory /home/pi/nanocloud, not /var/lib/nanocloud.
```

The warnings, each worth checking before going ahead:

| Warning | Meaning |
|---------|---------|
| `The backup was made on <platform> and this is <platform>: check the paths in config.toml.` | Another operating system: paths in `config.toml`, such as `storage_dir`, may not exist here. |
| `The backup comes from the data directory <dir>, not <dir>.` | The backup is from another data directory or machine. |
| `The backup's storage folder was <dir>; after the restore it is <dir>.` | The files must be at the new place (a relative or default `storage_dir` moves with the data directory). |
| `The storage folder <dir> does not exist, so NanoCloud would start with an empty one. Copy the files there first, or set storage_dir in config.toml.` | The storage is not part of the backup; restore it separately. |
| `<dir>/config.toml is replaced, and not backed up: there is no database to back up with it.` | A data directory with a `config.toml` but no database. |

After `Replace the database and config.toml in <dir>? [y/N]`, it:

1. ends every session in the restored database (everyone logs in again)
   and every unfinished upload, and records `backup.restore` in its audit
   log;
2. backs up what it replaces to `backups/pre-restore-<time>.zip` (the
   newest `backups_to_keep` of these are kept), and prints where;
3. moves the restored files into place; if a move fails, the previous ones
   are put back.

Run as root (`sudo`), it gives the restored files the owner of the data
directory, so the service can still open them. The files in the storage
are not touched.

| Exit code | Meaning |
|-----------|---------|
| `0` | Restored (with `--check`: the backup can be restored). |
| `1` | Error; the current database and `config.toml` are as they were. |
| `4` | Cancelled; nothing was changed. Without a terminal to ask on, the answer is no unless `--yes` is given. |

Errors it reports:

| Message | Meaning |
|---------|---------|
| `NanoCloud is running on the data directory <dir>.` | Stop it first (the message shows how for a systemd service). |
| `<file> is not a NanoCloud backup: <reason>` | Neither a backup archive nor a database file. |
| `<file> needs a newer NanoCloud: …, and this version reads up to schema <N>. Update NanoCloud first.` | The backup is from a newer NanoCloud. |
| `the database in <file> cannot be restored: <reason>` | Damaged, or not a NanoCloud database. |
| `config.toml in the backup is invalid: <reason>` | Fix it after restoring, with `--keep-config`. |
| `<name> in the backup is damaged (its size or checksum does not match)` | The archive was changed or truncated. |

### update

Update the binary to the latest release (binary installs only). Everything
is downloaded and verified (SHA-256) before the installed binary is touched,
and the previous binary is kept as `nanocloud.old`. In Docker it prints how
to pull a new image instead. `nanocloud --update` is an alias for
`nanocloud update`.

| Option | Description |
|--------|-------------|
| `--check` | Only report whether a newer version exists. |
| `-y`, `--yes` | Don't ask: update and restart the systemd service without questions. |
| `--version <VERSION>` | Install this version instead of the newest (older ones too), e.g. `4.0.1`. Cannot be combined with `--rollback`. |
| `--rollback` | Go back to the previous version. Cannot be combined with `--check`. |

Exit codes (for scripts):

| Code | Meaning |
|------|---------|
| `0` | Done, or already up to date |
| `1` | Failed |
| `3` | Update available (`--check`) |
| `4` | Cancelled |
| `5` | Not possible here (Docker) |

```sh
nanocloud update --check          # is there a newer version?
sudo nanocloud update             # guided update
sudo nanocloud update -y          # unattended
sudo nanocloud update --version 4.0.1
sudo nanocloud update --rollback
```

The release source can be changed with `NANOCLOUD_RELEASES_URL` (see
[CONFIGURATION.md](CONFIGURATION.md)).

### doctor

Check that NanoCloud can work with the files in the storage, and say why
not when it cannot. It only reads; nothing is changed. It prints:

- **Process**: the user, groups and umask it runs as.
- **Service** (only for the data directory of an installed system-wide
  systemd service): whether the service's sandbox lets it write to the storage
  folder. With `ProtectSystem=strict` it may write only to the folders in
  `ReadWritePaths=`, and `ProtectHome=yes` hides `/home`. A storage folder
  moved in `config.toml` after the installation needs to be added there;
  the report prints the `systemctl edit` lines to do so. This is a problem
  the item check below cannot see, since `doctor` runs outside the sandbox.
- **Storage**: the owner, group and mode of the storage folder, and notes
  about setgid, sticky and default ACLs.
- **New items**: the permissions new files and folders will get, from
  `new_file_mode` and `new_dir_mode` (or the umask, for `system`).
- **Existing items**: every file or folder NanoCloud cannot fully work with:
  folders it cannot list or write in (so uploads, new folders, rename, move
  and delete inside fail), sticky folders where it may only remove its own
  items, files it cannot read, with the owner and mode of each and how to
  fix it.

The check is made for the user who runs it, so **run it as the user
NanoCloud runs as**. Run as root, everything passes (the report says so).
It reads the same `config.toml` and options as `serve`.

| Option | Environment | Default | Description |
|--------|-------------|---------|-------------|
| `--storage-dir <DIR>` | `NANOCLOUD_STORAGE_DIR` | from `config.toml`, else `<data>/storage` | Storage to check. |
| `--new-file-mode <MODE>` | `NANOCLOUD_NEW_FILE_MODE` | from `config.toml`, else `system` | Show the effect of this file mode. |
| `--new-dir-mode <MODE>` | `NANOCLOUD_NEW_DIR_MODE` | from `config.toml`, else `system` | Show the effect of this folder mode. |
| `--limit <N>` | | `200000` | Stop after checking this many items (the report says it stopped). |
| `--show <N>` | | `20` | List at most this many problems; all are counted. |
| `--top-level` | | | Check only the storage folder and the items directly in it (fast; the same check the server makes at start-up). |

Like every command, `doctor` checks the installation's data directory
unless `--data` names another (see [Global option](#global-option)), so
`sudo -u nanocloud nanocloud doctor` needs no `--data`.

Exit codes (for scripts):

| Code | Meaning |
|------|---------|
| `0` | No problem found |
| `1` | The check failed (e.g. a bad `config.toml`) |
| `3` | Problems found, or the storage folder does not exist |

```sh
sudo -u nanocloud nanocloud doctor               # as the systemd service's user
sudo -u www-data -g ftpusers nanocloud doctor    # as a user and group of your choice
nanocloud doctor                                 # a user installation
nanocloud doctor --top-level                     # quick check
nanocloud doctor --show 200 > report.txt         # list more problems
docker exec nanocloud /nanocloud doctor          # inside the container
```

Example report (shortened):

```
Existing items
  checked:  1284 items
  result:   1 item(s) NanoCloud cannot fully work with:
    Music/Old/  [ftpuser:ftpuser 0755]
        folder is read-only for NanoCloud: uploads, new folders, rename, move and delete inside it fail
```

[STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md) explains each problem and
how to fix it.

---

## Accounts

### admin

Administrator recovery. Run on the machine hosting the data directory.

| Subcommand | Description |
|------------|-------------|
| `admin reset-password` | Set a new password for an administrator and log out all their sessions. |
| `admin create` | Create an administrator account. |
| `admin setup-token` | Print a new first-run setup link (only while no administrator exists). Earlier links stop working. |

Options for `reset-password`:

| Option | Description |
|--------|-------------|
| `--user <NAME>` | Account to reset. May be omitted if there is only one administrator. |
| `--password-stdin` | Read the new password from the first line of standard input instead of generating a random one. |

Options for `create`:

| Option | Description |
|--------|-------------|
| `--user <NAME>` | Username of the new administrator. |
| `--password-stdin` | Read the password from standard input instead of generating one. |

Generated passwords are printed once.

```sh
nanocloud admin reset-password --user alice
echo 'a-long-new-password' | nanocloud admin reset-password --user alice --password-stdin
nanocloud admin create --user bob
nanocloud admin setup-token
```

### user

Inspect user accounts.

| Subcommand | Description |
|------------|-------------|
| `user list` | List all accounts with role, status (active/disabled), permissions and last login. |

```sh
nanocloud user list
```

---

## Environment variables

| Variable | Used by | Purpose |
|----------|---------|---------|
| `NANOCLOUD_DATA` | all | Same as `--data` |
| `XDG_CONFIG_HOME`, `HOME` (`APPDATA`, `ProgramData` on Windows) | all | Where the installation record `install.env` is looked for (see [Global option](#global-option)) |
| `NANOCLOUD_BIND`, `NANOCLOUD_PORT`, `NANOCLOUD_STORAGE_DIR` | `serve` (`NANOCLOUD_PORT` also `health`, `NANOCLOUD_STORAGE_DIR` also `doctor`) | Same as the matching options |
| `NANOCLOUD_NEW_FILE_MODE`, `NANOCLOUD_NEW_DIR_MODE` | `serve`, `doctor` | Same as `--new-file-mode`, `--new-dir-mode` |
| `NANOCLOUD_RELEASES_URL` | `update` | Alternative release source |
| `NANOCLOUD_INSTALL` | `update` | `docker` makes `update` print image-update instructions |
| `RUST_LOG` | all | Log level, e.g. `debug` or `nanocloud=trace` |

Precedence: command-line option, then environment variable, then
`config.toml`, then the built-in default.
