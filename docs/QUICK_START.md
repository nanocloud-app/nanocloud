# Quick start

NanoCloud is one program, `nanocloud`, with no other dependencies. Pick
one way to run it:

| | Best for | Updates |
|---|---|---|
| [Installer script](#linux-or-macos-installer) | Raspberry Pi, Linux servers (sets up a systemd service) | `sudo nanocloud update` |
| [Docker](#docker) | Machines that already run containers | `docker compose pull && docker compose up -d` |
| [Plain binary](#plain-binary) | Trying it out, Windows, custom setups | `nanocloud update` |

Then [finish the setup](#first-start-create-the-administrator) in the browser.

## Linux or macOS: installer

```sh
curl -fsSL https://raw.githubusercontent.com/souvikranju/nanocloud/main/packaging/install.sh | sudo sh
```

The script:

1. downloads the release for your machine (64-bit and 32-bit ARM, x86_64, Apple Silicon and Intel Macs);
2. checks the download against the release's `SHA256SUMS` and stops if it does not match;
3. installs the binary as `/usr/local/bin/nanocloud`;
4. on Linux with systemd, creates the `nanocloud` user and the
   `nanocloud` service, keeps the data in `/var/lib/nanocloud`, and starts it.

Options go after `sh -s --`. For example:

```sh
curl -fsSL …/install.sh | sudo sh -s -- --version 4.0.0     # a given release
curl -fsSL …/install.sh | sudo sh -s -- --no-service        # binary only
curl -fsSL …/install.sh | sudo sh -s -- --prefix /opt/bin   # another folder
```

The setup link of the first start is in the service log:

```sh
journalctl -u nanocloud
```

Your files go in `/var/lib/nanocloud/storage` unless you choose another
folder. To keep them on another disk, see
[CONFIGURATION.md](CONFIGURATION.md#keeping-the-files-on-another-disk).

## Docker

```sh
docker run -d --name nanocloud --restart unless-stopped \
    -p 8080:8080 -v nanocloud-data:/data \
    ghcr.io/souvikranju/nanocloud:latest
docker logs nanocloud        # the setup link
```

With Compose, use [`packaging/docker-compose.yml`](../packaging/docker-compose.yml):

```sh
docker compose up -d
docker compose logs nanocloud
```

- **Images:** linux/amd64, linux/arm64 and linux/arm/v7 (Raspberry Pi 2 and later).
- **Size:** about 9 MB. The image holds only the static binary.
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
    ghcr.io/souvikranju/nanocloud:latest
```

`--user` makes the server run as you, the owner of both folders, so it
can write to them. (A named volume like `nanocloud-data` belongs to the
image's user `10001`, and the server could not write to it as you.)

## Plain binary

Download the archive for your platform from the
[releases page](https://github.com/souvikranju/nanocloud/releases): a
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
are logged in as the administrator. Lost the link? Get a new one:

```sh
nanocloud --data /var/lib/nanocloud admin setup-token
```

Or skip the browser and create the administrator from the command line:

```sh
nanocloud --data /var/lib/nanocloud admin create --user alice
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
- **Something wrong?** See [TROUBLESHOOTING.md](TROUBLESHOOTING.md).
