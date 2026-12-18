#!/usr/bin/env bash
# Smoke test of the NanoCloud container image. It checks that the image:
#
#   1. reports the right version (`docker run <image> --version`),
#   2. is set up to run unprivileged (user 10001:10001),
#   3. starts on an empty volume and becomes healthy (the binary's own
#      `health` command, run inside the container),
#   4. answers /healthz through the published port, from outside,
#   5. prints the first-start setup link in its log,
#   6. stops cleanly (exit code 0) when it gets SIGTERM, as `docker stop`
#      sends it.
#
#   packaging/smoke-test-docker.sh <image> <expected version> [host port]
#
# Used by .github/workflows/docker-test.yml (on every pull request and before
# a release is published). It never pushes anything. It needs docker and curl.
#
# The image is built FROM scratch, so it has no shell and no curl: everything
# inside the container goes through `docker exec <container> /nanocloud ...`.

set -euo pipefail

image=$1
expected=$2
port=${3:-18080}

name="nanocloud-smoke-$$"
volume="$name-data"

# Always remove what the test created. On failure, show the container's log
# first, because it is usually the only clue to why the server did not start.
cleanup() {
    status=$?
    if [ "$status" -ne 0 ] && docker inspect "$name" >/dev/null 2>&1; then
        echo "--- container log ($name) ---" >&2
        docker logs "$name" >&2 || true
        echo "-----------------------------" >&2
    fi
    docker rm -f "$name" >/dev/null 2>&1 || true
    docker volume rm "$volume" >/dev/null 2>&1 || true
    exit "$status"
}
trap cleanup EXIT

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

# 1. The binary in the image is the version that is being released.
reported=$(docker run --rm "$image" --version | tr -d '\r')
[ "$reported" = "nanocloud $expected" ] ||
    fail "--version says '$reported', expected 'nanocloud $expected'"
echo "ok: $reported"

# 2. The image does not run as root (the Dockerfile sets USER 10001:10001).
user=$(docker image inspect --format '{{.Config.User}}' "$image")
[ "$user" = "10001:10001" ] || fail "image user is '$user', expected 10001:10001"
echo "ok: runs as $user"

# 3. Start it like a user would: an empty volume, the port published on
#    localhost only.
docker volume create "$volume" >/dev/null
docker run -d --name "$name" -p "127.0.0.1:$port:8080" -v "$volume:/data" "$image" >/dev/null

# Up to 60 s, since the first start creates the database. `docker exec` is
# used instead of waiting for the image's HEALTHCHECK, which only runs every
# 30 s.
healthy=false
for _ in $(seq 60); do
    if [ "$(docker inspect --format '{{.State.Running}}' "$name")" != true ]; then
        fail "the container stopped on its own (exit code $(docker inspect --format '{{.State.ExitCode}}' "$name"))"
    fi
    if docker exec "$name" /nanocloud health --timeout 2 >/dev/null 2>&1; then
        healthy=true
        break
    fi
    sleep 1
done
$healthy || fail "the server did not become healthy"
echo "ok: healthy inside the container"

# 4. The port mapping and the 0.0.0.0 bind work, seen from the host.
curl -fsS --max-time 5 "http://127.0.0.1:$port/healthz" >/dev/null ||
    fail "/healthz does not answer on the published port $port"
echo "ok: /healthz answers on the published port"

# 5. A first start prints the setup link. The log is read into a variable
#    first: piping `docker logs` straight into `grep -q` fails under
#    pipefail, since grep exits at the first match and docker logs then
#    dies of SIGPIPE writing the rest.
log=$(docker logs "$name" 2>&1)
grep -q "/setup?token=" <<<"$log" || fail "no setup link in the log"
echo "ok: setup link printed"

# 6. `docker stop` sends SIGTERM and waits 10 s before it kills the container.
#    A clean shutdown exits with 0 (a kill would give 137).
docker stop --time 10 "$name" >/dev/null
code=$(docker inspect --format '{{.State.ExitCode}}' "$name")
[ "$code" = 0 ] || fail "the server exited with code $code after SIGTERM, expected 0"
echo "ok: stopped cleanly"
