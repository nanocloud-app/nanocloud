<div align="center">

# <img src="web/assets/images/logo.png" alt="" width="48" align="center"> NanoCloud

**Point it at a folder. Get a web-based file manager.**

Browse, upload, stream and share the files on your own computer, from any
device with a browser. One tiny program, nothing else to install.

![License](https://img.shields.io/badge/license-MIT-blue.svg)
![Docker](https://img.shields.io/badge/Docker-amd64%20%7C%20arm64-2496ED?logo=docker&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-2024-orange?logo=rust)

[Install](#-install) · [Why NanoCloud](#-why-nanocloud) · [Documentation](#-documentation)

<img src="docs/images/hero-desktop-light.png" alt="NanoCloud file browser on desktop" width="900">

</div>

## 🚀 What is it?

You have a folder full of photos, videos or documents on a PC, a Raspberry Pi
or a home server. NanoCloud puts a clean website in front of it:

```sh
nanocloud serve --storage-dir ~/Photos
```

Now open `http://<your-computer>:8080` on your phone, laptop or TV and you
have your own private cloud. Your files stay ordinary files in that folder.
Nothing is copied into a database, and nothing leaves your network.

## 💡 Why NanoCloud?

- **📂 One folder to share.** Choose a directory and that is all that is
  shared. You can still copy files into it by any other way (SMB, `scp`,
  `rsync`) and they show up at once.
- **🙋 Guests without passwords.** Turn on guest access and visitors can
  browse, download and stream without making an account. Ideal for "send me
  the photos from the party".
- **🎛️ Control who can do what.** Every user gets their own rights:
  **upload**, **rename**, **move**, **delete**. Give family read-only access
  and keep the power for yourself.
- **🪶 As light as it gets.** A single portable program, about 10 MB, using a
  few megabytes of memory. No web server, no database server, no PHP. It runs
  on a Raspberry Pi.
- **📱 Works great on a phone.** A responsive interface that adapts to any
  screen, with touch gestures such as press and hold to select
  ([see it on a phone](docs/images/mobile-file-browser.png)).

## ✨ And you also get

- Uploads of any size that resume after an interruption, and drag and drop
  for whole folders
- A built-in viewer for photos, videos, music and text files: step through
  a folder with the arrow keys or a swipe, and download, share, rename or
  delete from it. PDFs and other files open in the browser as before
- Photo thumbnails in the grid view, made only when you look at them, with
  nothing extra stored on your disk
- Search, multi-select, right-click menus and
  [keyboard shortcuts](docs/QUICK_START.md#keyboard-shortcuts-and-gestures)
- Light and dark themes ([dark grid view](docs/images/desktop-grid-dark.png))
- An [admin console](docs/images/admin-console.png) with an audit log of
  every change, plus optional upload size and download speed limits
- [Backups](docs/CLI.md#backup) of the accounts, settings and
  configuration in one `.zip`, restored with one command, even on a new
  machine or another operating system

<div align="center">
  <img src="docs/images/upload-demo.gif" alt="Dragging a folder onto NanoCloud to upload it" width="800">
</div>

## 📦 Install

Pick one. Each prints a **setup link** when it starts. Open it and create
your administrator account.

**Linux or macOS**

```sh
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh | sh
```

**Windows** (PowerShell)

```powershell
irm https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.ps1 | iex
```

**Docker**

```sh
docker run -d --name nanocloud --restart unless-stopped \
    -p 8080:8080 -v nanocloud-data:/data \
    souvikranju/nanocloud:latest
docker logs nanocloud        # shows the setup link
```

**Or just download it:** get the file for your system from the
[releases page](https://github.com/nanocloud-app/nanocloud/releases), unpack
it and run `./nanocloud serve`. To share a particular folder, add
`--storage-dir /path/to/folder`.

> [!NOTE]
> The setup link is private: whoever opens it first becomes the
> administrator.

More install options (autostart, Docker Compose, a USB disk) are in the
[quick start guide](docs/QUICK_START.md).

## 🔒 Before you put it on the internet

At home, on your own network, NanoCloud is ready as it is. To reach it from
the internet, put it behind HTTPS first ([docs/HTTPS.md](docs/HTTPS.md)) and
read [docs/SECURITY.md](docs/SECURITY.md). Guest access lets anyone with the
address browse your files.

## 📚 Documentation

| | |
|---|---|
| [Quick start](docs/QUICK_START.md) | Installing and the first steps. |
| [Configuration](docs/CONFIGURATION.md) | Settings, another disk for your files, ports. |
| [Command-line reference](docs/CLI.md) | Every command: `serve`, `update`, `backup`, `restore`, `admin`, ... |
| [Storage permissions](docs/STORAGE_PERMISSIONS.md) | Sharing the folder with other programs and people. |
| [HTTPS](docs/HTTPS.md) | HTTPS through a reverse proxy or tunnel: Caddy, nginx, Tailscale, Cloudflare, or at home without a domain. |
| [Troubleshooting](docs/TROUBLESHOOTING.md) | Common problems and their fixes. |
| [Security](docs/SECURITY.md) | What NanoCloud protects against, and reporting a vulnerability. |
| [API](docs/API.md) | The HTTP API, for scripts. |
| [Contributing](docs/CONTRIBUTING.md), [Building](docs/BUILDING.md) | Setting up Rust, building for each platform, sending a change. |
| [Architecture](docs/ARCHITECTURE.md), [Project structure](docs/PROJECT_STRUCTURE.md) | How the code works. |
| [Upgrading from v3](docs/UPGRADING_FROM_V3.md) | Moving from the PHP version. Your files stay where they are. |

Press **F1** inside NanoCloud for the keyboard shortcuts, or see the
[list in the quick start](docs/QUICK_START.md#keyboard-shortcuts-and-gestures).

## 🛠️ Building from source

You need Rust (`rustup` installs the pinned version by itself).

```sh
cargo run -- serve          # http://localhost:8080, data in ./data
cargo test
cargo build --release       # target/release/nanocloud
```

[docs/BUILDING.md](docs/BUILDING.md) lists what to install and how to build for
other platforms.

## 🤝 Contributing

Bug reports, ideas, documentation fixes and pull requests are all welcome.
[docs/CONTRIBUTING.md](docs/CONTRIBUTING.md) explains how.

- **Issues:** [GitHub Issues](https://github.com/nanocloud-app/nanocloud/issues)
- **Discussions:** [GitHub Discussions](https://github.com/nanocloud-app/nanocloud/discussions)

## 📄 License

MIT. See [LICENSE](LICENSE).

---

<div align="center">

Built with ❤️ for the self-hosting community.

</div>
