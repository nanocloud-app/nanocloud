#!/bin/sh
# NanoCloud uninstaller for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/uninstall.sh | sh
#
# Removes what install.sh set up: the service (stopped and disabled), the
# binary and the install record. It reads that record, install.env, from
# ~/.config/nanocloud (user installs) or /etc/nanocloud (system installs, run
# with sudo).
#
# Your data and files are KEPT unless you say otherwise, and each is its own
# question:
#   data directory   database, accounts, config.toml, backups
#   storage          the files NanoCloud manages (may be a separate folder)
#
# Options (after `sh -s --` when piped):
#   --remove-data    also delete the data directory
#   --remove-files   also delete the storage directory (your files!)
#   -y, --yes        no questions; keeps data and files unless the two options
#                    above are given
#
# Questions are read from the terminal, so `curl ... | sh` works.

set -eu

LAUNCHD_LABEL=com.nanocloud.server
ASSUME_YES=no
REMOVE_DATA=""      # yes | no | "" (ask)
REMOVE_FILES=""
INTERACTIVE=no

# ------------------------------------------------------------ ui

say() { printf '%s\n' "$*"; }
warn() { printf '%s\n' "$*" >&2; }
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
Usage: uninstall.sh [--remove-data] [--remove-files] [--yes]
EOF
    exit "${1:-0}"
}

ui_detect_terminal() {
    if [ "$ASSUME_YES" = no ] && (: </dev/tty) 2>/dev/null; then
        INTERACTIVE=yes
    fi
}

# ask_yn QUESTION y|n: succeeds for yes; without a terminal, the default.
ask_yn() {
    if [ "$INTERACTIVE" = no ]; then [ "$2" = y ]; return; fi
    if [ "$2" = y ]; then hint="Y/n"; else hint="y/N"; fi
    while :; do
        printf '%s (%s): ' "$1" "$hint" >/dev/tty
        reply=""
        IFS= read -r reply </dev/tty || reply=""
        [ -n "$reply" ] || reply=$2
        case "$reply" in
            y|Y|yes|YES|Yes) return 0 ;;
            n|N|no|NO|No) return 1 ;;
        esac
        warn "Please answer y or n."
    done
}

# ------------------------------------------------------------ detect

detect_root() { [ "$(id -u)" = 0 ]; }

manifest_dir() {
    if [ "$1" = system ]; then
        printf '%s\n' /etc/nanocloud
    else
        printf '%s\n' "${XDG_CONFIG_HOME:-$HOME/.config}/nanocloud"
    fi
}

# manifest_load: reads install.env into MODE, BIN_DIR, DATA_DIR, ...
manifest_load() {
    MANIFEST=""
    for m in "$(manifest_dir user)/install.env" "$(manifest_dir system)/install.env"; do
        if [ -f "$m" ]; then MANIFEST=$m; break; fi
    done
    if [ -z "$MANIFEST" ]; then
        say "No NanoCloud installation record found (install.env), so there is"
        say "nothing for this script to remove. If you installed another way,"
        say "delete the binary and the data directory yourself."
        exit 0
    fi
    MODE="" BIN_DIR="" DATA_DIR="" STORAGE_DIR="" VERSION=""
    SERVICE_KIND=none SERVICE_FILE="" SERVICE_NAME=nanocloud
    SERVICE_USER="" SERVICE_USER_CREATED=""
    # shellcheck disable=SC1090
    . "$MANIFEST"
    # Records from before SERVICE_USER: the service always ran as its own
    # user, created by the installer.
    [ -n "$SERVICE_USER" ] || SERVICE_USER=$SERVICE_NAME
    [ -n "$SERVICE_USER_CREATED" ] || SERVICE_USER_CREATED=yes
}

# ------------------------------------------------------------ safety

