# Quick start

NanoCloud is one program, `nanocloud`, with no other dependencies. Pick
one way to run it:

| | Best for | Updates |
|---|---|---|
| [Installer script](#linux-or-macos-installer) | Raspberry Pi, Linux servers (optional autostart service, no root needed) | `nanocloud update` |
| [Docker](#docker) | Machines that already run containers | `docker compose pull && docker compose up -d` |
| [Windows installer](#windows-installer) | Windows PCs and servers (optional autostart task) | `nanocloud update` |
| [Plain binary](#plain-binary) | Trying it out, custom setups | `nanocloud update` |

Then [finish the setup](#first-start-create-the-administrator) in the browser.

## Linux or macOS: installer

```sh
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh | sh
```

No `sudo` is needed. The script asks, and Enter accepts the default shown:

1. If NanoCloud is already installed, it shows where and which version, and
   points you to `nanocloud update`.
2. **Autostart.** Start NanoCloud automatically? If you answer yes and are
   not root, you can restart the installer with `sudo` for a system-wide
   service that starts at boot, or install a service of your own (systemd
   `--user` on Linux, a LaunchAgent on macOS) that starts when you log in.
   On Linux, an administrator can make it start at boot too with
   `sudo loginctl enable-linger <user>`.
3. Where to put the binary (`~/.local/bin`, or `/usr/local/bin` as root).
4. The data directory (`~/.local/share/nanocloud`, or `/var/lib/nanocloud`
   as root).
5. The storage directory for your files (`<data>/storage`).
6. The port. Port 80 is the default if this user can listen on it;
   otherwise the installer says so and suggests 8080, 9000 and so on.
7. Only for the system service, when the storage folder already has files
   (from an FTP server, NanoCloud v3, ...): whether NanoCloud runs as its
   own user, shares the folder's group, or runs as the folder's owner.
   Existing files are not changed. See
   [STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md#linux-installer-options).

It then downloads the release for your machine (64-bit ARM and x64 on
Linux, Apple silicon Macs), checks it against the release's
`SHA256SUMS`, installs it, writes `config.toml` with your answers, sets up
the service and starts it. A record of what it did is kept in
`~/.config/nanocloud/install.env` (`/etc/nanocloud/install.env` as root).

Every question has an option, so it also runs unattended. Options go after
`sh -s --`:

```sh
curl -fsSL …/install.sh | sh -s -- --yes                        # all defaults
curl -fsSL …/install.sh | sh -s -- --version 4.0.0              # a given release
curl -fsSL …/install.sh | sh -s -- --port 9000 --no-autostart
curl -fsSL …/install.sh | sh -s -- --bin-dir ~/bin --data-dir ~/nc --storage-dir /mnt/disk/files
curl -fsSL …/install.sh | sudo sh -s -- --autostart --yes       # system service
curl -fsSL …/install.sh | sudo sh -s -- --autostart --storage-dir /srv/ftp --shared --service-group ftp
```

`--shared`, `--service-user`, `--service-group` and `--fix-permissions`
decide who owns the files; see
[STORAGE_PERMISSIONS.md](STORAGE_PERMISSIONS.md#linux-installer-options).

Without a terminal the defaults are used. `--force` installs even when
NanoCloud is already there.

**The setup link of the first start:** the installer prints it. With a service it is also in the log
(`journalctl -u nanocloud`, or `journalctl --user -u nanocloud` for a user
service; on macOS `<data>/nanocloud.log`).

Your files go in `<data>/storage` unless you choose another folder. To keep them on another disk, see
[CONFIGURATION.md](CONFIGURATION.md#keeping-the-files-on-another-disk).

### Uninstalling

```sh
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/uninstall.sh | sh
```

(with `sudo` for a system-wide installation). It reads the installer's record
(`install.env`), stops and removes the service and deletes the binary. Your
data (accounts, database, `config.toml`) and your files are **kept** unless you
answer yes to the separate questions, or pass `--remove-data` and
`--remove-files`. `--yes` asks nothing and keeps both unless those options are
given.

## Windows: installer

In PowerShell (no Administrator rights needed):

```powershell
irm https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.ps1 | iex
```

It asks the same questions as the Linux installer (Enter accepts the
default): autostart first, then the binary, data and storage folders and the
port. Defaults are `%LOCALAPPDATA%\Programs\NanoCloud` for the program and
`%LOCALAPPDATA%\NanoCloud\data` for the data; as Administrator,
`C:\Program Files\NanoCloud` and `C:\ProgramData\NanoCloud\data`. It also
offers to add the program folder to your `PATH`.

Autostart is a Scheduled Task named `NanoCloud`: it starts NanoCloud when you
log on, or at boot (as `SYSTEM`) when the installer runs as Administrator.
The server's output, including the first-start setup link, is in
`nanocloud.log` in the data folder.

Options need the script block form:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.ps1))) -Yes -Port 9000 -NoAutostart
```

(`-Version`, `-BinDir`, `-DataDir`, `-StorageDir`, `-Port`, `-Autostart`,
`-NoAutostart`, `-Yes`, `-Force`). To uninstall, use `packaging/uninstall.ps1`
the same way; it keeps your data and files unless you answer yes to the
questions or pass `-RemoveData` and `-RemoveFiles`.

## Docker

```sh
docker run -d --name nanocloud --restart unless-stopped \
    -p 8080:8080 -v nanocloud-data:/data \
    souvikranju/nanocloud:latest
docker logs nanocloud        # the setup link
```

With Compose, use [`packaging/docker-compose.yml`](https://github.com/nanocloud-app/nanocloud/blob/main/packaging/docker-compose.yml):

```sh
docker compose up -d
docker compose logs nanocloud
```

- **Images:** linux/amd64 and linux/arm64 (Raspberry Pi 3 and later on a 64-bit OS).
- **Size:** about 10 MB. The image holds only the static binary.
- **User:** the server runs as user `10001`.
- **Data:** everything NanoCloud keeps is in the `/data` volume: the
  database, `config.toml`, backups and, by default, the files.

To serve a folder of the host (a USB disk, say), mount it as the storage,
and keep the data in a host folder too:

```sh
mkdir -p ~/nanocloud-data
docker run -d --name nanocloud -p 8080:8080 \
    -v ~/nanocloud-data:/data -v /mnt/usb/media:/data/storage \
    --user "$(id -u):$(id -g)" \
    souvikranju/nanocloud:latest
```

`--user` makes the server run as you, the owner of both folders, so it
can write to them. (A named volume like `nanocloud-data` belongs to the
image's user `10001`, and the server could not write to it as you.)

## Plain binary

Download the archive for your platform from the
[releases page](https://github.com/nanocloud-app/nanocloud/releases): a
`.tar.gz`, or a `.zip` for Windows. Unpack it and run:

```sh
./nanocloud serve
```

Data goes into `./data` (next to where you run it), and the server listens
on port 8080 on all network interfaces. To change that:

```sh
./nanocloud --data /srv/nanocloud serve --port 9000
./nanocloud serve --bind 127.0.0.1             # this machine only
./nanocloud serve --storage-dir /mnt/usb/media # files on another disk
```

Stop it with Ctrl-C. It finishes the requests in progress first, for at most 8 seconds.

## First start: create the administrator

On the first start NanoCloud prints a one-time setup link:

```
First-run setup: open this link to create the administrator account.
Keep it private: whoever opens it first can claim this server.
  http://localhost:8080/setup?token=3f9c…
  http://192.168.1.20:8080/setup?token=3f9c…
```

Open it, choose a username and a password (at least 8 characters), and you
are logged in as the administrator. Lost the link? Get a new one (with
`sudo` for a system-wide installation; a plain binary also needs the
`--data` it was started with):

```sh
nanocloud admin setup-token
```

Or skip the browser and create the administrator from the command line:

```sh
nanocloud admin create --user alice
```

## Next steps

- **Add accounts** for your family or team: in the admin console
  (☰ → Admin → Users). Each account has its own permissions:
  upload, rename, move and delete. Everyone who can log in can browse
  and download.
- **Public access**: let visitors browse without an account (Admin → Access & settings).
- **Add files** through the browser (drag and drop, folders too), or copy
  them straight into the storage folder over SMB, scp or rsync. NanoCloud
  shows them at once.
- **Use HTTPS** before you expose NanoCloud to the internet: see [HTTPS.md](HTTPS.md).
- **Coming from v3?** See [UPGRADING_FROM_V3.md](UPGRADING_FROM_V3.md).
- **Find your way around faster** with the
  [keyboard shortcuts and gestures](#keyboard-shortcuts-and-gestures).
- **Something wrong?** See [TROUBLESHOOTING.md](TROUBLESHOOTING.md).

## Keyboard shortcuts and gestures

Press **F1** inside NanoCloud to see these in the app.

### Keyboard

| Shortcut | Action |
|----------|--------|
| `Ctrl/Cmd + U` | Open the upload dialog |
| `Ctrl/Cmd + A` | Select all items |
| `Ctrl/Cmd + Click` | Toggle the selection of an item |
| `Shift + Click` | Select a range |
| `F5` or `Ctrl/Cmd + R` | Refresh the listing |
| `Delete` | Delete the selected items |
| `Backspace` | Go up one folder (clears the selection first) |
| `F2` | Rename the selected item |
| `Escape` | Deselect all / close dialogs |
| `F1` | Info and help |

### Mouse and touch

| Action | Result |
|--------|--------|
| Back / Forward (browser, mouse buttons, swipe back) | Go to the previous / next folder |
| Right-click, or press and hold a selected item | Context menu |
| Press and hold an unselected item (500 ms) | Start selecting |
| Tap while items are selected | Toggle the selection |
| Drag files or folders onto the page | Upload them |

### Viewer

Photos, videos, music and text files open in a viewer over the folder.
Its bar downloads, opens in a new tab, shares, renames, moves or deletes
the file shown; on narrow screens some of these are under **⋯**. Other
files (PDFs, archives) open in the browser as before. A video or song
the browser can't play (an MKV in Safari, for one) offers a download
instead. A viewer has its own address, so it can be bookmarked or shared
with someone who has access.

| Key or gesture | Action |
|----------------|--------|
| `←` / `→`, or swipe right / left | Previous / next file in the folder |
| `Home` / `End` | First / last file |
| Double-click or double-tap a photo | Zoom in or out (drag or scroll to pan) |
| Pinch | Zoom (touch screens) |
| Tap | Show or hide the bar |
| Line-wrap button | Wrap long lines of a text file |
| `Escape`, browser back or swipe back | Close the viewer |
