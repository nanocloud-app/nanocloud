#!/bin/sh
# NanoCloud installer for Linux and macOS. It asks a few questions and does not
# need root unless you want the system-wide autostart.
#
#   curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh | sh
#
# It checks for an existing installation, asks where to put the binary, the
# data and the files, which port to use and whether to start NanoCloud
# automatically, then downloads the release for this machine, verifies it
# against the release's SHA256SUMS and sets everything up.
#
# Two modes, picked from your answer about autostart and from who runs it:
#   user    no root; binary in ~/.local/bin, data in ~/.local/share/nanocloud;
#           autostart is a `systemd --user` service (Linux) or a LaunchAgent
#           (macOS)
#   system  run as root (sudo); binary in /usr/local/bin, data in
#           /var/lib/nanocloud; autostart is a systemd service with its own
#           `nanocloud` user (Linux)
#
# Options (after `sh -s --` when piped); each one skips its question:
#   --version X.Y.Z    install this release instead of the newest
#   --bin-dir DIR      where the binary goes
#   --data-dir DIR     the data directory (database, config.toml, backups)
#   --storage-dir DIR  where the files are kept (default: <data>/storage)
#   --port N           the port to listen on
#   --autostart        start automatically (at boot with root, else at login)
#   --no-autostart     do not set up a service
#   -y, --yes          no questions: use the defaults and the options above
#   --force            install even if NanoCloud is already installed
#
# Who owns the files (see docs/STORAGE_PERMISSIONS.md):
#   --shared           new files and folders are writable by the group
#                      (new_file_mode "0664", new_dir_mode "0775"), for a
#                      storage shared with an FTP server, a downloader, ...
#   --service-user U   system service only: run as this existing user
#                      instead of the dedicated `nanocloud` user
#   --service-group G  system service only: run with this group (default:
#                      the user's own group; with --shared on an existing
#                      storage, the storage folder's group)
#   --fix-permissions  system service only: make the existing items in the
#                      storage belong to the service's group and be writable
#                      by it (chgrp -R, chmod -R g+rwX, setgid on folders).
#                      Without it, existing files are never changed.
#
# An existing, non-empty storage folder is never chown'ed. In system mode
# the installer shows who owns it and asks how NanoCloud should run.
#
# If the installation fails (or is interrupted) after the first change, the
# installer undoes what this run did: the new binary (an earlier one is put
# back), the directories it created, config.toml (an earlier one is put
# back), the service and the service user. Existing data and storage are
# never deleted. Not undone: ownership changes inside a data directory of an
# earlier installation, and --fix-permissions on existing storage items.
#
# Questions are read from the terminal, so `curl ... | sh` works. Without a
# terminal the defaults are used, as with --yes.
#
# NANOCLOUD_RELEASES_URL points at another repository's API, like it does
# for `nanocloud update` (forks, mirrors, testing).
#
# The script is organised in groups of functions (ui_*, detect_*, release_*,
# config_*, service_*, manifest_*, rb_*), each doing one job, so the same
# steps can be written for other platforms.

set -eu

INSTALL_URL=https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.sh
REPO_API="${NANOCLOUD_RELEASES_URL:-https://api.github.com/repos/nanocloud-app/nanocloud}"
SERVICE=nanocloud
LAUNCHD_LABEL=com.nanocloud.server

# Settings; the empty ones are filled from options, questions or defaults.
VERSION=""
BIN_DIR=""
DATA_DIR=""
STORAGE_DIR=""
PORT=""
AUTOSTART=""        # yes | no
ASSUME_YES=no
FORCE=no
MODE=""             # user | system
SERVICE_KIND=none   # systemd_system | systemd_user | launchd | none
SERVICE_FILE=""
INTERACTIVE=no
ORIG_ARGS="$*"

# Who the system service runs as, and how new items are created.
SERVICE_USER=""          # default: $SERVICE (the dedicated user)
SERVICE_GROUP=""         # default: the user's own group
SERVICE_USER_CREATED=no  # yes if this installer created the user
PREV_USER_CREATED=""     # from an earlier installation's record
SHARED=""                # yes | no | "" (ask when the storage has files)
FIX_PERMISSIONS=no
STORAGE_EXISTED=no       # the storage folder existed with items in it

# What this run changed, for rb_rollback (see the rollback section).
RB_ACTIVE=no             # yes between the first change and the manifest
RB_DIRS=""               # directories this run created (top-most of each), newest first
RB_PERMS=""              # "dir|uid:gid|mode" of directories that already existed
RB_BIN=no                # the binary was (about to be) replaced
RB_BIN_PREV=no           # ... and an earlier one was saved in $WORK
RB_USER_NOW=no           # this run created the service user
RB_GROUP_ADDED=no        # this run added the service user to $SERVICE_GROUP
RB_CONFIG=no             # config.toml was (about to be) written
RB_CONFIG_BACKUP=""      # ... and the earlier one was moved here
RB_SERVICE=no            # the service file was (about to be) written
RB_SERVICE_PREV=no       # ... and an earlier one was saved in $WORK
RB_SERVICE_WAS_ACTIVE=no # the service was running before

# ------------------------------------------------------------ ui

say() { printf '%s\n' "$*"; }
warn() { printf '%s\n' "$*" >&2; }
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
Usage: install.sh [--version X.Y.Z] [--bin-dir DIR] [--data-dir DIR]
                  [--storage-dir DIR] [--port N] [--autostart | --no-autostart]
                  [--yes] [--force] [--shared] [--service-user USER]
                  [--service-group GROUP] [--fix-permissions]
EOF
    exit "${1:-0}"
}

ui_detect_terminal() {
    if [ "$ASSUME_YES" = no ] && (: </dev/tty) 2>/dev/null; then
        INTERACTIVE=yes
    fi
}

# ask QUESTION DEFAULT: the answer (or the default) is left in $REPLY.
ask() {
    if [ "$INTERACTIVE" = yes ]; then
        printf '%s [%s]: ' "$1" "$2" >/dev/tty
        REPLY=""
        IFS= read -r REPLY </dev/tty || REPLY=""
        [ -n "$REPLY" ] || REPLY=$2
    else
        REPLY=$2
    fi
}

# ask_yn QUESTION y|n: succeeds for yes.
ask_yn() {
    while :; do
        if [ "$2" = y ]; then hint="Y/n"; else hint="y/N"; fi
        ask "$1 ($hint)" "$2"
        case "$REPLY" in
            y|Y|yes|YES|Yes) return 0 ;;
            n|N|no|NO|No) return 1 ;;
        esac
        [ "$INTERACTIVE" = yes ] || return 1
        warn "Please answer y or n."
    done
}

