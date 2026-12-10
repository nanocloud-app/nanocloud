# Command-line reference

```
nanocloud [--data <DIR>] <COMMAND> [OPTIONS]
```

Run `nanocloud --help` or `nanocloud <command> --help` for the built-in help,
and `nanocloud --version` for the version.

| Group | Commands |
|-------|----------|
| Run | [`serve`](#serve), [`health`](#health) |
| Maintain | [`migrate`](#migrate), [`backup`](#backup), [`update`](#update) |
| Accounts | [`admin`](#admin), [`user`](#user) |

## Global option

| Option | Environment | Default | Description |
|--------|-------------|---------|-------------|
| `--data <DIR>` | `NANOCLOUD_DATA` | `data` | Data directory: database, `config.toml`, backups and (by default) the storage. Works with every command. |

Maintenance commands (`migrate`, `backup`, `admin`, `user`) never create a
database. If they report "no database found", you most likely need the right
`--data` directory.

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

These override `config.toml` (see [CONFIGURATION.md](CONFIGURATION.md)).

```sh
nanocloud serve                                    # defaults
nanocloud serve --port 9000                        # another port
nanocloud --data /srv/nc serve --bind 127.0.0.1    # behind a reverse proxy
nanocloud serve --storage-dir /mnt/disk/files      # store files elsewhere
RUST_LOG=debug nanocloud serve                     # verbose logging
```

### health

Check that the server on this machine answers (`GET /healthz`). Meant for
Docker `HEALTHCHECK` and monitoring scripts. Exit code `0` if healthy,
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

Write a consistent copy of the database to a file. Safe while the server is
running. Only the database is copied, **not** the files in the storage
directory.

| Argument | Description |
|----------|-------------|
| `<FILE>` | Where to write the backup. Must not exist yet. |

```sh
nanocloud backup /backups/nanocloud-$(date +%F).db
```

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
| `NANOCLOUD_BIND`, `NANOCLOUD_PORT`, `NANOCLOUD_STORAGE_DIR` | `serve` (`NANOCLOUD_PORT` also `health`) | Same as the matching options |
| `NANOCLOUD_RELEASES_URL` | `update` | Alternative release source |
| `NANOCLOUD_INSTALL` | `update` | `docker` makes `update` print image-update instructions |
| `RUST_LOG` | all | Log level, e.g. `debug` or `nanocloud=trace` |

Precedence: command-line option, then environment variable, then
`config.toml`, then the built-in default.
