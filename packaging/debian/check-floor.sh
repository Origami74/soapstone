#!/usr/bin/env bash
# Fail if a binary in a .deb needs a newer glibc than the declared floor.
# Needs dpkg-deb and readelf. Exit 2 means nothing could be checked.
#
# Usage: check-floor.sh PACKAGE.deb
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../build-floor.env
. "$here/../build-floor.env"
floor="${SOAPSTONE_GLIBC_FLOOR:?}"
deb="${1:?usage: check-floor.sh PACKAGE.deb}"

unpacked="$(mktemp -d)"
trap 'rm -rf "$unpacked"' EXIT
dpkg-deb -x "$deb" "$unpacked" || exit 2

checked=0
for file in "$unpacked"/usr/bin/*; do
    [ "$(head -c 4 "$file" | tail -c 3)" = ELF ] || continue
    # The version-needs table is what the dynamic loader enforces.
    need="$(readelf -W --version-info "$file" |
        grep -o 'Name: GLIBC_[0-9.]*' | sed 's/.*GLIBC_//' | sort -uV | tail -n 1)" || exit 2
    [ -n "$need" ] || { echo "no glibc requirement found in ${file##*/}" >&2; exit 2; }
    if [ "$(printf '%s\n%s\n' "$need" "$floor" | sort -V | tail -n 1)" != "$floor" ]; then
        echo "${file##*/} needs glibc $need, above the floor $floor" >&2
        exit 1
    fi
    echo "${file##*/} needs glibc $need (floor $floor)"
    checked=$((checked + 1))
done
[ "$checked" -gt 0 ] || { echo "no binary found in $deb" >&2; exit 2; }