# ask_path QUESTION DEFAULT: an absolute, plain path is left in $REPLY.
ask_path() {
    while :; do
        ask "$1" "$2"
        if check_path "$REPLY"; then return 0; fi
        [ "$INTERACTIVE" = yes ] || exit 1
    done
}

# check_path VALUE: expands ~, requires an absolute path of safe characters
# (they end up in unit files and TOML). The result is left in $REPLY.
check_path() {
    p=$1
    # shellcheck disable=SC2088  # literal "~/" is matched on purpose
    case "$p" in
        "~") p=$HOME ;;
        "~/"*) p="$HOME/${p#"~/"}" ;;
    esac
    case "$p" in
        /*) ;;
        *) warn "'$1' is not an absolute path."; return 1 ;;
    esac
    case "$p" in
        *[!A-Za-z0-9._/@+:,=-]*)
            warn "'$1' has characters this installer does not accept (spaces, quotes, % or \$). Use letters, digits and . _ / @ + : , = -"
            return 1 ;;
    esac
    while [ "$p" != / ] && [ "${p%/}" != "$p" ]; do p=${p%/}; done
    REPLY=$p
}

# ------------------------------------------------------------ detect

if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL --retry 2 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q -O "$2" "$1"; }
else
    fetch() { fail "curl or wget is needed"; }
fi

if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
    sha256() { fail "sha256sum or shasum is needed to verify the download"; }
fi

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
        x86_64|amd64) arch=x64 ;;
        aarch64|arm64) arch=arm64 ;;
        *) fail "no release for the $arch processor (64-bit x64 and ARM only)" ;;
    esac
    [ "$os-$arch" != macos-x64 ] || fail "no release for Intel Macs; Apple silicon only"
    OS=$os
    # Release asset names say `mac`, not `macos`.
    if [ "$os" = macos ]; then PLATFORM="mac-$arch"; else PLATFORM="$os-$arch"; fi
}

detect_root() { [ "$(id -u)" = 0 ]; }

# What autostart can be set up here.
detect_service_support() {
    CAN_SYSTEMD_SYSTEM=no
    CAN_SYSTEMD_USER=no
    CAN_LAUNCHD=no
    if [ "$OS" = linux ]; then
        [ -d /run/systemd/system ] && CAN_SYSTEMD_SYSTEM=yes
        if ! detect_root && command -v systemctl >/dev/null 2>&1 \
            && systemctl --user show-environment >/dev/null 2>&1; then
            CAN_SYSTEMD_USER=yes
        fi
    else
        command -v launchctl >/dev/null 2>&1 && CAN_LAUNCHD=yes
    fi
}

manifest_dir() {
    if [ "$1" = system ]; then
        printf '%s\n' /etc/nanocloud
    else
        printf '%s\n' "${XDG_CONFIG_HOME:-$HOME/.config}/nanocloud"
    fi
}

# Step 1: is NanoCloud already here? If so, point to `nanocloud update`.
detect_existing() {
    found=""
    if command -v nanocloud >/dev/null 2>&1; then
        found=$(command -v nanocloud)
    else
        for candidate in "$HOME/.local/bin/nanocloud" /usr/local/bin/nanocloud; do
            if [ -x "$candidate" ]; then found=$candidate; break; fi
        done
    fi
    manifest=""
    for m in "$(manifest_dir user)/install.env" "$(manifest_dir system)/install.env"; do
        if [ -f "$m" ]; then manifest=$m; break; fi
    done
    [ -n "$found" ] || [ -n "$manifest" ] || return 0

    say "NanoCloud is already installed:"
    if [ -n "$found" ]; then
        say "  binary:   $found"
        v=$("$found" --version 2>/dev/null) || v="(does not run)"
        say "  version:  $v"
    fi
    if [ -n "$manifest" ]; then
        # shellcheck disable=SC1090
        ( . "$manifest"
          say "  data:     ${DATA_DIR:-?}"
          say "  storage:  ${STORAGE_DIR:-?}"
          say "  port:     ${PORT:-?}"
          say "  service:  ${SERVICE_KIND:-none}"
          say "  mode:     ${MODE:-?}" )
        # USER:yes if an earlier installation created the service user.
        # Records from before SERVICE_USER_CREATED: the dedicated user was
        # always created by the installer.
        # shellcheck disable=SC1090
        PREV_USER_CREATED=$( . "$manifest"
            if [ "${MODE:-}" = system ] && [ "${SERVICE_KIND:-}" = systemd_system ]; then
                echo "${SERVICE_USER:-${SERVICE_NAME:-nanocloud}}:${SERVICE_USER_CREATED:-yes}"
            fi )
    fi
    say ""
    if [ "$FORCE" = yes ]; then
        say "Continuing because of --force."
        say ""
        return 0
    fi
    say "To update it, run:  nanocloud update"
    say "(a system-wide installation needs sudo: sudo nanocloud update)"
    say "To install again anyway, run this installer with --force."
    exit 0
}

# Is something listening on the port?
detect_port_listening() {
    if command -v ss >/dev/null 2>&1; then
        ss -ltn 2>/dev/null | awk -v p=":$1" '$4 ~ p"$" { found = 1 } END { exit !found }'
    elif command -v netstat >/dev/null 2>&1; then
        netstat -an 2>/dev/null | awk -v p="[.:]$1" '/LISTEN/ && $4 ~ p"$" { found = 1 } END { exit !found }'
    elif command -v lsof >/dev/null 2>&1; then
        lsof -nP -iTCP:"$1" -sTCP:LISTEN >/dev/null 2>&1
    else
        return 1
    fi
}

# Can this user listen on the port? A real bind is the most reliable test.
detect_port_free() {
    port=$1
    # Not on macOS: /usr/bin/python3 there can be a stub that opens the
    # "install developer tools" dialog. macOS lets any user listen on low
    # ports, so a "is something listening" check is enough there.
    if [ "$OS" = linux ] && command -v python3 >/dev/null 2>&1; then
        python3 -c 'import socket, sys
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("0.0.0.0", int(sys.argv[1])))' "$port" >/dev/null 2>&1
        return $?
    fi
    if [ "$port" -lt 1024 ] && ! detect_root && [ "$OS" = linux ]; then
        limit=$(cat /proc/sys/net/ipv4/ip_unprivileged_port_start 2>/dev/null || echo 1024)
        [ "$port" -ge "$limit" ] || return 1
    fi
    if detect_port_listening "$port"; then return 1; fi
    return 0
}

# ------------------------------------------------------------ questions

# Step 2 (the first question): autostart, which decides the mode.
ask_autostart() {
    MODE=user
    if detect_root; then
        [ "$OS" = linux ] || fail "on macOS run the installer as your normal user, without sudo"
        MODE=system
    fi

    # Is any service possible at all?
    possible=no
    if detect_root; then
        [ "$CAN_SYSTEMD_SYSTEM" = yes ] && possible=yes
    elif [ "$OS" = macos ]; then
        [ "$CAN_LAUNCHD" = yes ] && possible=yes
    else
        possible=yes   # as root (sudo) systemd is there, or as a user via systemd --user
    fi
    if [ "$possible" = no ]; then
        if [ "$AUTOSTART" = yes ]; then
            warn "Autostart is not possible here (no systemd or launchd); only installing."
        fi
        AUTOSTART=no
        return 0
    fi

    if [ -z "$AUTOSTART" ]; then
        if [ "$OS" = macos ]; then when="when you log in"; else when="at boot"; fi
        if ask_yn "Start NanoCloud automatically $when?" y; then AUTOSTART=yes; else AUTOSTART=no; fi
    fi
    [ "$AUTOSTART" = yes ] || return 0

    # Autostart at boot without root: sudo, or a service of the user's own.
    if [ "$MODE" = user ] && [ "$OS" = linux ]; then
        say ""
        say "Starting at boot as a system service needs root. Without root, a"
        say "service of your own can start NanoCloud at login (and at boot, if"
        say "an administrator runs: sudo loginctl enable-linger $(id -un))."
        choice=2
        if [ "$INTERACTIVE" = yes ]; then
            say "  1) restart this installer as root (prints the sudo command)"
            if [ "$CAN_SYSTEMD_USER" = yes ]; then
                say "  2) install a user-level service, no root"
                ask "Choose" 2
                choice=$REPLY
            else
                say "  (a user-level service is not available here: systemd --user is not running)"
                choice=1
            fi
        elif [ "$CAN_SYSTEMD_USER" = no ]; then
            warn "No user-level service is available here (systemd --user is not running); only installing."
            AUTOSTART=no
            return 0
        fi
        case "$choice" in
            1) show_sudo_command; exit 0 ;;
            2) ;;
            *) fail "please choose 1 or 2" ;;
        esac
    fi
}

show_sudo_command() {
    args="$ORIG_ARGS"
    case " $args " in *" --autostart "*) ;; *) args="--autostart $args" ;; esac
    say ""
    say "Run the installer again as root with:"
    if [ -f "$0" ] && [ "${0##*/}" != sh ]; then
        say "  sudo sh $0 $args"
    else
        say "  curl -fsSL $INSTALL_URL | sudo sh -s -- $args"
    fi
}

