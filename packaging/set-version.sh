#!/bin/sh
# Bump the version for a release.
#
#   packaging/set-version.sh <version>        e.g. 4.1.0 or 4.1.0-rc.1
#
# Writes the version into Cargo.toml, runs `cargo check` (which updates
# Cargo.lock to match) and prints the steps that follow: commit, pull
# request, then tag the merged commit on main and push the tag.
#
# The release workflow (.github/workflows/release.yml) only builds a tag
# that matches Cargo.toml and points at a commit on main. Pushing the tag
# publishes the release, and a published release can never be changed or its
# tag reused.

set -eu

version=${1:-}
if ! printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'; then
    echo "usage: $0 <version>   (such as 4.1.0 or 4.1.0-rc.1, got '$version')" >&2
    exit 1
fi
tag="v$version"

cd "$(dirname "$0")/.."

current=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
if [ "$current" = "$version" ]; then
    echo "Cargo.toml is already at $version." >&2
    exit 1
fi
if git rev-parse -q --verify "refs/tags/$tag" > /dev/null; then
    echo "Tag $tag already exists. A released version cannot be reused." >&2
    exit 1
fi
if ! git diff --quiet HEAD -- Cargo.toml Cargo.lock; then
    echo "Cargo.toml or Cargo.lock has uncommitted changes. Commit or stash them first." >&2
    exit 1
fi

# The first `version =` line of the [package] table.
awk -v v="$version" '
    /^\[/ { pkg = ($0 == "[package]") }
    pkg && !done && /^version = "/ { $0 = "version = \"" v "\""; done = 1 }
    { print }' Cargo.toml > Cargo.toml.tmp
mv Cargo.toml.tmp Cargo.toml

echo "Cargo.toml: $current -> $version"
cargo check
git --no-pager diff --stat -- Cargo.toml Cargo.lock

branch=$(git rev-parse --abbrev-ref HEAD)
new_branch=""
[ "$branch" = main ] && new_branch="git switch -c version-$version && "

cat << EOF

Next steps:

1. Commit the bump and open a pull request:

     ${new_branch}git commit -m "Version $version" Cargo.toml Cargo.lock
     git push -u origin HEAD

2. Once it is merged, tag the merged commit on main:

     git switch main
     git pull --ff-only
     git tag -a $tag -m "NanoCloud $version"

3. Push the tag:

     git push origin $tag

   WARNING: pushing the tag starts the release workflow, which builds and
   PUBLISHES the GitHub release and the Docker Hub image. A published release
   is immutable: it cannot be changed or deleted, and the tag name
   $tag can never be used again. A mistake after that point costs a
   new version number.
EOF
