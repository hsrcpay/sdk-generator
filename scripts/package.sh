#!/usr/bin/env bash
# Builds the release binary for one target and packs it into dist/.
# Usage: scripts/package.sh <rust-target> <version-tag> [cargo|zigbuild]
set -euo pipefail
target="$1"
tag="$2"
builder="${3:-cargo}"
cd "$(dirname "$0")/.."

if [[ "$builder" == zigbuild ]]; then
  cargo zigbuild --release --locked --target "$target" -p sdkgen-cli
else
  cargo build --release --locked --target "$target" -p sdkgen-cli
fi

name="sdkgen-${tag}-${target}"
stage="dist/${name}"
rm -rf "$stage"
mkdir -p "$stage"
exe=sdkgen
[[ "$target" == *windows* ]] && exe=sdkgen.exe
cp "target/${target}/release/${exe}" README.md LICENSE "$stage/"

cd dist
if [[ "$target" == *windows* ]]; then
  archive="${name}.zip"
  (cd "$name" && zip -q -r "../${archive}" .)
else
  archive="${name}.tar.gz"
  tar -czf "$archive" "$name"
fi
rm -rf "$name"
if command -v sha256sum >/dev/null; then
  sha256sum "$archive" >"${archive}.sha256"
else
  shasum -a 256 "$archive" >"${archive}.sha256"
fi
echo "dist/${archive}"