ask_paths() {
    if [ "$MODE" = system ]; then
        default_bin=/usr/local/bin
        default_data=/var/lib/nanocloud
    else
        default_bin="$HOME/.local/bin"
        default_data="${XDG_DATA_HOME:-$HOME/.local/share}/nanocloud"
    fi
    if [ -n "$BIN_DIR" ]; then check_path "$BIN_DIR" || exit 1; BIN_DIR=$REPLY
    else ask_path "Where to install the binary?" "$default_bin"; BIN_DIR=$REPLY; fi
    if [ -n "$DATA_DIR" ]; then check_path "$DATA_DIR" || exit 1; DATA_DIR=$REPLY
    else ask_path "Data directory (database, config.toml, backups)?" "$default_data"; DATA_DIR=$REPLY; fi
    if [ -n "$STORAGE_DIR" ]; then check_path "$STORAGE_DIR" || exit 1; STORAGE_DIR=$REPLY
    else ask_path "Storage directory (your files)?" "$DATA_DIR/storage"; STORAGE_DIR=$REPLY; fi
}

valid_port() {
    case "$1" in ''|*[!0-9]*) return 1 ;; esac
    [ "$1" -ge 1 ] && [ "$1" -le 65535 ]
}

ask_port() {
    if [ -n "$PORT" ]; then
        valid_port "$PORT" || fail "'$PORT' is not a port number"
        detect_port_free "$PORT" || fail "port $PORT is in use or not allowed for this user"
        return 0
    fi
    if detect_port_free 80; then
        default=80
    else
        say ""
        say "Port 80 (the default web port) is not available here: it is in use,"
        say "or needs root. Choose another port, such as 8080 or 9000."
        default=""
        for p in 8080 9000 8000 8888; do
            if detect_port_free "$p"; then default=$p; break; fi
        done
        [ -n "$default" ] || default=8080
    fi
    while :; do
        ask "Network port?" "$default"
        if ! valid_port "$REPLY"; then
            warn "'$REPLY' is not a port number."
        elif ! detect_port_free "$REPLY"; then
            warn "Port $REPLY is in use or not allowed for this user."
        else
            PORT=$REPLY
            return 0
        fi
        [ "$INTERACTIVE" = yes ] || exit 1
    done
}

choose_service_kind() {
    SERVICE_KIND=none
    [ "$AUTOSTART" = yes ] || return 0
    if [ "$MODE" = system ]; then
        SERVICE_KIND=systemd_system
        SERVICE_FILE=/etc/systemd/system/nanocloud.service
    elif [ "$OS" = macos ]; then
        SERVICE_KIND=launchd
        SERVICE_FILE="$HOME/Library/LaunchAgents/$LAUNCHD_LABEL.plist"
    else
        SERVICE_KIND=systemd_user
        SERVICE_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/nanocloud.service"
    fi
}

# Owner, group and mode of a path (GNU and BusyBox stat, then BSD stat).
path_owner() { stat -c %U "$1" 2>/dev/null || stat -f %Su "$1"; }
path_group() { stat -c %G "$1" 2>/dev/null || stat -f %Sg "$1"; }
path_mode() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }
path_ids() { stat -c %u:%g "$1" 2>/dev/null || stat -f %u:%g "$1"; }

group_exists() {
    if command -v getent >/dev/null 2>&1; then
        getent group "$1" >/dev/null 2>&1
    else
        grep -q "^$1:" /etc/group
    fi
}

# User and group names end up in the unit file.
check_name() {
    case "$1" in
        ''|-*|*[!A-Za-z0-9._-]*) fail "'$1' is not a user or group name this installer accepts" ;;
    esac
}

