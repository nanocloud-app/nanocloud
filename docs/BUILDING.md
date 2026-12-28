# Building NanoCloud

How to set up Rust, build NanoCloud, and cross-compile it for every released
platform. For the workflow of a change, see [CONTRIBUTING.md](CONTRIBUTING.md).

Commands are run from the root of the repository. You need the steps in
[Quick build](#quick-build) to work on NanoCloud. The cross-compile sections
are only for building binaries for another system.

## Quick build

### 1. Install the system packages

You need Git and a C compiler. SQLite and the TLS library are compiled from
source into the binary, so no development libraries (`libsqlite3-dev`,
`libssl-dev`) are needed. There is no Node.js or npm step either.

| System | Install |
|---|---|
| Debian, Ubuntu, Raspberry Pi OS | `sudo apt install git curl build-essential` |
| Fedora | `sudo dnf install git curl gcc` |
| macOS | `xcode-select --install` |
| Windows | [Git](https://git-scm.com/download/win) and the [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the "Desktop development with C++" workload |

On Windows on ARM, also install Clang (the "C++ Clang tools for Windows"
component of the Build Tools): the TLS library needs it there.

### 2. Install Rust

Install `rustup`, the Rust toolchain manager.

Linux and macOS:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Then open a new terminal, or run `. "$HOME/.cargo/env"`.

Windows: download and run `rustup-init.exe` from
[rustup.rs](https://rustup.rs).

Do not choose a Rust version yourself.
[rust-toolchain.toml](../rust-toolchain.toml) pins it, with `rustfmt` and
`clippy`, so your build matches CI. `rustup` downloads it the first time you
run a command in the repository.

### 3. Get the code and build

```sh
git clone https://github.com/nanocloud-app/nanocloud.git
cd nanocloud
rustup show                 # installs and shows the pinned toolchain
cargo build                 # debug build: target/debug/nanocloud
cargo run -- serve          # http://localhost:8080, data in ./data
```

`serve` prints a setup link. Open it to create the administrator account.

In a debug build, the server reads `web/` from disk: after a change to HTML,
CSS or JavaScript, reload the page. A release build has these files compiled
in.

```sh
cargo build --release       # target/release/nanocloud
```

This builds for the machine you are on, which is enough to run NanoCloud
there. The published releases are built differently, see below.

## Cross-compiling

CI builds all five released platforms on x64 Linux (Ubuntu):

| Platform | Rust target | Built with |
|---|---|---|
| `linux-x64` | `x86_64-unknown-linux-musl` | cargo-zigbuild (static binary) |
| `linux-arm64` | `aarch64-unknown-linux-musl` | cargo-zigbuild (static binary) |
| `mac-arm64` | `aarch64-apple-darwin` | cargo-zigbuild (no Apple SDK needed) |
| `win-x64` | `x86_64-pc-windows-gnu` | MinGW-w64 (GCC) |
| `win-arm64` | `aarch64-pc-windows-gnullvm` | llvm-mingw (Clang) |

The instructions below assume an x64 Linux host. Output goes to
`target/<rust target>/release/`.

### Linux and macOS binaries

These need [Zig](https://ziglang.org) as the C compiler and linker, and
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild). CI takes Zig
from PyPI, in a virtual environment (on Debian and Ubuntu this needs
`sudo apt install python3-venv`):

```sh
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl aarch64-apple-darwin

python3 -m venv ~/.local/share/nanocloud-zig
~/.local/share/nanocloud-zig/bin/pip install ziglang==0.14.1
export PATH="$HOME/.local/share/nanocloud-zig/bin:$PATH"

cargo install --locked cargo-zigbuild
```

Then build. Leave out the targets you do not need:

```sh
MACOSX_DEPLOYMENT_TARGET=11.0 cargo zigbuild --release --locked \
    --target x86_64-unknown-linux-musl \
    --target aarch64-unknown-linux-musl \
    --target aarch64-apple-darwin
```

A warning that `xcrun` cannot find the macOS SDK is expected, and harmless.

### Windows x64

```sh
sudo apt install gcc-mingw-w64-x86-64-win32
rustup target add x86_64-pc-windows-gnu

CFLAGS_x86_64_pc_windows_gnu=-D_WIN32_WINNT=0x0601 \
    cargo build --release --locked --target x86_64-pc-windows-gnu
```

The `CFLAGS` setting lets SQLite compile with older MinGW-w64 headers.

### Windows ARM64

Ubuntu does not package a compiler for this target, so download
[llvm-mingw](https://github.com/mstorsjo/llvm-mingw). This is the version CI
uses:

```sh
name=llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64
curl -fsSLO "https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/$name.tar.xz"
echo "7f4e94c4c3a22644d55d161c15c3c0cb4aae2373a83af87e460bb8c0af7058be  $name.tar.xz" | sha256sum -c -
mkdir -p ~/.local/share
tar -xJf "$name.tar.xz" -C ~/.local/share
rm "$name.tar.xz"
```

Then build. Do not add the llvm-mingw directory to your `PATH`: it has its own
`x86_64-w64-mingw32-gcc`, which would replace the one used for Windows x64.

```sh
rustup target add aarch64-pc-windows-gnullvm
bin="$HOME/.local/share/llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64/bin"

CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_LINKER="$bin/aarch64-w64-mingw32-clang" \
CC_aarch64_pc_windows_gnullvm="$bin/aarch64-w64-mingw32-clang" \
AR_aarch64_pc_windows_gnullvm="$bin/llvm-ar" \
CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_RUSTFLAGS="-C target-feature=+crt-static" \
    cargo build --release --locked --target aarch64-pc-windows-gnullvm
```

`crt-static` puts `libunwind` into the binary. Without it, the program needs a
DLL that Windows does not have.

## Checking a binary

A binary for the machine you are on can be started and checked (on Windows,
run this in Git Bash). The script compares its version with the one you pass:

```sh
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
packaging/smoke-test.sh target/release/nanocloud "$version"
```

For a macOS or Windows binary that you cannot run, check its architecture,
signature and libraries:

```sh
packaging/check-binary.py mac-arm64 target/aarch64-apple-darwin/release/nanocloud
packaging/check-binary.py win-x64   target/x86_64-pc-windows-gnu/release/nanocloud.exe
packaging/check-binary.py win-arm64 target/aarch64-pc-windows-gnullvm/release/nanocloud.exe
```

## Docker image

The [Dockerfile](../packaging/Dockerfile) compiles nothing. It copies a static
Linux binary onto an empty image, so build the `linux-x64` binary first (see
above), then:

```sh
mkdir -p target/docker/amd64
cp target/x86_64-unknown-linux-musl/release/nanocloud target/docker/amd64/
docker buildx build --load --platform linux/amd64 \
    -f packaging/Dockerfile -t nanocloud:dev target/docker

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
packaging/smoke-test-docker.sh nanocloud:dev "$version"    # needs curl
```

For ARM64, use the `linux-arm64` binary, the directory `arm64` and the
platform `linux/arm64`. Running that image on an x64 machine needs QEMU.

## Problems

| Message | Fix |
|---|---|
| `linker 'cc' not found`, `failed to find tool "cc"` | Install the C compiler ([step 1](#1-install-the-system-packages)). |
| `can't find crate for 'std'` | `rustup target add <target>`. |
| `no such command: zigbuild` | `cargo install --locked cargo-zigbuild`. |
| cargo-zigbuild cannot find Zig | Put the virtual environment's `bin` directory on `PATH`. |
| `--locked` fails: the lock file needs to be updated | `Cargo.lock` does not match `Cargo.toml`. Run `cargo check` and commit `Cargo.lock`. |
