#!/usr/bin/env bash
# Runs sdkgen for the root action: maps the action inputs to sdkgen's environment variables, writes a job summary
# and sets the `changed` output.
set -euo pipefail

command="${INPUT_COMMAND:-generate}"
case "$command" in
  generate | check | validate) ;;
  *) echo "sdkgen: command must be generate, check or validate (got $command)" >&2; exit 1 ;;
esac

args=("$command")
if [[ "$command" != validate ]]; then
  # Targets: space, comma or newline separated.
  read -r -a targets <<<"$(echo "${INPUT_TARGETS:-}" | tr ',\n' '  ')"
  args+=("${targets[@]}")
  report="${RUNNER_TEMP:-/tmp}/sdkgen-report.json"
  rm -f "$report"
  export SDKGEN_REPORT="$report"
  [[ "${INPUT_DIFF:-false}" == true ]] && args+=(--diff)
fi
[[ "${INPUT_STRICT:-false}" == true ]] && args+=(--strict)

# `set`: one key=value per line.
while IFS= read -r line; do
  line="${line#"${line%%[![:space:]]*}"}"
  [[ -n "$line" && "$line" != \#* ]] && args+=(--set "$line")
done <<<"${INPUT_SET:-}"

[[ -n "${INPUT_CONFIG:-}" ]] && export SDKGEN_CONFIG="$INPUT_CONFIG"
[[ -n "${INPUT_SPEC:-}" ]] && export SDKGEN_SPEC="$INPUT_SPEC"
[[ -n "${INPUT_OUT:-}" ]] && export SDKGEN_OUT="$INPUT_OUT"
[[ -n "${INPUT_PACKAGE_VERSION:-}" ]] && export SDKGEN_PACKAGE_VERSION="$INPUT_PACKAGE_VERSION"

status=0
sdkgen "${args[@]}" || status=$?

changed=false
if [[ -n "${report:-}" && -f "$report" ]]; then
  count="$(jq '[.[].report | (.created + .updated + .deleted) | length] | add // 0' "$report")"
  [[ "$count" -gt 0 ]] && changed=true
  if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
    {
      echo "### sdkgen ${command}"
      echo
      echo "| Target | Output | Created | Updated | Deleted | Unchanged |"
      echo "| --- | --- | --- | --- | --- | --- |"
      jq -r '.[] | "| \(.target) | `\(.out)` | \(.report.created|length) | \(.report.updated|length) | \(.report.deleted|length) | \(.report.unchanged|length) |"' "$report"
    } >>"$GITHUB_STEP_SUMMARY"
  fi
fi
echo "changed=${changed}" >>"$GITHUB_OUTPUT"
[[ -n "${report:-}" ]] && echo "report=${report}" >>"$GITHUB_OUTPUT"
exit "$status"