# Step: who the system service runs as and how new items are created. It
# asks only for a system service, when the storage already has items and no
# option decided it. Existing items are never changed here.
ask_ownership() {
    if [ -d "$STORAGE_DIR" ] && [ -n "$(ls -A "$STORAGE_DIR" 2>/dev/null)" ]; then
        STORAGE_EXISTED=yes
    fi
    if [ "$SERVICE_KIND" != systemd_system ]; then
        [ -z "$SERVICE_USER$SERVICE_GROUP" ] \
            || fail "--service-user and --service-group are for the system-wide service (sudo, with autostart)"
        [ "$FIX_PERMISSIONS" = no ] \
            || fail "--fix-permissions is for the system-wide service (sudo, with autostart); docs/STORAGE_PERMISSIONS.md shows the commands to run yourself"
        [ -n "$SHARED" ] || SHARED=no
        return 0
    fi

    if [ "$STORAGE_EXISTED" = yes ] && [ "$INTERACTIVE" = yes ] \
        && [ -z "$SERVICE_USER$SERVICE_GROUP$SHARED" ]; then
        owner=$(path_owner "$STORAGE_DIR")
        group=$(path_group "$STORAGE_DIR")
        say ""
        say "The storage folder already has items in it:"
        say "  $STORAGE_DIR  (owner $owner, group $group, mode $(path_mode "$STORAGE_DIR"))"
        say "How should NanoCloud run? Existing items are not changed."
        say "  1) as its own user '$SERVICE'; other programs keep their files"
        say "     (NanoCloud may not be able to rename or delete their items)"
        can_share=no
        case "$group" in root|wheel|UNKNOWN) ;; *) can_share=yes ;; esac
        if [ "$can_share" = yes ]; then
            say "  2) as '$SERVICE' with the group '$group': new items are writable by"
            say "     the group, for sharing with an FTP server, a downloader, ..."
        fi
        if [ "$owner" != root ] && [ "$owner" != UNKNOWN ]; then
            say "  3) as the owner of the folder, '$owner'"
        fi
        while :; do
            ask "Choose" 1
            case "$REPLY" in
                1) SHARED=no; break ;;
                2) if [ "$can_share" = yes ]; then
                       SHARED=yes; SERVICE_GROUP=$group; break
                   fi ;;
                3) if [ "$owner" != root ] && [ "$owner" != UNKNOWN ]; then
                       SHARED=no; SERVICE_USER=$owner; break
                   fi ;;
            esac
            warn "Please choose one of the numbers above."
        done
    fi

    [ -n "$SHARED" ] || SHARED=no
    [ -n "$SERVICE_USER" ] || SERVICE_USER=$SERVICE
    check_name "$SERVICE_USER"
    if [ "$SERVICE_USER" != "$SERVICE" ]; then
        id "$SERVICE_USER" >/dev/null 2>&1 \
            || fail "the user '$SERVICE_USER' does not exist; create it first, or leave out --service-user"
    fi
    if id "$SERVICE_USER" >/dev/null 2>&1 && [ "$(id -u "$SERVICE_USER")" = 0 ]; then
        fail "NanoCloud does not run as root; choose another user"
    fi
    if [ -z "$SERVICE_GROUP" ]; then
        if [ "$SHARED" = yes ] && [ "$STORAGE_EXISTED" = yes ]; then
            SERVICE_GROUP=$(path_group "$STORAGE_DIR")
        elif id "$SERVICE_USER" >/dev/null 2>&1; then
            SERVICE_GROUP=$(id -gn "$SERVICE_USER")
        else
            SERVICE_GROUP=$SERVICE   # created with the user
        fi
    fi
    check_name "$SERVICE_GROUP"
    [ "$SERVICE_GROUP" != root ] && [ "$SERVICE_GROUP" != wheel ] \
        || fail "NanoCloud does not run with the '$SERVICE_GROUP' group; choose another with --service-group"
    if [ "$SERVICE_GROUP" != "$SERVICE" ] || [ "$SERVICE_USER" != "$SERVICE" ]; then
        group_exists "$SERVICE_GROUP" \
            || fail "the group '$SERVICE_GROUP' does not exist; create it first (groupadd $SERVICE_GROUP)"
    fi
    if [ "$FIX_PERMISSIONS" = yes ]; then fix_permissions_check; fi
}

