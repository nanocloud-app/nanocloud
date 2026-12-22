# Upgrading from NanoCloud v3

NanoCloud v4 is a new program. It replaces the PHP application and the
web server it needed with a single binary. Your files stay where they are:
v4 serves the same folder, and nothing in it is converted or moved. v3 keeps
no database, so there is nothing else to migrate.

The main difference: **v4 has accounts.** v3 let everyone who could reach
it do everything. v4 asks for a login, unless you allow public access (see
[step 5](#5-decide-who-may-do-what)).

## What you need to know first

- **Your files:** v3 kept them in its `storage/` folder, or in the folder
  set as `$STORAGE_ROOT` in `config/local.php`. v4 is pointed at that same
  folder.
- **Your settings** are copied by hand. There are only a few, and the
  [table below](#the-v3-settings-in-v4) says where each one goes.
- **Unfinished uploads** from v3 cannot be resumed in v4. Let them finish
  first, or start them again afterwards.
- **v3 is not touched.** The upgrade only reads from the v3 folder, so you
  can go back by starting the web server again.
- **Don't use v3's in-app updater** to get v4. Follow the steps below instead.
- **v3's code and documentation** are kept in
  [nanocloud-app/nanocloud_v3](https://github.com/nanocloud-app/nanocloud_v3).
  v3 is no longer developed.

## 1. Install v4

Use any method from [QUICK_START.md](QUICK_START.md). The installer
script is the simplest on a Raspberry Pi or a Linux server:

```sh
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh | sh
```

v4 listens on port 8080. If v3's web server already uses that port, set
another one for now, e.g. `port = 8081` in the `config.toml` of the data directory
(the installer asks for the port and writes it there), then restart NanoCloud.

Open the setup link from the log (`journalctl -u nanocloud`) and create
the administrator account.

## 2. Carry the settings over

Open v3's settings file, `config/local.php` in the v3 folder (for
example `/var/www/nanocloud/config/local.php`). Every line that sets a
`$NAME` there overrides a v3 default. If the file does not exist, v3 ran
with its defaults, and only the storage folder (below) needs setting.

**The storage folder** goes into v4's `config.toml`
(`/var/lib/nanocloud/config.toml` with the installer). If `local.php`
sets `$STORAGE_ROOT`, use that folder:

```php
$STORAGE_ROOT = '/mnt/usb/nanocloud';
```

```toml
storage_dir = "/mnt/usb/nanocloud"
```

Without `$STORAGE_ROOT`, the files are in v3's own `storage/` folder:

```toml
storage_dir = "/var/www/nanocloud/storage"
```

**Everything else** is set in the browser: log in as the administrator
and open ☰ → Admin → **Access & settings**. Use the
[table below](#the-v3-settings-in-v4) for each line of `local.php`. Most
lines need nothing at all in v4. For example, `$DOWNLOAD_RATE_LIMIT_MB = 10;`
becomes 10 in "Each download (MB/s)".

## 3. Let v4 write to the files

v3's files usually belong to the web server's user (`www-data`), and v4
runs as `nanocloud`. v4 can read them, but it can rename, move or delete
an item only in folders it may write to. Choose one way; the installer
asks when the storage folder already has files, and changes nothing
unless you tell it to:

- **v4 is the only program that uses the files from now on.** Give the
  folder to v4:

  ```sh
  sudo chown -R nanocloud:nanocloud /var/www/nanocloud/storage
  ```

  (Or install with `--fix-permissions`, which keeps the owners and makes
  everything writable by the `nanocloud` group.)

- **Other programs still use the files** (v3 during the move, an FTP
  server, a downloader). Share a group instead of changing the owners,
  and let v4 create group-writable items: install with `--shared`, or see
  [STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md#2-sharing-with-an-ftp-server-and-a-downloader-group).

- **Keep the files as they are and run v4 as `www-data`**: install with
  `--service-user www-data`
  ([details](STORAGE_PERMISSIONS.md#4-running-as-the-user-who-owns-the-files)).

Afterwards, `sudo -u nanocloud nanocloud doctor` (or `-u www-data`) lists
anything v4 still cannot change.

The systemd service may write only to its own data directory. Allow the
folder as well:

```sh
sudo systemctl edit nanocloud
```

```ini
[Service]
ReadWritePaths=/var/www/nanocloud/storage
```

(For a folder under `/home`, add `ProtectHome=no`. For a disk mounted at
boot, add `RequiresMountsFor=<mount point>` under `[Unit]`. See
[CONFIGURATION.md](CONFIGURATION.md#keeping-the-files-on-another-disk).)

With Docker, mount the folder as `/data/storage` instead, as shown in
[QUICK_START.md](QUICK_START.md#docker); then the `storage_dir` setting
is not needed.

## 4. Restart and check

```sh
sudo systemctl restart nanocloud
journalctl -u nanocloud -n 20
```

The log shows the storage folder in use. Open NanoCloud: your folders
must be there. If the list is empty, `storage_dir` points at the wrong
folder.

## 5. Decide who may do what

In v3, everyone who could reach NanoCloud could browse, upload, rename,
move and delete. In v4 you choose:

- **Accounts** (☰ → Admin → Users): one per person, each with its own
  permissions (upload, rename, move, delete). Everyone who can log in can
  browse and download.
- **Public access** (☰ → Admin → Access & settings): visitors without an
  account can browse and download, and do what you tick under "Public
  visitors may". To keep v3's behaviour on a trusted home network, turn
  public access on and tick everything.

If v3 had an operation switched off (`$UPLOAD_ENABLED = false`, ...),
leave it unticked under "Public visitors may" and "New users may".

## 6. Retire v3

Once v4 works:

1. Switch v3 off: remove its site from the web server (nginx, Apache,
   lighttpd), or stop the web server if it served only NanoCloud. Then
   v4 can take port 80 or 8080 (see
   [CONFIGURATION.md](CONFIGURATION.md#a-port-below-1024) and
   [HTTPS.md](HTTPS.md)).
2. Old bookmarks still work: `index.php`, `/public/` and v3's download and
   share links (`download.php?path=…&file=…`) lead to the same place in
   v4. Who opens them must be logged in, or public access must be on.
3. Delete v3's temporary upload folder: `/tmp/nanocloud-chunks`, or
   `$CHUNK_TEMP_DIR` if you set one.
4. Keep the v3 folder until you are sure; the files in its `storage/` are
   the ones v4 now serves. If they are not inside the v3 folder, the
   folder can be deleted. PHP can be uninstalled if nothing else needs
   it.

## The v3 settings in v4

The names in quotes are fields under ☰ → Admin → Access & settings.

| v3 (`config/local.php`) | v4 |
|---|---|
| `$STORAGE_ROOT` | `storage_dir` in `config.toml` (see [step 2](#2-carry-the-settings-over)). |
| `$DOWNLOAD_RATE_LIMIT_MB` | "Each download (MB/s)": the same number (v3 limited each download separately). v4 can also limit all downloads together. |
| `$CHUNK_STALE_HOURS` | "Remove unfinished uploads after (hours)": 1 to 720. v4's default is 24, v3's was 2. |
| `$READ_ONLY = true` | Tick "Read-only". Administrators can still make changes. |
| `$UPLOAD_ENABLED`, `$DELETE_ENABLED`, `$RENAME_ENABLED`, `$MOVE_ENABLED` | Permissions per account, and for public visitors (see [step 5](#5-decide-who-may-do-what)). |
| `$DIR_PERMISSIONS`, `$FILE_PERMISSIONS` | `new_dir_mode` and `new_file_mode` in `config.toml`, as strings: `new_dir_mode = "0775"`, `new_file_mode = "0664"`. The default, `"system"`, uses the umask (the service has `UMask=0027`). See [STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md). |
| `$FILE_OWNER`, `$FILE_GROUP` | Files belong to the user and group NanoCloud runs as (`User=` and `Group=` of the service), or to the folder's group when it is setgid. See [STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md). |
| `$CHUNK_TEMP_DIR` | Not needed: unfinished uploads are kept in `.nanocloud/` inside the storage folder, on the same disk, so finishing an upload never copies the file. |

## What changed

New in v4:

- Accounts with permissions, an admin console, an audit log, and
  optional public access.
- One binary for Linux (x64 and 64-bit ARM), macOS (Apple silicon) and
  Windows (x64 and ARM64), plus a Docker image. No PHP, no web server.
- Uploads go straight to their place on the disk, without a merge step.
  They can be resumed from any device, and never overwrite an existing
  file.
- `nanocloud update` replaces v3's in-app updater. It checks the
  download and keeps the previous version for `nanocloud update --rollback`.
  The Info dialog still tells you when a new release is out.

Not in v4.0 (planned for a later release):

- Share links that work without an account (with expiry and password).
  Until then, the links NanoCloud copies work for anyone who can log in,
  or for everyone while public access is on.
- Downloading a folder as a ZIP.
