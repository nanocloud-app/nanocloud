# Storage permissions: sharing the files with other programs

NanoCloud runs as an ordinary user of the operating system, and can do with
the files only what that user may do. Most of the time this needs no
thought: NanoCloud is the only program that writes to its storage folder,
so all the files are its own.

It does need thought when the folder is **shared**: an FTP server
(vsftpd), a download manager (Transmission, qBittorrent, aria2), Samba, a
media server, a sync tool, or NanoCloud v3. Each of these runs as its own
user, and each must be able to change what the others create.

This page explains what NanoCloud needs, the two settings that control the
permissions of new files and folders, and how to set up common
situations. `nanocloud doctor` (see [below](#checking-nanocloud-doctor))
shows what NanoCloud can and cannot change.

- [In short](#in-short)
- [What NanoCloud needs](#what-nanocloud-needs)
- [The settings: `new_file_mode` and `new_dir_mode`](#the-settings-new_file_mode-and-new_dir_mode)
- [Examples](#examples)
- [Linux installer options](#linux-installer-options)
- [Checking: `nanocloud doctor`](#checking-nanocloud-doctor)
- [Fixing existing files](#fixing-existing-files)
- [systemd details](#systemd-details)
- [Questions](#questions)

## In short

| Situation | What to do |
|-----------|------------|
| Only NanoCloud uses the folder | Nothing. The defaults are right. |
| Other programs share the folder | Put the programs in one group and set `new_file_mode = "0664"` and `new_dir_mode = "0775"`. See [example 2](#2-sharing-with-an-ftp-server-and-a-downloader-group). |
| Other programs share the folder, and you want it to work whatever their settings are (Linux) | A default ACL on the folder. See [example 3](#3-default-acls-linux). |
| The files belong to another user, such as v3's `www-data` | Run NanoCloud as that user ([example 4](#4-running-as-the-user-who-owns-the-files)), or give the files to NanoCloud ([example 5](#5-handing-the-files-to-nanocloud)). |
| Docker | `user:` and `group_add:` in the compose file, and the settings as environment variables. See [example 7](#7-docker). |
| macOS | The settings work as on Linux; folders pass their group on by themselves. See [example 8](#8-macos). |
| Windows | Permissions come from the folder's ACL; the settings are ignored. See [example 9](#9-windows). |

NanoCloud **never changes the owner or permissions of existing files**.
The settings apply only to what NanoCloud creates from then on.

## What NanoCloud needs

On Linux and macOS each file and folder has an owner, a group and
permissions for the owner, the group and everyone else (`rwx`). What
matters is mostly the **folders**:

| What NanoCloud does | What it needs |
|---------------------|---------------|
| List a folder, open its items | Read and execute (`r-x`) on the folder |
| Download, preview a file | Read (`r--`) on the file |
| Upload a file, create a folder | Write and execute (`-wx`) on the folder it goes into |
| Rename or delete a file or folder | Write and execute on the folder that holds it |
| Move an item | Write and execute on the folder it leaves and the one it goes into; a folder that is moved needs write on itself too |
| Anything in a *sticky* folder (`chmod +t`, mode `1xxx`) | As above, and only for items NanoCloud's user owns |

NanoCloud **never writes into an existing file**: an upload is written to a
temporary file in `.nanocloud/` and then renamed into place. So NanoCloud
can rename, move and delete a file it only may *read*, as long as it may
write to the folder. The same is true the other way round: other programs
can rename and delete NanoCloud's files when they may write to the folder.

So for a folder shared by several programs:

- the **folders** must be writable by every program (usually through a
  shared group),
- the **files** must be readable by every program, and writable by those
  that edit files in place (Samba and FTP do when you overwrite a file;
  NanoCloud does not),
- **new** files and folders, whoever creates them, must get the same
  group and the same permissions. That is the part each program has to be
  told, NanoCloud included.

## The settings: `new_file_mode` and `new_dir_mode`

| Key | Default | Meaning |
|-----|---------|---------|
| `new_file_mode` | `"system"` | Permissions of the files NanoCloud creates (uploads). |
| `new_dir_mode` | `"system"` | Permissions of the folders NanoCloud creates (new folders, folders of a folder upload, the storage folder itself when NanoCloud creates it). |

Each one is either:

- `"system"`: NanoCloud does nothing special, like most programs. The
  operating system decides from the *umask* of the process, or from the
  folder's *default ACL* when it has one. This is the default.
- an octal mode **in quotes**, such as `"0664"` or `"0775"`. NanoCloud sets
  exactly these permissions right after creating the item, whatever the
  umask is.

Write the mode in quotes. `new_file_mode = 0664` (without quotes) is a
decimal number in TOML, so NanoCloud refuses it and asks for quotes. The
`0o` prefix is accepted too (`"0o664"`).

Rules:

- The owner must keep access: a file mode must include `0600` (owner read
  and write) and a folder mode `0700`. NanoCloud refuses to start
  otherwise.
- Only the permission bits (`0` to `0777`) can be set. When a folder has
  the **setgid** bit (`chmod g+s`, see [example 2](#2-sharing-with-an-ftp-server-and-a-downloader-group)),
  new folders inside inherit it from the system, and NanoCloud keeps it.
- Renamed and moved items keep their permissions. Existing items are never
  changed.
- Windows ignores both settings (see [example 9](#9-windows)).

The common values:

| `new_file_mode` | `new_dir_mode` | Who can change new items |
|-----------------|----------------|--------------------------|
| `"0644"` | `"0755"` | NanoCloud; everyone else may only read |
| `"0640"` | `"0750"` | NanoCloud; the group may read, others nothing |
| `"0664"` | `"0775"` | NanoCloud and the group; others may read |
| `"0660"` | `"0770"` | NanoCloud and the group; others nothing |
| `"0600"` | `"0700"` | Only NanoCloud |

What `"system"` gives depends on how NanoCloud runs:

| How NanoCloud runs | Umask | New files / folders with `"system"` |
|--------------------|-------|-------------------------------------|
| systemd service of the Linux installer | `0027` (`UMask=` in the unit) | `0640` / `0750` |
| Docker image | `0022` | `0644` / `0755` |
| In your terminal, or a user service | yours, usually `0022` or `0002` | `0644` / `0755`, or `0664` / `0775` |
| macOS LaunchAgent | `0022` | `0644` / `0755` |
| A folder with a default ACL (Linux) | ignored | what the ACL says |

### Where to set them

In `config.toml` (see [CONFIGURATION.md](CONFIGURATION.md)), then restart
NanoCloud:

```toml
new_file_mode = "0664"
new_dir_mode = "0775"
```

Or on the command line, or as environment variables (handy with Docker).
These win over `config.toml`:

```sh
nanocloud serve --new-file-mode 0664 --new-dir-mode 0775
NANOCLOUD_NEW_FILE_MODE=0664 NANOCLOUD_NEW_DIR_MODE=0775 nanocloud serve
```

At start-up NanoCloud prints the modes it uses (`New files: 0664, new
folders: 0775`). If it cannot set a mode, for example on a filesystem
without Unix permissions (FAT, exFAT, some network shares), it logs one
warning and the items keep what the system gave them.

## Examples

### 1. Only NanoCloud uses the folder

Nothing to do. With the Linux installer, NanoCloud runs as its own user,
`nanocloud`, which owns the storage folder; new files get `0640` and new
folders `0750`. This is the safest setup: no other account can change
the files.

```toml
# config.toml: nothing, or explicitly
new_file_mode = "system"
new_dir_mode = "system"
```

### 2. Sharing with an FTP server and a downloader (group)

The storage is `/srv/media`. vsftpd lets the user `ftpuser` upload, and
Transmission (user `debian-transmission`) downloads into it. All three
programs, NanoCloud included, should be able to rename and delete each
other's files.

**One group for all of them.** Create it and add the users:

```sh
sudo groupadd media
sudo usermod -aG media nanocloud
sudo usermod -aG media ftpuser
sudo usermod -aG media debian-transmission
```

**The folder belongs to the group.** The *setgid* bit (`g+s`) on a folder
makes everything created in it belong to the folder's group, whoever
creates it. Set it on every folder, and make the existing items
group-writable:

```sh
sudo chgrp -R media /srv/media
sudo chmod -R g+rwX /srv/media
sudo find /srv/media -type d -exec chmod g+s {} +
```

(`X` adds execute only to folders and to files that were already
executable.)

**New items are group-writable.** In NanoCloud's `config.toml`:

```toml
new_file_mode = "0664"
new_dir_mode = "0775"
```

**The service runs with the group.** With the installer's systemd service:

```sh
sudo systemctl edit nanocloud
```

```ini
[Service]
SupplementaryGroups=media
# Needed to keep the setgid bit when NanoCloud sets new_dir_mode:
RestrictSUIDSGID=no
# If /srv/media is not the storage chosen at install time:
ReadWritePaths=/srv/media
```

```sh
sudo systemctl restart nanocloud
```

The installer can do all of this for NanoCloud's side:
`sudo sh install.sh --shared --service-group media --storage-dir /srv/media`
(see [installer options](#linux-installer-options)).

**The other programs create group-writable items too.** Each one has its
own setting, usually a umask of `002`:

| Program | Setting |
|---------|---------|
| vsftpd (`/etc/vsftpd.conf`) | `local_umask=002` (and `file_open_mode=0666`, the default) |
| ProFTPD | `Umask 002 002` |
| Pure-FTPd | `--umask 113:002` |
| Samba (share section) | `create mask = 0664`, `directory mask = 2775`, `force group = media` |
| Transmission (`settings.json`, stopped first) | `"umask": "002"` (4.0 and later; older versions take the number `2`) |
| qBittorrent-nox, aria2, rclone, ... as a systemd service | `UMask=0002` in `systemctl edit <service>` |
| Your own scripts, cron jobs | `umask 002` at the top |
| Your shell (for `cp`, `mv`, `scp`) | `umask 002` in `~/.profile` |

Then check NanoCloud's view:

```sh
sudo -u nanocloud nanocloud doctor
```

> [!NOTE]
> A user's new group membership takes effect when the program restarts
> (`systemctl restart ...`), or for your own account, at the next login.

### 3. Default ACLs (Linux)

Example 2 relies on every program using the right umask, which is easy to
miss. A *default ACL* on the folder does not: it gives the group access to
every new item, whatever the creating program's umask is. It needs a
filesystem with ACLs (ext4, XFS, Btrfs, ZFS with `acltype=posixacl`) and
the `acl` package (`setfacl`, `getfacl`).

```sh
sudo groupadd media
sudo usermod -aG media nanocloud            # and the other programs' users
sudo setfacl -R -m g:media:rwX /srv/media   # the existing items
sudo setfacl -R -d -m g:media:rwX /srv/media # the default for new items
```

Keep NanoCloud's settings at `"system"` so the ACL decides:

```toml
new_file_mode = "system"
new_dir_mode = "system"
```

An explicit mode would still work, since on a file with an ACL the group bits
of the mode limit what the ACL entries allow. But `"0640"`, for example,
would take away the group's write access that the ACL gave. `nanocloud
doctor` shows whether the storage folder has a default ACL.

### 4. Running as the user who owns the files

NanoCloud v3 ran in the web server as `www-data`, so its files belong to
`www-data`. If the web server, or other programs running as that user,
still use them, run NanoCloud v4 as `www-data` too. Then all the files are
NanoCloud's own and nothing else changes.

With the installer: `sudo sh install.sh --service-user www-data` (or
answer `3` when it asks how NanoCloud should run). For an installed
service:

```sh
sudo systemctl edit nanocloud
```

```ini
[Service]
User=www-data
Group=www-data
```

```sh
sudo chown -R www-data:www-data /var/lib/nanocloud   # NanoCloud's own data
sudo systemctl restart nanocloud
```

The same works for your own account on a home server (`User=alice`).

The cost: any program running as that user, such as PHP scripts in the web
server, can read NanoCloud's database and change its files. A dedicated
user with a shared group (example 2) keeps them apart.

### 5. Handing the files to NanoCloud

If NanoCloud is the only program that uses the files from now on, for
example after you [upgrade from v3](UPGRADING_FROM_V3.md) and switch v3
off, make NanoCloud's user their owner:

```sh
sudo chown -R nanocloud:nanocloud /var/www/nanocloud/storage
```

Or keep the owners and give the files to NanoCloud's group only, which the
installer does with `--fix-permissions`:

```sh
sudo chgrp -R nanocloud /var/www/nanocloud/storage
sudo chmod -R g+rwX /var/www/nanocloud/storage
sudo find /var/www/nanocloud/storage -type d -exec chmod g+s {} +
```

### 6. A user installation (no root)

Without root, NanoCloud runs as you: the files you create and the ones
NanoCloud creates are all yours. To share them with another account
through a group, set the folder's group to one you are in (`chgrp`), make
it setgid (`chmod g+s`) and set the two modes as in example 2. The
installer writes them with `sh install.sh --shared`.

### 7. Docker

The container runs as user `10001` (the image's user) unless you choose
another with `user:`. For a host folder shared with other programs, run
NanoCloud as the folder's owner or with the shared group, and set the
modes as environment variables:

```yaml
services:
  nanocloud:
    image: souvikranju/nanocloud:latest
    user: "1000:1000"            # the owner of ./data (id -u, id -g)
    group_add:
      - "1500"                   # the shared group's number (getent group media)
    environment:
      NANOCLOUD_NEW_FILE_MODE: "0664"
      NANOCLOUD_NEW_DIR_MODE: "0775"
    volumes:
      - ./data:/data
      - /srv/media:/data/storage
```

```sh
docker run -d --name nanocloud -p 8080:8080 \
  --user 1000:1000 --group-add 1500 \
  -e NANOCLOUD_NEW_FILE_MODE=0664 -e NANOCLOUD_NEW_DIR_MODE=0775 \
  -v ./data:/data -v /srv/media:/data/storage \
  souvikranju/nanocloud:latest
```

The image has no user names, so give numbers. Check inside the container
with `docker exec nanocloud /nanocloud doctor`.

On Docker Desktop (macOS, Windows), a host folder's permissions are
emulated: the container can usually change everything, and the modes have
little effect. Leave them at `"system"` there.

### 8. macOS

Permissions work as on Linux, with two differences:

- **New items always get the group of their folder**, without setgid. To
  share a folder, give it the group (`sudo chgrp -R staff ~/Shared/Media`,
  or a group made in System Settings → Users & Groups) and set the two
  modes so that new items are group-writable:

  ```toml
  new_file_mode = "0664"
  new_dir_mode = "0775"
  ```

- **ACLs** (Finder's Get Info → Sharing & Permissions) are inherited by new
  items, much like Linux default ACLs:

  ```sh
  chmod -R +a "group:staff allow list,add_file,search,delete,add_subdirectory,delete_child,readattr,writeattr,readextattr,writeextattr,readsecurity,file_inherit,directory_inherit" ~/Shared/Media
  ```

  With an ACL like this, keep the modes at `"system"`.

macOS also protects some folders (Desktop, Documents, Downloads, external
and network volumes) with privacy permissions, whatever the Unix
permissions say. If NanoCloud cannot list a folder there, allow it in
System Settings → Privacy & Security → Files and Folders (or Full Disk
Access). For external disks, "Ignore ownership on this volume" in the
disk's Get Info window makes every file yours.

### 9. Windows

Windows has no Unix modes: every file and folder has an ACL, and new items
inherit the ACL of their folder. `new_file_mode` and `new_dir_mode` are
ignored (NanoCloud says so at start-up), and the folder's ACL decides.

To share the storage, give every account that uses it, NanoCloud's
included, *Modify* permission on the folder, inherited by everything in it
(`(OI)(CI)`):

```powershell
icacls D:\Media /grant "Users:(OI)(CI)M" /T
icacls D:\Media /grant "ftpuser:(OI)(CI)M" /T   # the FTP server's account, for example
```

Or in Explorer: the folder's Properties → Security → Edit, choose the
account, tick *Modify*, then Advanced → "Replace all child object
permission entries". Clear the *read-only* attribute where it is set,
since it stops renaming and deleting:

```powershell
attrib -R D:\Media\* /S /D
```

On Windows `nanocloud doctor` checks that the folders can be listed and
reports read-only files; it cannot evaluate the ACLs themselves.

## Linux installer options

`install.sh` asks how NanoCloud should run when you install the system
service (as root) and the storage folder already has items in it:

```
The storage folder already has items in it:
  /srv/media  (owner ftpuser, group media, mode 2775)
How should NanoCloud run? Existing items are not changed.
  1) as its own user 'nanocloud'; other programs keep their files
     (NanoCloud may not be able to rename or delete their items)
  2) as 'nanocloud' with the group 'media': new items are writable by
     the group, for sharing with an FTP server, a downloader, ...
  3) as the owner of the folder, 'ftpuser'
Choose [1]:
```

The options below answer the question without asking (and work with
`--yes`):

| Option | What it does |
|--------|--------------|
| `--shared` | Writes `new_file_mode = "0664"` and `new_dir_mode = "0775"` to `config.toml`. For the system service, it also runs NanoCloud with the group given with `--service-group`, or else the group of the existing storage folder; makes the storage folder setgid when the installer creates it; and turns off `RestrictSUIDSGID`. |
| `--service-user USER` | Runs the service as this existing user instead of `nanocloud`. NanoCloud refuses to run as root. |
| `--service-group GROUP` | Runs the service with this existing group. Default: the user's own group; with `--shared` and an existing storage folder, the folder's group. The `nanocloud` user is added to the group, so `sudo -u nanocloud nanocloud doctor` sees what the service sees. |
| `--fix-permissions` | Makes every existing item in the storage belong to the service's group and be writable by it (`chgrp`, `chmod g+rw`, setgid on folders). Owners do not change, symbolic links are not followed and other disks mounted inside are left alone. It refuses system folders such as `/`, `/home` or `/var/lib` and a storage that contains the data directory. Without this option, existing items are never changed. |

What the installer does in every case:

- The data directory (database, `config.toml`) belongs to the service's
  user. It is `0700` when a group is shared, so the other programs cannot
  read the database.
- The storage folder is given to the service's user **only when the
  installer creates it or it is empty**. An existing folder keeps its
  owner, group and permissions.
- The `nanocloud` user is created only when it does not exist yet. The
  uninstaller removes it only if the installer created it; a user chosen
  with `--service-user` is never removed.
- At the end the installer runs `nanocloud doctor --top-level` as the
  service's user and tells you when NanoCloud cannot change some items.

Examples:

```sh
# The storage is shared with vsftpd through the group 'ftp'
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh \
  | sudo sh -s -- --autostart --storage-dir /srv/ftp --shared --service-group ftp

# NanoCloud v3's storage: run as www-data, change nothing
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh \
  | sudo sh -s -- --autostart --storage-dir /var/www/nanocloud/storage --service-user www-data

# NanoCloud v3's storage, used only by NanoCloud from now on: own user, fix the group
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh \
  | sudo sh -s -- --autostart --storage-dir /var/www/nanocloud/storage --fix-permissions
```

The Windows installer (`install.ps1`) has no such options: on Windows the
folder's ACL decides (see [example 9](#9-windows)).

## Checking: `nanocloud doctor`

`nanocloud doctor` reports who NanoCloud runs as, the storage folder's
owner, mode and ACL, the permissions new items will get, and every item
NanoCloud cannot fully work with, with advice. It changes nothing. Run it
**as NanoCloud's user**, because the check is made for whoever runs it:

```sh
sudo -u nanocloud nanocloud doctor                    # the installer's service
sudo -u www-data -g www-data nanocloud doctor          # another service user
nanocloud --data ~/.local/share/nanocloud doctor      # a user installation
docker exec nanocloud /nanocloud doctor               # Docker
```

```
Storage
  folder:   /srv/media
  owner:    ftpuser (uid 1001), group media (gid 1500)
  mode:     2775 (setgid: new items get the group media)
  ACL:      no default ACL

New items
  files:    0664 (new_file_mode)
  folders:  0775 (new_dir_mode)

Existing items
  checked:  5120 items
  result:   2 item(s) NanoCloud cannot fully work with:
    Movies/Old/  [ftpuser:ftpuser 0755]
        folder is read-only for NanoCloud: uploads, new folders, rename, move and delete inside it fail
    incoming/  [ftpuser:media 1777]
        sticky folder: only the owner of an item can rename, move or delete it
```

The problems it reports:

| Problem | Meaning | Fix |
|---------|---------|-----|
| folder cannot be opened | NanoCloud cannot list it or open its items. | Give the group `r-x` (`chmod g+rx`). |
| folder is read-only for NanoCloud | Uploads, new folders, rename, move and delete inside it fail. | Group-writable folder (`chmod g+rwx`) and the right group (`chgrp`). |
| sticky folder | Only an item's owner may rename, move or delete it there. | Remove the sticky bit (`chmod -t`) unless you want that. |
| file cannot be read | It cannot be downloaded or previewed. | `chmod g+r` and the right group. |
| read-only attribute (Windows) | The file cannot be deleted. | `attrib -R`. |

`--top-level` checks only the storage folder and the items directly in it.
The server makes this same quick check at every start and, when it finds
something, prints:

```
Warning: NanoCloud cannot change 3 item(s) at the top of the storage (owner or permissions).
  Run `nanocloud doctor` for the list and how to fix it.
```

All options are in [CLI.md](CLI.md#doctor).

## Fixing existing files

Run these for the storage folder only, never for `/` or a whole home
folder. Replace `/srv/media` and `media` with your folder and group.

```sh
# Share a group (owners stay)
sudo chgrp -R media /srv/media
sudo chmod -R g+rwX /srv/media
sudo find /srv/media -type d -exec chmod g+s {} +

# Or one owner for everything (when no other program needs the files)
sudo chown -R nanocloud:nanocloud /srv/media

# Or a default ACL (Linux)
sudo setfacl -R -m g:media:rwX /srv/media
sudo setfacl -R -d -m g:media:rwX /srv/media
```

Avoid `chmod -R 777`: it lets every account on the machine change your
files, and with a sticky folder it still does not allow deleting others'
items.

## systemd details

The installer's unit (`/etc/systemd/system/nanocloud.service`) has a few
settings that matter here. Change them with `sudo systemctl edit
nanocloud`, which keeps the change across reinstalls and updates.

| Setting | In the unit | Why it matters |
|---------|-------------|----------------|
| `User=`, `Group=` | `nanocloud` (or what you chose) | Who NanoCloud is. `Group=` sets the main group, so items NanoCloud creates outside setgid folders get it. |
| `SupplementaryGroups=` | not set | Extra groups for the service, besides those in `/etc/group`. |
| `UMask=` | `0027` | What `"system"` gives: `0640` files, `0750` folders. `UMask=0002` gives `0664` / `0775`, the same as setting both modes. |
| `RestrictSUIDSGID=` | `yes` (off with `--shared`) | Forbids setting the setgid bit. NanoCloud then cannot set `new_dir_mode` on folders inside setgid folders, logs a warning and leaves those folders with the mode the umask gave them. Set it to `no` for a shared, setgid storage. |
| `ReadWritePaths=` | data and storage directories | The service may write nowhere else, whatever the permissions say. Add a storage folder chosen later here. |
| `ProtectHome=` | `yes` (`read-only` for folders under `/home`) | For a storage folder under `/home`, use `ProtectHome=no` together with `ReadWritePaths=`. |

## Questions

**Why doesn't NanoCloud just change the owner of the files?**
Only root may change a file's owner, and NanoCloud does not run as root.
It also should not: the other programs that use the folder rely on the
owners as they are.

**Will setting the modes change my existing files?**
No. They apply only to items NanoCloud creates from then on. Use the
commands in [Fixing existing files](#fixing-existing-files) for the others.

**An FTP user cannot delete a file uploaded through NanoCloud.**
The file's folder is not writable for the FTP user. Check that both are in
the same group, that the folder belongs to it, and that NanoCloud creates
group-writable folders (`new_dir_mode = "0775"`). `ls -l` shows the
owner, group and mode.

**NanoCloud cannot delete a file uploaded over FTP.**
Same thing the other way round: the FTP server created a folder that is
not group-writable. Set its umask to `002` ([example 2](#2-sharing-with-an-ftp-server-and-a-downloader-group))
and fix the existing folders. `sudo -u nanocloud nanocloud doctor` lists
them.

**The log says `cannot set the mode of ...`.**
The filesystem has no Unix permissions (FAT, exFAT, some network mounts),
or the folder is setgid and `RestrictSUIDSGID=yes` is set, or the folder
is setgid with a group NanoCloud's user is not in (changing its mode would
remove the setgid bit). The message is logged once. The items keep what
the system gave them, and everything else keeps working.