# The storage folders --fix-permissions refuses to touch.
fix_permissions_check() {
    case "$STORAGE_DIR" in
        /home/*/*) ;;
        /|/bin|/boot|/dev|/etc|/home|/home/*|/lib|/lib32|/lib64|/media|/mnt|/opt|/proc|/root|/root/*|/run|/sbin|/srv|/sys|/tmp|/usr|/usr/*|/var|/var/lib|/var/tmp)
            fail "--fix-permissions does not change $STORAGE_DIR; give NanoCloud a storage folder of its own" ;;
    esac
    case "$DATA_DIR/" in
        "$STORAGE_DIR"/*)
            fail "--fix-permissions: the data directory is inside the storage, and the database must stay private" ;;
    esac
}

summary() {
    say ""
    say "NanoCloud will be installed like this:"
    say "  binary:    $BIN_DIR/nanocloud"
    say "  data:      $DATA_DIR"
    say "  storage:   $STORAGE_DIR"
    say "  port:      $PORT"
    case "$SERVICE_KIND" in
        systemd_system) say "  autostart: systemd service (system-wide)"
                        say "  runs as:   user '$SERVICE_USER', group '$SERVICE_GROUP'" ;;
        systemd_user)   say "  autostart: systemd user service" ;;
        launchd)        say "  autostart: LaunchAgent (when you log in)" ;;
        none)           say "  autostart: no" ;;
    esac
    if [ "$SHARED" = yes ]; then
        say "  new items: writable by the group (files 0664, folders 0775)"
    else
        say "  new items: the system default (umask)"
    fi
    if [ "$STORAGE_EXISTED" = yes ]; then
        if [ "$FIX_PERMISSIONS" = yes ]; then
            say "  existing:  made group '$SERVICE_GROUP' and group-writable (--fix-permissions)"
        else
            say "  existing:  kept as they are (owner and permissions unchanged)"
        fi
    fi
    say ""
    if [ "$INTERACTIVE" = yes ]; then
        ask_yn "Continue?" y || { say "Nothing was changed."; exit 0; }
    fi
}

# ------------------------------------------------------------ rollback

# The installer records what it changes (RB_* above) and, if it stops with
# an error or is interrupted before the manifest is written, rb_rollback
# undoes it in reverse order. Every step is best effort: one that fails is
# skipped so the others still run.

# rb_mkdir DIR: mkdir -p that remembers what to remove again. A new
# directory is recorded by its top-most missing ancestor; for one that
# exists, its owner and mode are recorded, as the installer may change them.
rb_mkdir() {
    rb_p=$1
    if [ -d "$rb_p" ]; then
        RB_PERMS="$RB_PERMS
$rb_p|$(path_ids "$rb_p")|$(path_mode "$rb_p")"
        return 0
    fi
    # Something else (a file, a dangling link) is in the way: never ours.
    if [ -e "$rb_p" ] || [ -L "$rb_p" ]; then return 1; fi
    rb_top=$rb_p
    rb_parent=$(dirname "$rb_top")
    while [ ! -e "$rb_parent" ] && [ ! -L "$rb_parent" ] && [ "$rb_parent" != "$rb_top" ]; do
        rb_top=$rb_parent
        rb_parent=$(dirname "$rb_top")
    done
    # Recorded first, so a half-made path is cleaned up as well.
    RB_DIRS="$rb_top
$RB_DIRS"
    mkdir -p "$rb_p"
}

rb_rollback_service() {
    [ "$RB_SERVICE" = yes ] || return 0
    case "$SERVICE_KIND" in
        systemd_system|systemd_user)
            if [ "$SERVICE_KIND" = systemd_user ]; then sc="systemctl --user"; else sc="systemctl"; fi
            if [ "$RB_SERVICE_PREV" = yes ]; then
                cp -p "$WORK/service.prev" "$SERVICE_FILE" || true
                $sc daemon-reload || true
                if [ "$RB_SERVICE_WAS_ACTIVE" = yes ]; then $sc restart "$SERVICE" || true
                else $sc stop "$SERVICE" || true; fi
            else
                $sc disable --now "$SERVICE" >/dev/null 2>&1 || true
                rm -f "$SERVICE_FILE"
                $sc daemon-reload || true
            fi ;;
        launchd)
            uid=$(id -u)
            launchctl bootout "gui/$uid/$LAUNCHD_LABEL" >/dev/null 2>&1 \
                || launchctl unload "$SERVICE_FILE" >/dev/null 2>&1 || true
            if [ "$RB_SERVICE_PREV" = yes ]; then
                cp -p "$WORK/service.prev" "$SERVICE_FILE" || true
                if [ "$RB_SERVICE_WAS_ACTIVE" = yes ]; then
                    launchctl bootstrap "gui/$uid" "$SERVICE_FILE" >/dev/null 2>&1 \
                        || launchctl load -w "$SERVICE_FILE" >/dev/null 2>&1 || true
                fi
            else
                rm -f "$SERVICE_FILE"
            fi ;;
    esac
}

rb_rollback_user() {
    if [ "$RB_USER_NOW" = yes ]; then
        if command -v userdel >/dev/null 2>&1; then
            userdel "$SERVICE" >/dev/null 2>&1 || true
            if group_exists "$SERVICE"; then groupdel "$SERVICE" >/dev/null 2>&1 || true; fi
        else
            deluser "$SERVICE" >/dev/null 2>&1 || true
            if group_exists "$SERVICE"; then delgroup "$SERVICE" >/dev/null 2>&1 || true; fi
        fi
    elif [ "$RB_GROUP_ADDED" = yes ]; then
        if command -v gpasswd >/dev/null 2>&1; then
            gpasswd -d "$SERVICE" "$SERVICE_GROUP" >/dev/null 2>&1 || true
        else
            deluser "$SERVICE" "$SERVICE_GROUP" >/dev/null 2>&1 || true
        fi
    fi
}

rb_rollback() {
    set +e
    warn ""
    warn "The installation did not finish; undoing its changes ..."

    rb_rollback_service

    if [ "$RB_BIN" = yes ]; then
        rm -f "$BIN_DIR/.nanocloud.new"
        if [ "$RB_BIN_PREV" = yes ]; then
            cp -p "$WORK/nanocloud.prev" "$BIN_DIR/.nanocloud.prev" \
                && mv -f "$BIN_DIR/.nanocloud.prev" "$BIN_DIR/nanocloud"
        else
            rm -f "$BIN_DIR/nanocloud"
        fi
    fi

    if [ "$RB_CONFIG" = yes ]; then
        rm -f "$DATA_DIR/config.toml"
        if [ -n "$RB_CONFIG_BACKUP" ] && [ -f "$RB_CONFIG_BACKUP" ]; then
            mv -f "$RB_CONFIG_BACKUP" "$DATA_DIR/config.toml"
        fi
    fi

    # Directories this run made (newest first, so a nested one goes first).
    printf '%s\n' "$RB_DIRS" | while IFS= read -r d; do
        case "$d" in /?*) rm -rf "$d" ;; esac
    done
    # Owner and mode of directories that were already there.
    printf '%s\n' "$RB_PERMS" | while IFS='|' read -r d ids mode; do
        [ -n "$d" ] && [ -d "$d" ] || continue
        chown "$ids" "$d" 2>/dev/null
        chmod "$mode" "$d" 2>/dev/null
    done

    rb_rollback_user
    warn "Done: the changes of this run were undone."
}

# rb_exit: the EXIT trap. Rolls back when the script ends with an error
# before the manifest was written, then removes the temporary files.
rb_exit() {
    rb_status=$?
    trap - EXIT INT TERM
    if [ "$RB_ACTIVE" = yes ] && [ "$rb_status" -ne 0 ]; then
        rb_rollback
    fi
    if [ -n "${WORK:-}" ]; then rm -rf "$WORK"; fi
    exit "$rb_status"
}

# ------------------------------------------------------------ release

# release_download VERSION: leaves the verified binary in $NEW_BINARY.
release_download() {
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

    ARCHIVE="nanocloud-$VERSION-$PLATFORM.tar.gz"
    ARCHIVE_URL=$(release_asset_url "$ARCHIVE") || true
    SUMS_URL=$(release_asset_url SHA256SUMS) || true
    [ -n "$ARCHIVE_URL" ] || fail "release $VERSION has no download for $PLATFORM"
    [ -n "$SUMS_URL" ] || fail "release $VERSION has no SHA256SUMS, so its download cannot be verified"

    say "Downloading NanoCloud $VERSION ($PLATFORM) ..."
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
}

release_asset_url() {
    grep -o '"browser_download_url": *"[^"]*"' "$WORK/release.json" \
        | sed 's/.*"\([^"]*\)"$/\1/' \
        | grep "/$1\$" | head -n 1
}

# release_install_binary: the new file is written next to the target, then
# renamed, so a running server keeps its old file and the path is never
# half-written.
release_install_binary() {
    rb_mkdir "$BIN_DIR" 2>/dev/null || fail "cannot create $BIN_DIR (choose another folder, or run with sudo)"
    [ -w "$BIN_DIR" ] || fail "$BIN_DIR is not writable (choose another folder, or run with sudo)"
    # An earlier binary is saved, to be put back if the installation fails.
    if [ -f "$BIN_DIR/nanocloud" ]; then
        cp -p "$BIN_DIR/nanocloud" "$WORK/nanocloud.prev" && RB_BIN_PREV=yes
    fi
    RB_BIN=yes
    cp "$NEW_BINARY" "$BIN_DIR/.nanocloud.new"
    chmod 755 "$BIN_DIR/.nanocloud.new"
    mv -f "$BIN_DIR/.nanocloud.new" "$BIN_DIR/nanocloud"
    say "Installed $BIN_DIR/nanocloud"
}

# ------------------------------------------------------------ config

# config_prepare_dirs: the data and storage directories. For the system
# service the data directory belongs to the service user; the storage
# folder only when it is new or empty, so files shared with other programs
# keep their owners.
config_prepare_dirs() {
    rb_mkdir "$DATA_DIR" || fail "cannot create $DATA_DIR"
    rb_mkdir "$STORAGE_DIR" || fail "cannot create $STORAGE_DIR"
    # A shared group must not read the database.
    if [ "$SHARED" = yes ] || { [ -n "$SERVICE_GROUP" ] && [ "$SERVICE_GROUP" != "$SERVICE" ]; }; then
        chmod 700 "$DATA_DIR"
    else
        chmod 750 "$DATA_DIR"
    fi
    [ "$SERVICE_KIND" = systemd_system ] || return 0

    if [ -f "$DATA_DIR/nanocloud.db" ]; then
        # An earlier installation, maybe for another user: all of NanoCloud's
        # own data changes hands, the storage inside it does not.
        find "$DATA_DIR" -xdev -path "$STORAGE_DIR" -prune -o ! -type l \
            -exec chown "$SERVICE_USER:$SERVICE_GROUP" {} +
    else
        chown "$SERVICE_USER:$SERVICE_GROUP" "$DATA_DIR"
    fi

    if [ "$STORAGE_EXISTED" = no ]; then
        chown "$SERVICE_USER:$SERVICE_GROUP" "$STORAGE_DIR"
        # setgid: new items inside get the folder's group, whoever makes them.
        if [ "$SHARED" = yes ]; then chmod 2775 "$STORAGE_DIR"; fi
    elif [ "$FIX_PERMISSIONS" = yes ]; then
        config_fix_permissions
    else
        say "Kept the owner and permissions of the items in $STORAGE_DIR"
    fi
}

# config_fix_permissions (--fix-permissions): every item in the storage
# belongs to the service's group and is writable by it; folders get setgid
# so new items keep the group. Owners do not change. Symbolic links are not
# followed and other filesystems mounted inside are left alone.
config_fix_permissions() {
    fix_permissions_check
    say "Giving the items in $STORAGE_DIR to the group '$SERVICE_GROUP' ..."
    find "$STORAGE_DIR/" -xdev ! -type l -exec chgrp "$SERVICE_GROUP" {} +
    find "$STORAGE_DIR/" -xdev -type d -exec chmod g+rwxs {} +
    find "$STORAGE_DIR/" -xdev -type f -exec chmod g+rw {} +
    say "Done: the group '$SERVICE_GROUP' can change every item; owners are unchanged."
}

# config_write: config.toml with the answers. The server fills in the other
# settings with their defaults. An existing file is kept as a backup.
config_write() {
    file="$DATA_DIR/config.toml"
    RB_CONFIG=yes
    if [ -f "$file" ]; then
        backup="$file.bak-$(date +%Y%m%d%H%M%S)"
        mv "$file" "$backup"
        RB_CONFIG_BACKUP=$backup
        say "Kept the old config.toml as $backup"
    fi
    {
        echo "# NanoCloud configuration, written by install.sh."
        echo "# All other settings keep their defaults; see docs/CONFIGURATION.md."
        echo "# Restart NanoCloud after changing this file."
        echo
        echo "port = $PORT"
        if [ "$STORAGE_DIR" != "$DATA_DIR/storage" ]; then
            echo "storage_dir = '$STORAGE_DIR'"
        fi
        if [ "$SERVICE_KIND" = systemd_system ]; then
            echo
            echo "# The service may write only to this folder and the storage folder."
            echo "# After changing storage_dir, allow the new folder as well, or the"
            echo "# service fails to start: run 'nanocloud doctor' for the lines to"
            echo "# add with 'sudo systemctl edit nanocloud'."
        fi
        if [ "$SHARED" = yes ]; then
            echo
            echo "# New files and folders are writable by the group, for sharing the"
            echo "# storage with other programs; see docs/STORAGE_PERMISSIONS.md."
            echo 'new_file_mode = "0664"'
            echo 'new_dir_mode = "0775"'
        fi
    } > "$file"
    if [ "$SHARED" = yes ]; then chmod 600 "$file"; else chmod 640 "$file"; fi
    if [ "$SERVICE_KIND" = systemd_system ]; then
        chown "$SERVICE_USER:$SERVICE_GROUP" "$file"
    fi
}

# ------------------------------------------------------------ service

# service_create_system_user: the dedicated user, unless the service runs
# as another (existing) user. It runs before the directories are prepared,
# which are given to this user.
service_create_system_user() {
    [ "$SERVICE_KIND" = systemd_system ] || return 0
    [ "$SERVICE_USER" = "$SERVICE" ] || return 0
    if id "$SERVICE" >/dev/null 2>&1; then
        [ "$PREV_USER_CREATED" != "$SERVICE:yes" ] || SERVICE_USER_CREATED=yes
    else
        nologin=$(command -v nologin || echo /bin/false)
        if command -v useradd >/dev/null 2>&1; then
            useradd --system --user-group --home-dir "$DATA_DIR" --no-create-home \
                --shell "$nologin" "$SERVICE"
        else
            # BusyBox-style systems.
            addgroup -S "$SERVICE" && adduser -S -D -H -h "$DATA_DIR" -s "$nologin" -G "$SERVICE" "$SERVICE"
        fi
        RB_USER_NOW=yes
        SERVICE_USER_CREATED=yes
        say "Created system user '$SERVICE'"
    fi
    # With a shared group the user is also a member of it, so that
    # `sudo -u nanocloud nanocloud doctor` sees what the service sees.
    if [ "$SERVICE_GROUP" != "$SERVICE" ] \
        && ! id -Gn "$SERVICE" | tr ' ' '\n' | grep -qxF "$SERVICE_GROUP"; then
        if command -v usermod >/dev/null 2>&1; then
            usermod -a -G "$SERVICE_GROUP" "$SERVICE"
        else
            addgroup "$SERVICE" "$SERVICE_GROUP"
        fi
        RB_GROUP_ADDED=yes
        say "Added '$SERVICE' to the group '$SERVICE_GROUP'"
    fi
}

service_systemd_system_write() {
    case "$DATA_DIR $STORAGE_DIR" in
        /home/*|/root/*|*" /home/"*|*" /root/"*) home_protection=read-only ;;
        *) home_protection=yes ;;
    esac
    # A shared storage uses setgid folders; RestrictSUIDSGID=yes would stop
    # NanoCloud from keeping that bit when it sets new_dir_mode.
    if [ "$SHARED" = yes ]; then
        suid_line="# RestrictSUIDSGID is off: the shared storage uses setgid folders."
    else
        suid_line="RestrictSUIDSGID=yes"
    fi
    {
        cat <<EOF
# systemd unit for NanoCloud, written by install.sh. Settings go in
# $DATA_DIR/config.toml. To change this unit use
# \`sudo systemctl edit nanocloud\` (kept across reinstalls).
[Unit]
Description=NanoCloud file manager
Documentation=https://github.com/nanocloud-app/nanocloud
Wants=network-online.target
After=network-online.target

[Service]
Type=simple
User=$SERVICE_USER
Group=$SERVICE_GROUP
Environment=NANOCLOUD_DATA=$DATA_DIR
ExecStart=$BIN_DIR/nanocloud serve
Restart=on-failure
RestartSec=5s
TimeoutStopSec=30s

# Hardening: the server can write only to its data and storage directories.
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=$home_protection
ReadWritePaths=$DATA_DIR $STORAGE_DIR
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
$suid_line
RestrictRealtime=yes
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
# New items get 0640/0750 unless config.toml sets new_file_mode and
# new_dir_mode (see docs/STORAGE_PERMISSIONS.md).
UMask=0027
EOF
        if [ "$PORT" -lt 1024 ]; then
            echo "AmbientCapabilities=CAP_NET_BIND_SERVICE"
            echo "CapabilityBoundingSet=CAP_NET_BIND_SERVICE"
        else
            echo "CapabilityBoundingSet="
        fi
        cat <<'EOF'

[Install]
WantedBy=multi-user.target
EOF
    } > "$SERVICE_FILE"
}

service_systemd_user_write() {
    mkdir -p "$(dirname "$SERVICE_FILE")"
    cat > "$SERVICE_FILE" <<EOF
# systemd user unit for NanoCloud, written by install.sh. Settings go in
# $DATA_DIR/config.toml.
[Unit]
Description=NanoCloud file manager
Documentation=https://github.com/nanocloud-app/nanocloud

[Service]
Type=simple
Environment=NANOCLOUD_DATA=$DATA_DIR
ExecStart=$BIN_DIR/nanocloud serve
Restart=on-failure
RestartSec=5s
TimeoutStopSec=30s
NoNewPrivileges=yes
PrivateTmp=yes

[Install]
WantedBy=default.target
EOF
}

service_launchd_write() {
    mkdir -p "$(dirname "$SERVICE_FILE")"
    cat > "$SERVICE_FILE" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$LAUNCHD_LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>$BIN_DIR/nanocloud</string>
        <string>--data</string>
        <string>$DATA_DIR</string>
        <string>serve</string>
    </array>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>StandardOutPath</key><string>$DATA_DIR/nanocloud.log</string>
    <key>StandardErrorPath</key><string>$DATA_DIR/nanocloud.log</string>
</dict>
</plist>
EOF
}

# service_install: writes the service file and starts the service now.
service_install() {
    [ "$SERVICE_KIND" != none ] || return 0
    # An earlier service file and state are kept, to be put back on failure.
    if [ -f "$SERVICE_FILE" ]; then
        cp -p "$SERVICE_FILE" "$WORK/service.prev" && RB_SERVICE_PREV=yes
    fi
    if service_is_active; then RB_SERVICE_WAS_ACTIVE=yes; fi
    RB_SERVICE=yes
    case "$SERVICE_KIND" in
        systemd_system)
            service_systemd_system_write
            say "Installed $SERVICE_FILE"
            systemctl daemon-reload
            if systemctl is-active --quiet "$SERVICE"; then
                systemctl restart "$SERVICE"
            else
                systemctl enable --now --quiet "$SERVICE"
            fi
            say "Started the '$SERVICE' service (it starts at boot, too)."
            ;;
        systemd_user)
            service_systemd_user_write
            say "Installed $SERVICE_FILE"
            systemctl --user daemon-reload
            systemctl --user enable --now --quiet "$SERVICE"
            say "Started the '$SERVICE' user service (it starts when you log in)."
            if command -v loginctl >/dev/null 2>&1 \
                && ! loginctl show-user "$(id -un)" -p Linger 2>/dev/null | grep -q yes; then
                say "To start it at boot, without logging in, an administrator runs:"
                say "  sudo loginctl enable-linger $(id -un)"
            fi
            ;;
        launchd)
            service_launchd_write
            say "Installed $SERVICE_FILE"
            uid=$(id -u)
            launchctl bootout "gui/$uid/$LAUNCHD_LABEL" >/dev/null 2>&1 || true
            launchctl bootstrap "gui/$uid" "$SERVICE_FILE" 2>/dev/null \
                || launchctl load -w "$SERVICE_FILE"
            say "Started NanoCloud (it starts when you log in)."
            ;;
    esac
}

service_is_active() {
    case "$SERVICE_KIND" in
        systemd_system) systemctl is-active --quiet "$SERVICE" ;;
        systemd_user) systemctl --user is-active --quiet "$SERVICE" ;;
        launchd) launchctl list 2>/dev/null | grep -q "$LAUNCHD_LABEL" ;;
        *) return 1 ;;
    esac
}

service_log_hint() {
    case "$SERVICE_KIND" in
        systemd_system) echo "journalctl -u $SERVICE" ;;
        systemd_user) echo "journalctl --user -u $SERVICE" ;;
        launchd) echo "cat $DATA_DIR/nanocloud.log" ;;
    esac
}

# service_setup_link: the link of the first start, from the service's log.
service_setup_link() {
    case "$SERVICE_KIND" in
        systemd_system) journalctl -u "$SERVICE" -n 100 --no-pager -o cat 2>/dev/null ;;
        systemd_user)
            journalctl --user -u "$SERVICE" -n 100 --no-pager -o cat 2>/dev/null
            systemctl --user status "$SERVICE" --no-pager -n 50 2>/dev/null ;;
        launchd) cat "$DATA_DIR/nanocloud.log" 2>/dev/null ;;
    esac | grep -o 'http://[^ ]*/setup?token=[^ ]*' | tail -n 1
}

