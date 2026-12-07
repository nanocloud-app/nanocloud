#!/bin/sh
# NanoCloud installer for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/souvikranju/nanocloud/main/packaging/install.sh | sudo sh
#
# Downloads the release for this machine, checks it against the release's
# SHA256SUMS, installs the binary and, on Linux with systemd, sets NanoCloud
# up as a service (user `nanocloud`, data in /var/lib/nanocloud) and starts
# it. Running it again installs the newest release over the old one; for
# updates, `sudo nanocloud update` does the same with more checks.
#
# Options (after `sh -s --` when piped):
#   --version X.Y.Z   install this release instead of the newest
#   --prefix DIR      where the binary goes (default /usr/local/bin)
#   --no-service      only install the binary; no user, no systemd unit
#
# NANOCLOUD_RELEASES_URL points at another repository's API, like it does
# for `nanocloud update` (forks, mirrors, testing).

set -eu

REPO_API="${NANOCLOUD_RELEASES_URL:-https://api.github.com/repos/souvikranju/nanocloud}"
PREFIX=/usr/local/bin
DATA_DIR=/var/lib/nanocloud
SERVICE=nanocloud
UNIT_FILE=/etc/systemd/system/nanocloud.service
VERSION=""
WITH_SERVICE=yes

say() { printf '%s\n' "$*"; }
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

usage() {
    sed -n '2,/^$/s/^# \{0,1\}//p' "$0" 2>/dev/null || true
    exit "${1:-0}"
}

while [ $# -gt 0 ]; do
    case "$1" in
        --version) [ $# -ge 2 ] || fail "--version needs a value"; VERSION="${2#v}"; shift 2 ;;
        --prefix) [ $# -ge 2 ] || fail "--prefix needs a value"; PREFIX="$2"; shift 2 ;;
        --no-service) WITH_SERVICE=no; shift ;;
        -h|--help) usage 0 ;;
        *) say "Unknown option: $1" >&2; usage 2 ;;
    esac
done

# ------------------------------------------------------------ tools

if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL --retry 2 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q -O "$2" "$1"; }
else
    fail "curl or wget is needed"
fi

if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
    fail "sha256sum or shasum is needed to verify the download"
fi

# ------------------------------------------------------------ platform

# Release platform names, as in `nanocloud --version` builds.
detect_platform() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$os" in
        Linux) os=linux ;;
        Darwin) os=macos ;;
        *) fail "no release for $os; see the project page for other platforms" ;;
    esac
    case "$arch" in
        x86_64|amd64) arch=x86_64 ;;
        aarch64|arm64) arch=arm64 ;;
        armv7*|armv8l) arch=armv7 ;;
        armv6*) arch=armv6 ;;
        *) fail "no release for the $arch processor" ;;
    esac
    printf '%s-%s\n' "$os" "$arch"
}

PLATFORM=$(detect_platform)
OS=${PLATFORM%%-*}

if [ "$OS" = macos ]; then
    WITH_SERVICE=no
elif [ "$WITH_SERVICE" = yes ] && [ ! -d /run/systemd/system ]; then
    say "systemd is not running here, so only the binary is installed."
    WITH_SERVICE=no
fi

if [ "$(id -u)" != 0 ]; then
    if [ "$WITH_SERVICE" = yes ]; then
        fail "setting up the service needs root: run with sudo (or pass --no-service)"
    fi
    if ! { [ -d "$PREFIX" ] && [ -w "$PREFIX" ]; }; then
        fail "$PREFIX is not writable: run with sudo, or choose --prefix"
    fi
fi

# ------------------------------------------------------------ release

WORK=$(mktemp -d 2>/dev/null || mktemp -d -t nanocloud)
trap 'rm -rf "$WORK"' EXIT INT TERM

if [ -n "$VERSION" ]; then
    release_path="/releases/tags/v$VERSION"
else
    release_path="/releases/latest"
fi
fetch "$REPO_API$release_path" "$WORK/release.json" \
    || fail "cannot read the release from $REPO_API$release_path"

