# NanoCloud

A small, fast, self-hosted file manager for a Raspberry Pi or a home
server. Upload, browse, stream and share the files on your own disk from
any device, in the browser.

![License](https://img.shields.io/badge/license-MIT-blue.svg)
![Rust](https://img.shields.io/badge/Rust-2024-orange?logo=rust)

NanoCloud is **one program** with no other dependencies: no web server,
no PHP, no database server. It runs as a binary on Linux, macOS or
Windows, or as a Docker container. It uses a few megabytes of memory and
keeps your files as ordinary files in a folder you choose.

![Desktop list view](docs/images/desktop-list-view.png)

## Features

- **Files:** upload, download, rename, move and delete files and folders.
  Drag and drop files and whole folders, select several items at once,
  and use the right-click (or long-press) menu and keyboard shortcuts.
- **Uploads of any size.** They resume after an interruption, also from
  another device, and never overwrite an existing file.
- **Streaming.** Watch videos, play audio and view images and PDFs
  directly in the browser, with seeking.
- **Search** through all folders, with results as they are found.
- **Accounts:** an administrator, and users with their own permissions
  (upload, rename, move, delete). Optional public access for visitors
  without an account, for a family network or a party.
- **Admin console:** accounts, sessions, settings (read-only mode, upload
  and download limits), server overview and an audit log of every change.
- **Grid and list views**, light and dark themes, made for phones as well
  as desktops. Your choices follow you to every device.
- **Updates:** `nanocloud update` downloads, checks and installs a new
  release, and `--rollback` goes back.

| | |
|---|---|
| ![Grid view](docs/images/desktop-grid-view.png) | ![On a phone](docs/images/mobile-file-browser.png) |

## Quick start

On a Raspberry Pi or a Linux server:

```sh
curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh | sh
# it asks a few questions (paths, port, autostart) and prints the setup link
```

With Docker:

```sh
docker run -d --name nanocloud -p 8080:8080 -v nanocloud-data:/data \
    souvikranju/nanocloud:latest
docker logs nanocloud       # shows the setup link
```

Open the setup link and create the administrator account. Then open
`http://<server>:8080`.

Other ways to install, and the first steps, are in
[docs/QUICK_START.md](docs/QUICK_START.md).

## Security

NanoCloud asks for a login (unless you turn public access on). It
throttles password guessing, and checks every path and permission on the
server. On a trusted home network it can run as it is. **Before you
expose it to the internet, put it behind HTTPS** ([docs/HTTPS.md](docs/HTTPS.md))
and read [docs/SECURITY.md](docs/SECURITY.md).

## Documentation

| | |
|---|---|
| [Quick start](docs/QUICK_START.md) | Installing and the first start. |
| [Configuration](docs/CONFIGURATION.md) | Settings, the storage folder, another disk, maintenance commands. |
| [Command-line reference](docs/CLI.md) | Every command and option: `serve`, `update`, `backup`, `admin`, ... |
| [HTTPS](docs/HTTPS.md) | Running behind Caddy or nginx. |
| [Upgrading from v3](docs/UPGRADING_FROM_V3.md) | Moving from the PHP version. Your files stay where they are. |
| [Troubleshooting](docs/TROUBLESHOOTING.md) | Common problems and their fixes. |
| [Security](docs/SECURITY.md) | What NanoCloud protects against, and reporting a vulnerability. |
| [API](docs/API.md) | The HTTP API, for scripts. |
| [Architecture](docs/ARCHITECTURE.md) | How the code is organized, for contributors. |
| [Changelog](CHANGELOG.md) | What changed in each release. |

## Coming from v3?

Version 4 is a rewrite in Rust. It serves the same folder, and the few
v3 settings are copied by hand. See
[docs/UPGRADING_FROM_V3.md](docs/UPGRADING_FROM_V3.md).

## Building from source

You need Rust (the version is pinned in `rust-toolchain.toml`; `rustup`
installs it automatically).

```sh
cargo run -- serve          # http://localhost:8080, data in ./data
cargo test
cargo build --release       # target/release/nanocloud
```

In debug builds the web interface is read from `web/` on every request,
so changes to HTML, CSS and JavaScript need no rebuild. See
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before you change anything.

## License

MIT. See [LICENSE](LICENSE).