# ------------------------------------------------------------ manifest

# manifest_write: what was installed where, for the uninstaller and for
# nanocloud itself, which takes DATA_DIR as the default data directory of
# every command (src/install_record.rs reads this format).
manifest_write() {
    dir=$(manifest_dir "$MODE")
    mkdir -p "$dir"
    {
        echo "# Written by install.sh; read by the uninstaller and by nanocloud,"
        echo "# whose commands use DATA_DIR unless given --data."
        echo "MODE='$MODE'"
        echo "VERSION='$VERSION'"
        echo "BIN_DIR='$BIN_DIR'"
        echo "DATA_DIR='$DATA_DIR'"
        echo "STORAGE_DIR='$STORAGE_DIR'"
        echo "PORT='$PORT'"
        echo "SERVICE_KIND='$SERVICE_KIND'"
        echo "SERVICE_FILE='$SERVICE_FILE'"
        echo "SERVICE_NAME='$SERVICE'"
        if [ "$SERVICE_KIND" = systemd_system ]; then
            echo "SERVICE_USER='$SERVICE_USER'"
            echo "SERVICE_GROUP='$SERVICE_GROUP'"
            echo "SERVICE_USER_CREATED='$SERVICE_USER_CREATED'"
        fi
        echo "SHARED='$SHARED'"
    } > "$dir/install.env"
}