# The release JSON is read with grep, so no JSON tool is needed.
TAG=$(grep -o '"tag_name": *"[^"]*"' "$WORK/release.json" | head -n 1 | sed 's/.*"\([^"]*\)"$/\1/')
[ -n "$TAG" ] || fail "the release answer has no tag"
VERSION=${TAG#v}

asset_url() {
    grep -o '"browser_download_url": *"[^"]*"' "$WORK/release.json" \
        | sed 's/.*"\([^"]*\)"$/\1/' \
        | grep "/$1\$" | head -n 1
}

ARCHIVE="nanocloud-$VERSION-$PLATFORM.tar.gz"
ARCHIVE_URL=$(asset_url "$ARCHIVE") || true
SUMS_URL=$(asset_url SHA256SUMS) || true
[ -n "$ARCHIVE_URL" ] || fail "release $VERSION has no download for $PLATFORM"
[ -n "$SUMS_URL" ] || fail "release $VERSION has no SHA256SUMS, so its download cannot be verified"

say "Installing NanoCloud $VERSION ($PLATFORM)"
say "Downloading $ARCHIVE ..."
fetch "$ARCHIVE_URL" "$WORK/$ARCHIVE" || fail "the download failed"
fetch "$SUMS_URL" "$WORK/SHA256SUMS" || fail "cannot download SHA256SUMS"

expected=$(awk -v name="$ARCHIVE" '{ file = $2; sub(/^\*/, "", file) } file == name { print tolower($1); exit }' "$WORK/SHA256SUMS")
[ -n "$expected" ] || fail "SHA256SUMS has no entry for $ARCHIVE"
actual=$(sha256 "$WORK/$ARCHIVE")
[ "$expected" = "$actual" ] || fail "checksum mismatch (expected $expected, got $actual). Nothing was installed."
say "Verified SHA-256."

mkdir "$WORK/unpacked"
tar -xzf "$WORK/$ARCHIVE" -C "$WORK/unpacked"
NEW_BINARY=$(find "$WORK/unpacked" -type f -name nanocloud | head -n 1)
[ -n "$NEW_BINARY" ] || fail "the archive has no nanocloud binary"
reported=$("$NEW_BINARY" --version 2>/dev/null) || fail "the new binary does not run on this machine"
[ "$reported" = "nanocloud $VERSION" ] || fail "the new binary reports '$reported', expected nanocloud $VERSION"

# ------------------------------------------------------------ install

mkdir -p "$PREFIX"
# Written next to the target, then renamed: a running server keeps its old
# file, and the path is never half-written.
cp "$NEW_BINARY" "$PREFIX/.nanocloud.new"
chmod 755 "$PREFIX/.nanocloud.new"
mv -f "$PREFIX/.nanocloud.new" "$PREFIX/nanocloud"
say "Installed $PREFIX/nanocloud"

if [ "$WITH_SERVICE" = no ]; then
    say ""
    say "Start it with:  $PREFIX/nanocloud serve --data <directory for its data>"
    say "The first start prints the link that creates the administrator account."
    exit 0
fi

# ------------------------------------------------------------ service

if ! id "$SERVICE" >/dev/null 2>&1; then
    nologin=$(command -v nologin || echo /bin/false)
    if command -v useradd >/dev/null 2>&1; then
        useradd --system --user-group --home-dir "$DATA_DIR" --no-create-home \
            --shell "$nologin" "$SERVICE"
    else
        # BusyBox-style systems.
        addgroup -S "$SERVICE" && adduser -S -D -H -h "$DATA_DIR" -s "$nologin" -G "$SERVICE" "$SERVICE"
    fi
    say "Created system user '$SERVICE'"
fi

UNIT_SOURCE=$(find "$WORK/unpacked" -type f -name nanocloud.service | head -n 1)
[ -n "$UNIT_SOURCE" ] || fail "the archive has no nanocloud.service"
# The unit runs /usr/local/bin/nanocloud; follow --prefix.
sed "s|/usr/local/bin/nanocloud|$PREFIX/nanocloud|" "$UNIT_SOURCE" > "$WORK/nanocloud.service"
if [ -f "$UNIT_FILE" ] && cmp -s "$WORK/nanocloud.service" "$UNIT_FILE"; then
    :
else
    install -m 644 "$WORK/nanocloud.service" "$UNIT_FILE"
    say "Installed $UNIT_FILE"
fi

systemctl daemon-reload
if systemctl is-active --quiet "$SERVICE"; then
    systemctl restart "$SERVICE"
    say "Restarted the running service with $VERSION."
else
    systemctl enable --now --quiet "$SERVICE"
    say "Started the '$SERVICE' service (it starts at boot, too)."
fi

# Show the setup link of a first start.
link=""
tries=0
while [ $tries -lt 10 ]; do
    link=$(journalctl -u "$SERVICE" -n 100 --no-pager -o cat 2>/dev/null | grep -o 'http://[^ ]*/setup?token=[^ ]*' | tail -n 1) || true
    [ -n "$link" ] && break
    systemctl is-active --quiet "$SERVICE" || break
    tries=$((tries + 1))
    sleep 1
done

say ""
if [ -n "$link" ]; then
    say "Finish the setup in a browser (keep this link private):"
    say "  $link"
elif systemctl is-active --quiet "$SERVICE"; then
    say "NanoCloud is running. Its log:  journalctl -u $SERVICE"
else
    say "The service did not start. See:  journalctl -u $SERVICE"
    exit 1
fi
say ""
say "Data and config.toml:  $DATA_DIR"
say "Update later with:     sudo nanocloud update"
