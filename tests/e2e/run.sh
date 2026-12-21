#!/usr/bin/env bash
# Generates the fixture SDKs and runs their checks and end-to-end tests.
# Usage: tests/e2e/run.sh [typescript|rust|python|go|php|java ...] (default: all).
# Needs: cargo, bun (typescript), uv (python), go (go), php + composer (php), java + gradle (java).
set -euo pipefail
cd "$(dirname "$0")"
root="$(cd ../.. && pwd)"
cargo build --quiet --manifest-path "$root/Cargo.toml" -p sdkgen-cli
sdkgen="$root/target/debug/sdkgen"
targets=("${@:-typescript rust python go php java}")

# The Python, Go, PHP and Java suites talk to one shared mock server (mock/server.py) on a free port.
start_mock() {
  [ -n "${ACME_MOCK_URL:-}" ] && return
  local log
  log="$(mktemp)"
  python3 mock/server.py >"$log" 2>&1 &
  mock_pid=$!
  trap 'kill "$mock_pid" 2>/dev/null || true' EXIT
  for _ in $(seq 1 100); do
    ACME_MOCK_URL="$(grep -o 'http://[0-9.:]*' "$log" || true)"
    [ -n "$ACME_MOCK_URL" ] && break
    sleep 0.1
  done
  [ -n "$ACME_MOCK_URL" ] || { cat "$log"; echo "mock server did not start" >&2; exit 1; }
  export ACME_MOCK_URL
}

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
    python)
      start_mock
      (
        cd python
        [ -d .venv ] || uv venv --quiet .venv
        uv pip install --quiet --python .venv/bin/python -e ./out pytest mypy
        .venv/bin/mypy --strict out/src test_e2e.py
        .venv/bin/pytest --quiet test_e2e.py
      )
      ;;
    go)
      start_mock
      (cd go/out && go vet ./... && test -z "$(gofmt -l .)")
      (cd go && go vet ./... && go test -count=1 ./...)
      ;;
    php)
      start_mock
      (
        cd php
        composer install --quiet --no-interaction --no-progress
        vendor/bin/phpstan analyse --no-progress --memory-limit=1G
        vendor/bin/phpunit
      )
      ;;
    java)
      start_mock
      (
        cd java
        # The generated build compiles with -Xlint:all; any warning fails the run.
        warnings="$(cd out && gradle --quiet --console=plain compileJava 2>&1 | grep -v '^Picked up' || true)"
        if grep -q 'warning:' <<<"$warnings"; then echo "$warnings" >&2; exit 1; fi
        gradle --quiet --console=plain test
      )
      ;;
    *)
      echo "unknown target $target" >&2
      exit 1
      ;;
  esac
done
