# NanoCloud

A small, fast, self-hosted file manager for a Raspberry Pi or a home server.
Upload, browse, stream and share the files on your own disk from any device,
in the browser.

NanoCloud is **one static program** with no other dependencies: no web server,
no PHP, no database server. It uses a few megabytes of memory and keeps your
files as ordinary files in a folder you choose.

![NanoCloud](https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/docs/images/hero-desktop-light.png)

## Quick start

```sh
docker run -d --name nanocloud --restart unless-stopped \
    -p 8080:8080 -v nanocloud-data:/data \
    souvikranju/nanocloud:latest

docker logs nanocloud     # the setup link of the first start
```

Open the setup link, create the administrator account, then browse to
`http://<server>:8080`.

### Docker Compose

```yaml
services:
  nanocloud:
    image: souvikranju/nanocloud:latest
    container_name: nanocloud
    restart: unless-stopped
    ports:
      - "8080:8080"
    volumes:
      - nanocloud-data:/data

volumes:
  nanocloud-data:
```

```sh
docker compose up -d
docker compose logs nanocloud
```

### Serve a folder of the host (a USB disk, say)

```sh
mkdir -p ~/nanocloud-data
docker run -d --name nanocloud -p 8080:8080 \
    -v ~/nanocloud-data:/data -v /mnt/usb/media:/data/storage \
    --user "$(id -u):$(id -g)" \
    souvikranju/nanocloud:latest
```

`--user` makes the server run as the owner of both folders, so it can write
to them. A named volume belongs to the image's user `10001`, so it cannot be
combined with another user.

## Tags and architectures

| Tag | Meaning |
|---|---|
| `latest` | The newest final release |
| `4.0.0` | That exact release (use this to pin a version) |

Pre-releases (such as `4.0.0-rc.1`) get their own tag and never move `latest`.

Images are built for **linux/amd64** and **linux/arm64** (Raspberry Pi 3 and
later on a 64-bit OS). Docker picks the right one for your machine.

## Details

- **Size:** about 9 MB. The image holds only the static binary, built from the
  release's own Linux binaries.
- **Data:** everything NanoCloud keeps (database, `config.toml`, backups and,
  by default, the files) is in the `/data` volume.
- **Port:** 8080 inside the container.
- **User:** the server runs unprivileged, as user `10001`.
- **Health check:** built in (`nanocloud health`).
- **Update:** `docker compose pull && docker compose up -d`, or pull the new
  tag and recreate the container. Your data volume survives.
- **HTTPS:** put a reverse proxy such as Caddy in front of it; see the
  [HTTPS guide](https://github.com/nanocloud-app/nanocloud/blob/main/docs/HTTPS.md).

## Links

- Source code, issues and releases: <https://github.com/nanocloud-app/nanocloud>
- [Quick start](https://github.com/nanocloud-app/nanocloud/blob/main/docs/QUICK_START.md)
  and [configuration](https://github.com/nanocloud-app/nanocloud/blob/main/docs/CONFIGURATION.md)
- [Troubleshooting](https://github.com/nanocloud-app/nanocloud/blob/main/docs/TROUBLESHOOTING.md)

License: MIT
