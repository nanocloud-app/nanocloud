#!/usr/bin/env bash
# Smoke test of a release binary: it reports the right version, starts on
# an empty data directory, prints the setup link and answers /healthz.
#
#   packaging/smoke-test.sh <path to nanocloud binary> <expected version> [port]
#
# Used by the release workflow on every platform (Windows through Git Bash,
# ARM Linux through QEMU). Uses the binary's own `health` command, so it
# needs no curl.

set -euo pipefail

binary=$1
expected=$2
port=${3:-18080}

reported=$("$binary" --version | tr -d '\r')
if [ "$reported" != "nanocloud $expected" ]; then
    echo "FAIL: --version says '$reported', expected 'nanocloud $expected'" >&2
    exit 1
fi
echo "ok: $reported"

data=$(mktemp -d)
log="$data.log"
"$binary" serve --data "$data" --bind 127.0.0.1 --port "$port" >"$log" 2>&1 &
pid=$!
stop() { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; }
trap stop EXIT

# QEMU-emulated binaries start slowly; allow up to 60 s.
for _ in $(seq 60); do
    if "$binary" health --data "$data" --port "$port" --timeout 2 >/dev/null 2>&1; then
        echo "ok: /healthz answers"
        if grep -q "/setup?token=" "$log"; then
            echo "ok: setup link printed"
            exit 0
        fi
        echo "FAIL: no setup link in the log:" >&2
        cat "$log" >&2
        exit 1
    fi
    if ! kill -0 "$pid" 2>/dev/null; then
        break
    fi
    sleep 1
done

echo "FAIL: the server did not become healthy. Its log:" >&2
cat "$log" >&2
exit 1
