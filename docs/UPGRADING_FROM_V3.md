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
- **Your settings:** `nanocloud import-v3-config` carries them over from
  `config/local.php`. Or you set them by hand, using the
  [table below](#the-v3-settings-in-v4).
- **Unfinished uploads** from v3 cannot be resumed in v4. Let them finish
  first, or start them again afterwards.
- **v3 is not touched.** The upgrade only reads from the v3 folder, so you
  can go back by starting the web server again.

## 1. Install v4

Use any method from [QUICK_START.md](QUICK_START.md). The installer
script is the simplest on a Raspberry Pi or a Linux server:

```sh
curl -fsSL https://raw.githubusercontent.com/souvikranju/nanocloud/main/packaging/install.sh | sudo sh
```

v4 listens on port 8080. If v3's web server already uses that port, set
another one for now, e.g. `port = 8081` in `/var/lib/nanocloud/config.toml`,
then `sudo systemctl restart nanocloud`.

Open the setup link from the log (`journalctl -u nanocloud`) and create
the administrator account.

## 2. Carry the settings over

Look first; this changes nothing:

```sh
sudo nanocloud --data /var/lib/nanocloud import-v3-config \
    /var/www/nanocloud/config/local.php --dry-run
```

(Use the path of your v3 folder.) The command reads the file; it does not
run it. It shows what becomes of each line:

```
/var/www/nanocloud/config/local.php:
  line 18: $STORAGE_ROOT = '/mnt/usb/nanocloud';
    → config.toml: storage_dir = "/mnt/usb/nanocloud"
  line 23: $DOWNLOAD_RATE_LIMIT_MB = 10;
    → each download at most 10 MB/s
  line 35: $FILE_PERMISSIONS = 0664;
    – v4 creates files and folders with the default permissions of the user it runs as (its umask)
```

`→` is imported, `–` is not needed in v4, and `!` could not be read (a
line that computes its value, for example). Carry a `!` line over by
hand.

If it looks right, run it again without `--dry-run`:

```sh
sudo nanocloud --data /var/lib/nanocloud import-v3-config \
    /var/www/nanocloud/config/local.php
```

If `local.php` does not set `$STORAGE_ROOT`, the files are in v3's own
`storage/` folder. The command then prints the line to add to
`config.toml`:

```toml
storage_dir = "/var/www/nanocloud/storage"
```

No `local.php` at all? Then v3 ran with its defaults: add just that line.

## 3. Let v4 write to the files

v3's files usually belong to the web server's user (`www-data`), and v4
runs as `nanocloud`. Give the folder to v4, which from now on is the only
program that writes to it:

```sh
sudo chown -R nanocloud:nanocloud /var/www/nanocloud/storage
```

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

`import-v3-config` turns read-only mode on if v3 had `$READ_ONLY = true`.
For each operation v3 had switched off (`$UPLOAD_ENABLED = false`, ...),
it removes the permission from the public permissions and from the
default for new accounts.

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

| v3 (`config/local.php`) | v4 |
|---|---|
| `$STORAGE_ROOT` | `storage_dir` in `config.toml` |
| `$DOWNLOAD_RATE_LIMIT_MB` | Admin → Access & settings → "Each download" (v3 limited each download separately). v4 can also limit all downloads together. |
| `$CHUNK_STALE_HOURS` | Admin → Access & settings → "Remove unfinished uploads after" (1 to 720 hours; v4's default is 24, v3's was 2) |
| `$READ_ONLY` | Admin → Access & settings → read-only. Administrators can still make changes. |
| `$UPLOAD_ENABLED`, `$DELETE_ENABLED`, `$RENAME_ENABLED`, `$MOVE_ENABLED` | Permissions per account, and for public visitors. |
| `$DIR_PERMISSIONS`, `$FILE_PERMISSIONS` | Not needed: new files get the default permissions of the user NanoCloud runs as. Set `UMask=` in the systemd unit to change them (the service uses `0027`). |
| `$FILE_OWNER`, `$FILE_GROUP` | Not needed: files belong to the user NanoCloud runs as. |
| `$CHUNK_TEMP_DIR` | Not needed: unfinished uploads are kept in `.nanocloud/` inside the storage folder, on the same disk, so finishing an upload never copies the file. |

## What changed

New in v4:

- Accounts with permissions, an admin console, an audit log, and
  optional public access.
- One binary for Linux (x86_64, 64-bit and 32-bit ARM), macOS and
  Windows, plus a Docker image. No PHP, no web server.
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
