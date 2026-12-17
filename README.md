<div align="center">

# NanoCloud

**A small, fast, self-hosted file manager for your home server.**
Upload, browse, stream and share the files on your own disk, from any device, in the browser.

![License](https://img.shields.io/badge/license-MIT-blue.svg)
![Rust](https://img.shields.io/badge/Rust-2024-orange?logo=rust)
![SQLite](https://img.shields.io/badge/SQLite-embedded-003B57?logo=sqlite)
![Docker](https://img.shields.io/badge/Docker-amd64%20%7C%20arm64-2496ED?logo=docker&logoColor=white)

[Quick start](#-quick-start) · [Features](#-features) · [Configuration](#%EF%B8%8F-configuration) · [Documentation](#-documentation)

</div>

<div align="center">
  <img src="docs/images/hero-desktop-light.png" alt="NanoCloud file browser on desktop" width="900">
</div>

## 🚀 Overview

NanoCloud is **one program** with no other dependencies: no web server, no
PHP, no database server. It runs as a single binary on Linux, macOS or
Windows, or as a ~9 MB Docker image. It uses a few megabytes of memory and
keeps your files as ordinary files in a folder you choose.

It serves two purposes:

### 📂 Your own network Dropbox
- **LAN speed.** Uploads and downloads use the full bandwidth of your
  network and never leave it.
- **Any device.** A file uploaded from one device can be streamed or
  downloaded from any other.
- **Plain files.** Nothing is locked in a database. Copy files in over SMB,
  scp or rsync and they show up at once.

### 📸 Easy sharing with guests
Solves "how do I send you these photos?". Turn on **guest access** and
visitors can browse, download or upload without an account, which is
perfect for a family gathering or a party.

## ✨ Features

- **📁 File management:** upload, download, rename, move and delete files
  and folders, with breadcrumb navigation through nested directories.
- **♻️ Uploads of any size:** chunked and resumable, also from another
  device, and they never overwrite an existing file. Set a **maximum upload
  size** if you want one.
- **🚦 Download limits:** cap the download speed, for all downloads
  together and for each download on its own, so a big transfer never
  swamps your network.
- **👥 Users with specific permissions:** an administrator, and users who
  each get their own set of rights: **upload**, **rename**, **move**,
  **delete**. Everyone who can log in can browse and download.
- **🙋 Guest access:** optional public access for visitors without an
  account, with its own permissions (browse only, or also upload and more).
- **🎬 Streaming:** watch videos, play audio and view images and PDFs in the
  browser, with seeking.
- **🔍 Search** through all folders, with results shown as they are found.
- **🛠️ Admin console:** accounts, sessions, settings (read-only mode, upload
  and download limits), a server overview and an **audit log** of every change.
- **🎯 Multi-select** for batch operations, also in search results.
- **📦 Drag and drop** files and whole folders anywhere on the page.
- **🖱️ Context menu:** right-click (desktop) or long-press (mobile).
- **⌨️ Keyboard shortcuts** for upload, select, delete, rename and more.
- **🎨 Modern UI:** grid and list views, light and dark themes, made for
  phones as well as desktops. Your choices follow you to every device.
- **🔄 Self-update:** `nanocloud update` downloads, verifies and installs a
  new release, and `--rollback` goes back.
- **🔒 Secure by design:** every path and permission is checked on the
  server, and password guessing is throttled.

### A quick look

<div align="center">
  <img src="docs/images/upload-demo.gif" alt="Dragging a folder onto NanoCloud to upload it" width="800">
</div>

<table>
  <tr>
    <td align="center"><img src="docs/images/desktop-grid-dark.png" alt="Grid view, dark theme"><br><sub><b>Grid view, dark theme</b></sub></td>
    <td align="center"><img src="docs/images/mobile-file-browser.png" alt="On a phone"><br><sub><b>Made for phones too</b></sub></td>
    <td align="center"><img src="docs/images/admin-console.png" alt="Admin console"><br><sub><b>Admin console</b></sub></td>
  </tr>
</table>

## 📦 Quick start

Pick the way that suits you. Then open the one-time **setup link** it prints
and create the administrator account.

### 1. Guided installer (Linux, macOS)

```sh
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh | sh
```

No `sudo` needed. It asks a few questions (autostart, install folders, the
storage folder for your files, the port), downloads the right release,
verifies its checksum, writes `config.toml`, sets up an optional autostart
service and starts NanoCloud. Add `--yes` to accept all defaults. On
Windows, use the PowerShell installer described in the
[Quick start guide](docs/QUICK_START.md#windows-installer).

### 2. Binary from a release

Download the archive for your platform from the
[releases page](https://github.com/nanocloud-app/nanocloud/releases)
(`.tar.gz`, or `.zip` for Windows), unpack it and run:

```sh
./nanocloud serve                 # http://localhost:8080, data in ./data
./nanocloud --data /srv/nanocloud serve --port 9000 --storage-dir /mnt/usb/media
```

### 3. Docker

```sh
docker run -d --name nanocloud --restart unless-stopped \
    -p 8080:8080 -v nanocloud-data:/data \
    souvikranju/nanocloud:latest
docker logs nanocloud             # shows the setup link
```

A Compose file is in [`packaging/docker-compose.yml`](https://github.com/nanocloud-app/nanocloud/blob/main/packaging/docker-compose.yml).

> The setup link looks like `http://<server>:8080/setup?token=…`. Keep it
> private: whoever opens it first claims the server.

More details (uninstalling, serving a USB disk, the first steps) are in
[docs/QUICK_START.md](docs/QUICK_START.md).

## ⚙️ Configuration

NanoCloud works without any configuration. On the first start it writes a
`config.toml` into its data directory, with every setting commented out and
showing its default. Remove the `#` to change one, then restart.

```toml
bind = "0.0.0.0"          # "127.0.0.1" = this machine only (behind a reverse proxy)
port = 8080
storage_dir = "storage"   # where your files live, e.g. "/mnt/usb/media"
backups_to_keep = 3       # automatic database backups
cookie_secure = "auto"    # "auto", "always" or "never"
trusted_proxies = ["127.0.0.1", "::1"]
```

- Each server setting can also come from a **flag** (`--port 9000`) or an
  **environment variable** (`NANOCLOUD_PORT=9000`). The order is flag, then
  environment, then `config.toml`, then the default.
- **Runtime settings** need no restart. Change them in the admin console
  (☰ → Admin → Access & settings): read-only mode, public access and its
  permissions, the **largest upload**, the **download speed limits**, how
  long unfinished uploads are kept and the audit log retention.

📖 **Everything, including the data directory, another disk for your files
and the maintenance commands:** [docs/CONFIGURATION.md](docs/CONFIGURATION.md)

## 🎮 Usage

<details>
<summary><b>Keyboard shortcuts</b></summary>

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

</details>

<details>
<summary><b>Mouse and touch</b></summary>

| Action | Result |
|--------|--------|
| Mouse back button | Go up one folder |
| Browser back / swipe back | Go to the previous folder |
| Right-click, or press and hold a selected item | Context menu |
| Press and hold an unselected item (500 ms) | Start selecting |
| Tap while items are selected | Toggle the selection |
| Drag files or folders onto the page | Upload them |

</details>

## 🔒 Security

NanoCloud asks for a login (unless you turn on public access). It throttles
password guessing and checks every path and permission on the server. On a
trusted home network it can run as it is.

> [!IMPORTANT]
> **Before you expose it to the internet, put it behind HTTPS**
> ([docs/HTTPS.md](docs/HTTPS.md)) and read
> [docs/SECURITY.md](docs/SECURITY.md). Public access gives anyone with the
> URL at least read access to your files.

## 📚 Documentation

| | |
|---|---|
| [Quick start](docs/QUICK_START.md) | Installing and the first start. |
| [Configuration](docs/CONFIGURATION.md) | Settings, the storage folder, another disk, maintenance commands. |
| [Command-line reference](docs/CLI.md) | Every command and option: `serve`, `update`, `backup`, `doctor`, `admin`, ... |
| [Storage permissions](docs/STORAGE_PERMISSIONS.md) | Sharing the files with others: owners, groups, `new_file_mode`, `new_dir_mode`. |
| [HTTPS](docs/HTTPS.md) | Running behind Caddy or nginx. |
| [Upgrading from v3](docs/UPGRADING_FROM_V3.md) | Moving from the PHP version. Your files stay where they are. |
| [Troubleshooting](docs/TROUBLESHOOTING.md) | Common problems and their fixes. |
| [Security](docs/SECURITY.md) | What NanoCloud protects against, and reporting a vulnerability. |
| [API](docs/API.md) | The HTTP API, for scripts. |
| [Architecture](docs/ARCHITECTURE.md) | How the code is organized, for contributors. |
| [Project structure](docs/PROJECT_STRUCTURE.md) | The repository layout, file by file. |

## 🔁 Coming from v3?

Version 4 is a rewrite in Rust and SQLite. It serves the same folder, and
the few v3 settings are copied by hand. See
[docs/UPGRADING_FROM_V3.md](docs/UPGRADING_FROM_V3.md). The PHP version is
kept for reference in [`legacy/`](https://github.com/nanocloud-app/nanocloud/tree/main/legacy).

## 🛠️ Building from source

You need Rust (the version is pinned in `rust-toolchain.toml`; `rustup`
installs it automatically).

```sh
cargo run -- serve          # http://localhost:8080, data in ./data
cargo test
cargo build --release       # target/release/nanocloud
```

In debug builds the web interface is read from `web/` on every request, so
changes to HTML, CSS and JavaScript need no rebuild. See
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before you change anything.

## 🤝 Contributing

Contributions are welcome: report a bug, suggest a feature, improve the
documentation or send a pull request. Please follow the existing code
style and include tests where applicable.

- **Issues:** [GitHub Issues](https://github.com/nanocloud-app/nanocloud/issues)
- **Discussions:** [GitHub Discussions](https://github.com/nanocloud-app/nanocloud/discussions)

## 📄 License

MIT. See [LICENSE](LICENSE).

---

<div align="center">

Built with ❤️ for the self-hosting community.

**NanoCloud**: simple, fast, self-hosted cloud storage.

</div>
