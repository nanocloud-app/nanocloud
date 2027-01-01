<!--
Docker Hub text for souvikranju/nanocloud.

SHORT DESCRIPTION:

Your own private cloud for files. Tiny, fast, no setup. Upload, stream and share from any device.

OVERVIEW: everything below this comment (the "Overview" / "Description" box).
-->

# NanoCloud: your own cloud, on your own disk

NanoCloud turns any folder on any computer into a private website for your
files. Open it from your phone, laptop or TV, then upload, browse, watch,
download and share. Nothing goes to someone else's servers, and there is
nothing to subscribe to.

It is built to be light: one tiny program (the whole image is about 10 MB), a
few megabytes of memory, and no web server or database to install. It runs
happily on a Raspberry Pi, an old laptop or a NAS.

![NanoCloud file browser](https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/docs/images/hero-desktop-light.png)

## What you can do with it

- **Keep your files in reach.** Upload from one device, open on another, at
  full home-network speed. Big files are fine: uploads are resumable.
- **Watch and listen right in the browser.** Videos (with seeking), music,
  photos and PDFs open without downloading first.
- **Send photos to guests.** Switch on guest access and visitors can browse,
  download or upload with no account. Handy after a family gathering.
- **Give people only what they need.** Each user gets their own rights:
  upload, rename, move, delete.
- **Stay in control.** An admin console shows accounts, sessions and a log of
  every change, and lets you cap upload size and download speed.
- **Keep your files as plain files.** Nothing is locked in a database. Copy
  files in over SMB, rsync or scp and they simply appear.

## Start in two minutes

```sh
docker run -d --name nanocloud --restart unless-stopped \
    -p 8080:8080 -v nanocloud-data:/data \
    souvikranju/nanocloud:latest

docker logs nanocloud
```

1. The log prints a one-time **setup link**, like
   `http://<host>:<port>/setup?token=...`. Replace `<host>` with the address
   of the machine running Docker (`localhost` if it is the one you are
   sitting at) and `<port>` with `8080`.
2. Open it and create the administrator account. **Whoever opens the link
   first owns the server**, so keep it private.
3. From then on, use `http://<host>:8080`.

The `nanocloud-data` volume holds everything, your files included, and
survives updates and restarts.

### Use a folder you already have

Most people want to share an existing folder or disk instead of a Docker
volume. Mount it as `/data/storage`, keep the program's own data in a folder
too, and run the container as the user who owns both:

```sh
mkdir -p ~/nanocloud-data
docker run -d --name nanocloud --restart unless-stopped \
    -p 8080:8080 \
    -v ~/nanocloud-data:/data -v /mnt/usb/media:/data/storage \
    --user "$(id -u):$(id -g)" \
    souvikranju/nanocloud:latest
```