# A folder is only deleted when it is clearly a NanoCloud one.
safe_to_delete() {
    d=$1
    case "$d" in
        ""|/|"$HOME"|/usr|/usr/*|/etc|/var|/var/lib|/home|/root|/opt|/bin|/lib|/tmp)
            return 1 ;;
    esac
    [ -d "$d" ] || return 1
    case "$d" in /*) ;; *) return 1 ;; esac
}

data_looks_right() {
    [ -f "$DATA_DIR/nanocloud.db" ] || [ -f "$DATA_DIR/config.toml" ]
}

# ------------------------------------------------------------ service

service_stop_and_remove() {
    case "$SERVICE_KIND" in
        none|"") return 0 ;;
        systemd_system)
            systemctl disable --now --quiet "$SERVICE_NAME" 2>/dev/null || true
            rm -f "$SERVICE_FILE"
            systemctl daemon-reload 2>/dev/null || true
            ;;
        systemd_user)
            systemctl --user disable --now --quiet "$SERVICE_NAME" 2>/dev/null || true
            rm -f "$SERVICE_FILE"
            systemctl --user daemon-reload 2>/dev/null || true
            ;;
        launchd)
            launchctl bootout "gui/$(id -u)/$LAUNCHD_LABEL" >/dev/null 2>&1 \
                || launchctl unload "$SERVICE_FILE" >/dev/null 2>&1 || true
            rm -f "$SERVICE_FILE"
            ;;
    esac
    say "Removed the service."
}

# service_remove_system_user: only the user the installer created; a user
# chosen with --service-user (www-data, an FTP user, ...) is kept.
service_remove_system_user() {
    [ "$SERVICE_USER_CREATED" = yes ] || return 0
    id "$SERVICE_USER" >/dev/null 2>&1 || return 0
    if command -v userdel >/dev/null 2>&1; then
        userdel "$SERVICE_USER" 2>/dev/null || true
    elif command -v deluser >/dev/null 2>&1; then
        deluser "$SERVICE_USER" >/dev/null 2>&1 || true
    fi
    say "Removed the system user '$SERVICE_USER'."
}

# ------------------------------------------------------------ remove

remove_binary() {
    for f in "$BIN_DIR/nanocloud" "$BIN_DIR/nanocloud.old" "$BIN_DIR/.nanocloud.new"; do
        if [ -e "$f" ]; then rm -f "$f"; say "Removed $f"; fi
    done
}

remove_dir() { # $1 what, $2 dir
    if ! safe_to_delete "$2"; then
        warn "Not deleting '$2': it does not look like a NanoCloud folder."
        return 0
    fi
    rm -rf "$2"
    say "Deleted $1: $2"
}

# ------------------------------------------------------------ main

main() {
    while [ $# -gt 0 ]; do
        case "$1" in
            --remove-data) REMOVE_DATA=yes; shift ;;
            --remove-files) REMOVE_FILES=yes; shift ;;
            -y|--yes) ASSUME_YES=yes; shift ;;
            -h|--help) usage 0 ;;
            *) warn "Unknown option: $1"; usage 2 ;;
        esac
    done
    ui_detect_terminal
    manifest_load

    if [ "$MODE" = system ] && ! detect_root; then
        fail "this is a system-wide installation; run the uninstaller with sudo"
    fi
    if [ "$MODE" != system ] && detect_root; then
        warn "Note: running as root, but this is a user installation (record: $MANIFEST)."
    fi

    say "NanoCloud ${VERSION:+$VERSION }was installed as:"
    say "  binary:   $BIN_DIR/nanocloud"
    say "  data:     $DATA_DIR"
    say "  storage:  $STORAGE_DIR"
    say "  service:  $SERVICE_KIND${SERVICE_FILE:+ ($SERVICE_FILE)}"
    say ""

    # Data and files: keep unless asked, and ask separately.
    if [ -z "$REMOVE_DATA" ]; then
        REMOVE_DATA=no
        if ask_yn "Also delete the data directory (accounts, database, config.toml)?" n; then REMOVE_DATA=yes; fi
    fi
    if [ -z "$REMOVE_FILES" ]; then
        REMOVE_FILES=no
        if [ "$STORAGE_DIR" != "$DATA_DIR/storage" ] || [ "$REMOVE_DATA" = yes ]; then
            if ask_yn "Also delete the storage directory (YOUR FILES, $STORAGE_DIR)?" n; then REMOVE_FILES=yes; fi
        fi
    fi
    if [ "$INTERACTIVE" = yes ] && ! ask_yn "Uninstall NanoCloud now?" y; then
        say "Nothing was changed."
        exit 0
    fi

    service_stop_and_remove
    remove_binary
    if [ "$REMOVE_FILES" = yes ]; then remove_dir "the storage directory" "$STORAGE_DIR"; fi
    if [ "$REMOVE_DATA" = yes ]; then
        if data_looks_right && [ "$STORAGE_DIR" = "$DATA_DIR/storage" ] \
            && [ "$REMOVE_FILES" = no ] && [ -d "$STORAGE_DIR" ]; then
            # The files live inside the data directory: delete the rest only.
            safe_to_delete "$DATA_DIR" \
                && find "$DATA_DIR" -mindepth 1 -maxdepth 1 ! -name storage -exec rm -rf {} +
            say "Deleted the data in $DATA_DIR; kept your files in $STORAGE_DIR"
        elif data_looks_right || [ ! -e "$DATA_DIR" ]; then
            remove_dir "the data directory" "$DATA_DIR"
        else
            warn "Not deleting '$DATA_DIR': it has no nanocloud.db or config.toml."
        fi
        [ "$SERVICE_KIND" = systemd_system ] && service_remove_system_user
    fi
    rm -f "$MANIFEST"
    rmdir "$(dirname "$MANIFEST")" 2>/dev/null || true

    say ""
    say "NanoCloud is uninstalled."
    if [ "$REMOVE_DATA" = no ]; then say "Kept the data:  $DATA_DIR"; fi
    if [ "$REMOVE_FILES" = no ] && [ -d "$STORAGE_DIR" ]; then
        say "Kept the files: $STORAGE_DIR"
    fi
    return 0
}

main "$@"
