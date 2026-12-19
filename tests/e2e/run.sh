#!/usr/bin/env bash
# Generates the fixture SDKs and runs their end-to-end tests. Usage: tests/e2e/run.sh [typescript|rust ...]
set -euo pipefail
cd "$(dirname "$0")"
root="$(cd ../.. && pwd)"
cargo build --quiet --manifest-path "$root/Cargo.toml" -p sdkgen-cli
sdkgen="$root/target/debug/sdkgen"
targets=("${@:-typescript rust}")
for target in ${targets[@]}; do
  "$sdkgen" -q generate "$target"
  case "$target" in
    typescript)
      (cd typescript/out && bun install --silent && bun run typecheck)
      (cd typescript && bun test)
      ;;
    rust)
      (cd rust && cargo test --quiet)
      ;;
  esac
done