# ------------------------------------------------------------ finish

# finish_check_storage: for an existing storage, `nanocloud doctor` as the
# service's user tells whether NanoCloud can change the items at its top.
finish_check_storage() {
    [ "$STORAGE_EXISTED" = yes ] || return 0
    if [ "$SERVICE_KIND" = systemd_system ]; then
        command -v setpriv >/dev/null 2>&1 || return 0
        status=0
        setpriv --reuid="$SERVICE_USER" --regid="$SERVICE_GROUP" --init-groups \
            "$BIN_DIR/nanocloud" --data "$DATA_DIR" doctor --top-level >/dev/null 2>&1 \
            || status=$?
        if [ "$SERVICE_USER" = "$SERVICE" ]; then
            how="sudo -u $SERVICE_USER $BIN_DIR/nanocloud --data $DATA_DIR doctor"
        else
            how="sudo -u $SERVICE_USER -g $SERVICE_GROUP $BIN_DIR/nanocloud --data $DATA_DIR doctor"
        fi
    else
        status=0
        "$BIN_DIR/nanocloud" --data "$DATA_DIR" doctor --top-level >/dev/null 2>&1 || status=$?
        how="$BIN_DIR/nanocloud --data $DATA_DIR doctor"
    fi
    if [ "$status" = 3 ]; then
        say ""
        say "Note: NanoCloud cannot change some of the existing items in the storage"
        say "(their owner or permissions). See which ones, and how to fix them:"
        say "  $how"
        say "and docs/STORAGE_PERMISSIONS.md."
    fi
}

