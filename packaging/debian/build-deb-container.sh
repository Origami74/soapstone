#!/usr/bin/env bash
# Build the .deb in the pinned container and check its glibc floor.
#
# The ContextVM SDK is a path dependency: its checkout is mounted beside this
# repository. Set SDK_DIR if it is not at ../rs-sdk.
#
# Usage: build-deb-container.sh
# Environment: SDK_DIR, OUTPUT_DIR (default deploy/), DOCKER_PLATFORM.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
# shellcheck source=../build-floor.env
. "$repo/packaging/build-floor.env"

sdk="${SDK_DIR:-$repo/../rs-sdk}"
[ -f "$sdk/Cargo.toml" ] || {
    echo "no ContextVM SDK checkout at $sdk; set SDK_DIR" >&2
    exit 1
}
sdk="$(cd "$sdk" && pwd)"
output="${OUTPUT_DIR:-$repo/deploy}"
mkdir -p "$output"
output="$(cd "$output" && pwd)"
command -v docker >/dev/null || { echo "docker is required" >&2; exit 1; }

version="$(awk -F'"' '/^version = /{print $2; exit}' "$repo/Cargo.toml")"
epoch="${SOURCE_DATE_EPOCH:-}"
# A build from git is versioned by its commit, so that apt sees an upgrade.
if git -C "$repo" rev-parse --verify --quiet HEAD >/dev/null 2>&1; then
    version="$version+git$(git -C "$repo" log -1 --format=%cd --date=format:%Y%m%d%H%M%S)"
    version="$version.$(git -C "$repo" rev-parse --short=12 HEAD)"
    [ -z "$(git -C "$repo" status --porcelain)" ] || version="$version.dirty"
    epoch="${epoch:-$(git -C "$repo" log -1 --format=%ct)}"
fi

platform=()
[ -z "${DOCKER_PLATFORM:-}" ] || platform=(--platform "$DOCKER_PLATFORM")

# Built from stdin: the image needs no file from the tree.
echo "=== Building the build image ===" >&2
image="$(docker build -q ${platform[@]+"${platform[@]}"} \
    --build-arg "BASE=$SOAPSTONE_BUILD_IMAGE" \
    --build-arg "RUST_TOOLCHAIN=$SOAPSTONE_RUST_TOOLCHAIN" \
    - <"$here/Dockerfile.build")"

# Caches are kept per architecture and base image.
key="$(printf '%s %s %s' "$SOAPSTONE_BUILD_IMAGE" "$SOAPSTONE_RUST_TOOLCHAIN" \
    "${DOCKER_PLATFORM:-native}" | cksum | cut -d' ' -f1)"

echo "=== Building soapstone $version ===" >&2
docker run --rm ${platform[@]+"${platform[@]}"} \
    -v "$repo:/build/soapstone:ro" \
    -v "$sdk:/build/rs-sdk:ro" \
    -v "$output:/out" \
    -v "soapstone-target-$key:/target" \
    -v "soapstone-registry-$key:/usr/local/cargo/registry" \
    -e CARGO_TARGET_DIR=/target \
    -e SOURCE_DATE_EPOCH="$epoch" \
    -w /build/soapstone \
    "$image" packaging/debian/build-in-container.sh "$version-1"
