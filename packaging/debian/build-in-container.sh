#!/usr/bin/env bash
# Run by build-deb-container.sh inside the build image.
set -euo pipefail

version="${1:?usage: build-in-container.sh VERSION}"
[ -n "${SOURCE_DATE_EPOCH:-}" ] || unset SOURCE_DATE_EPOCH

# Cargo judges path crates by file times, which say nothing across checkouts
# sharing a target volume: always compile them again.
cargo clean --release -p soapstone -p contextvm-sdk
cargo build --release --locked

staging="$(mktemp -d)"
cargo deb --no-build --deb-version "$version" --output "$staging"
packaging/debian/check-floor.sh "$staging"/*.deb
# Only a package that passed reaches the output directory.
cp "$staging"/*.deb /out/
echo "Built: $(basename "$staging"/*.deb)"