`--user` is what lets the server write to your folders. (A named volume
belongs to the image's own user, `10001`, so do not combine the two.)

### Docker Compose

```yaml
services:
  nanocloud:
    image: souvikranju/nanocloud:latest
    container_name: nanocloud
    restart: unless-stopped
    ports:
      - "8080:8080"
    user: "1000:1000"                 # your user: `id -u`, `id -g`
    volumes:
      - ./data:/data                  # database, config.toml, backups
      - /mnt/usb/media:/data/storage  # the files you want to serve
    environment:
      NANOCLOUD_NEW_FILE_MODE: "0664" # optional, see "Permissions"
      NANOCLOUD_NEW_DIR_MODE: "0775"
```

```sh
docker compose up -d
docker compose logs nanocloud     # the setup link
docker compose pull && docker compose up -d     # update later
```

On Linux you can use `network_mode: host` instead of `ports:`. The
[compose file in the repository](https://github.com/nanocloud-app/nanocloud/blob/main/packaging/docker-compose.yml)
does, and then the port is simply `NANOCLOUD_PORT`.

---

## For the curious: the details

### The image

| | |
|---|---|
| **Architectures** | `linux/amd64`, `linux/arm64` (Raspberry Pi 3 and later, 64-bit OS). Docker picks the right one. |
| **Size** | About 10 MB. |
| **Contents** | One statically linked program on an empty (`scratch`) base: no shell, no package manager, no other binaries. It is the very binary attached to the GitHub release. |
| **Runs as** | Unprivileged user `10001`, or whatever you pass with `--user`. |
| **Port** | `8080` (inside the container). |
| **Volume** | `/data`, also the working directory. |
| **Health check** | None by default. `nanocloud health` is there to add one: see the commented `healthcheck` in the [compose file](https://github.com/nanocloud-app/nanocloud/blob/main/packaging/docker-compose.yml). |
| **Shutdown** | Stops cleanly on `SIGTERM`, so `docker stop` is safe. |
| **Outgoing traffic** | None, except that the admin's Info dialog may ask GitHub whether a newer release exists (can be switched off in the admin console). |

### Tags

| Tag | Meaning |
|---|---|
| `latest` | The newest final release. |
| `4.0.0` | Exactly that release. **Use this to pin a version.** |

Pre-releases such as `4.0.0-rc.1` get their own tag and never move `latest`.

### Settings

NanoCloud works with no settings at all. On its first start it writes
`/data/config.toml`, with every option commented out and showing its default.
Each server option can also be set with an environment variable (a flag on
the command line wins over the variable, the variable over the file):

| Variable | Default in the image | Meaning |
|---|---|---|
| `NANOCLOUD_PORT` | `8080` | Port to listen on inside the container. |
| `NANOCLOUD_BIND` | `0.0.0.0` | Address to listen on. `127.0.0.1` means this machine only (for use behind a reverse proxy with host networking). |
| `NANOCLOUD_DATA` | `/data` | Where the database, `config.toml` and backups live. |
| `NANOCLOUD_STORAGE_DIR` | `/data/storage` | The folder that holds the files you serve. |
| `NANOCLOUD_NEW_FILE_MODE` | `system` | Permissions of new files, e.g. `0664`. |
| `NANOCLOUD_NEW_DIR_MODE` | `system` | Permissions of new folders, e.g. `0775`. |
| `RUST_LOG` | `nanocloud=info,tower_http=info` | Log detail, e.g. `debug`. |

Settings you change often need no restart. Open **menu, Admin, Access &
settings** for read-only mode, guest access and its rights, the largest
upload, per-download and total download speed limits, how long unfinished
uploads are kept, and audit-log retention.

### Permissions on shared folders

"System" modes give new files `0644` and new folders `0755` in this image
(umask `0022`). If other programs or people share the folder (Samba, a media
server, another account), run NanoCloud as the folder's owner, add the shared
group, and set both modes so the group can write:

```yaml
user: "1000:1000"
group_add: ["1500"]               # numbers only: the image has no user names
environment:
  NANOCLOUD_NEW_FILE_MODE: "0664"
  NANOCLOUD_NEW_DIR_MODE: "0775"
```

`docker exec nanocloud /nanocloud doctor` lists anything in the storage that
NanoCloud cannot change, with advice. On Docker Desktop (macOS, Windows) host
permissions are emulated, so leave the modes at `system`.

### Maintenance

The image has no shell, so call the program directly:

```sh
docker exec -it nanocloud /nanocloud admin reset-password   # forgot the password
docker exec nanocloud /nanocloud admin setup-token          # lost the setup link
docker exec nanocloud /nanocloud user list
docker exec nanocloud /nanocloud backup /data/backup.db     # consistent copy, safe while running
docker exec nanocloud /nanocloud migrate --status           # database schema version
```

NanoCloud also backs up its database by itself before it upgrades the schema,
and keeps the last few copies in `/data/backups`.

### Updating

```sh
docker compose pull && docker compose up -d
# or: docker pull souvikranju/nanocloud:latest, then recreate the container
```

Your data survives, because it lives in the volume or folder you mounted.
(`nanocloud update` does not replace the program inside a container. It tells
you to do the above.)

### Ports and HTTPS

- To use port 80, publish it: `-p 80:8080`. The container still listens on 8080.
- The server speaks plain HTTP. **Before exposing it to the internet,** put a
  reverse proxy such as Caddy or nginx in front of it for HTTPS, and read the
  [HTTPS guide](https://github.com/nanocloud-app/nanocloud/blob/main/docs/HTTPS.md)
  and the [security notes](https://github.com/nanocloud-app/nanocloud/blob/main/docs/SECURITY.md).
  Guest access gives anyone with the URL at least read access.
- Passwords are checked with throttling against guessing, and every path and
  permission is verified on the server for every request.

### Under the hood

NanoCloud 4 is written in Rust, with an embedded SQLite database for accounts,
settings and the audit log. Your files are never stored in it. There is an
HTTP API for scripts, documented in the repository.

## Links

- Source code, issues and releases: <https://github.com/nanocloud-app/nanocloud>
- [Quick start](https://github.com/nanocloud-app/nanocloud/blob/main/docs/QUICK_START.md)
  and [configuration](https://github.com/nanocloud-app/nanocloud/blob/main/docs/CONFIGURATION.md)
- [Storage permissions](https://github.com/nanocloud-app/nanocloud/blob/main/docs/STORAGE_PERMISSIONS.md)
  and [troubleshooting](https://github.com/nanocloud-app/nanocloud/blob/main/docs/TROUBLESHOOTING.md)
- [HTTP API](https://github.com/nanocloud-app/nanocloud/blob/main/docs/API.md)

License: MIT