finish() {
    say ""
    if [ "$SERVICE_KIND" = none ]; then
        say "Start NanoCloud with:"
        say "  $BIN_DIR/nanocloud --data $DATA_DIR serve"
        say "The first start prints the link that creates the administrator account."
    else
        link=""
        tries=0
        while [ $tries -lt 10 ]; do
            link=$(service_setup_link) || true
            [ -n "$link" ] && break
            service_is_active || break
            tries=$((tries + 1))
            sleep 1
        done
        if [ -n "$link" ]; then
            say "Finish the setup in a browser (keep this link private):"
            say "  $link"
        elif service_is_active; then
            say "NanoCloud is running. Its log:  $(service_log_hint)"
        else
            warn "The service did not start. See:  $(service_log_hint)"
            exit 1
        fi
    fi
    say ""
    say "Data and config.toml:  $DATA_DIR"
    say "Files:                 $STORAGE_DIR"
    finish_check_storage
    if [ "$MODE" = system ]; then
        say "Update later with:     sudo nanocloud update"
    else
        say "Update later with:     nanocloud update"
        case ":$PATH:" in
            *":$BIN_DIR:"*) ;;
            *) say ""
               say "Note: $BIN_DIR is not in your PATH. Add it, e.g.:"
               say "  export PATH=\"$BIN_DIR:\$PATH\"" ;;
        esac
    fi
}

# ------------------------------------------------------------ main

main() {
    while [ $# -gt 0 ]; do
        case "$1" in
            --version) [ $# -ge 2 ] || fail "--version needs a value"; VERSION="${2#v}"; shift 2 ;;
            --bin-dir) [ $# -ge 2 ] || fail "--bin-dir needs a value"; BIN_DIR="$2"; shift 2 ;;
            --data-dir) [ $# -ge 2 ] || fail "--data-dir needs a value"; DATA_DIR="$2"; shift 2 ;;
            --storage-dir) [ $# -ge 2 ] || fail "--storage-dir needs a value"; STORAGE_DIR="$2"; shift 2 ;;
            --port) [ $# -ge 2 ] || fail "--port needs a value"; PORT="$2"; shift 2 ;;
            --autostart) AUTOSTART=yes; shift ;;
            --no-autostart) AUTOSTART=no; shift ;;
            -y|--yes) ASSUME_YES=yes; shift ;;
            --force) FORCE=yes; shift ;;
            --shared) SHARED=yes; shift ;;
            --service-user) [ $# -ge 2 ] || fail "--service-user needs a value"; SERVICE_USER="$2"; shift 2 ;;
            --service-group) [ $# -ge 2 ] || fail "--service-group needs a value"; SERVICE_GROUP="$2"; shift 2 ;;
            --fix-permissions) FIX_PERMISSIONS=yes; shift ;;
            -h|--help) usage 0 ;;
            *) warn "Unknown option: $1"; usage 2 ;;
        esac
    done

    detect_platform
    ui_detect_terminal
    detect_existing
    detect_service_support

    ask_autostart
    ask_paths
    ask_port
    choose_service_kind
    ask_ownership
    summary

    WORK=$(mktemp -d 2>/dev/null || mktemp -d -t nanocloud)
    # An error, Ctrl-C or kill from here on goes through rb_exit, which
    # undoes the changes made so far.
    trap rb_exit EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    release_download
    RB_ACTIVE=yes
    release_install_binary
    service_create_system_user
    config_prepare_dirs
    config_write
    service_install
    manifest_write
    # Installed and recorded: the uninstaller takes over. If the service
    # does not start, finish says so and the files stay for inspection.
    RB_ACTIVE=no
    finish
}

main "$@"
