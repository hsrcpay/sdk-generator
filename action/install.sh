#!/usr/bin/env bash
# Installs sdkgen for the GitHub Actions runner and puts it on PATH. Used by the `setup` and root actions.
#
# Inputs (env):
#   SDKGEN_VERSION   latest | vX | vX.Y | vX.Y.Z (default: latest)
#   SDKGEN_BINARY    use this binary instead of downloading one (self-hosted runners, testing)
#   SDKGEN_REPO      repository that publishes the releases (default: the action's own repository)
#   GH_TOKEN         token for the GitHub API (needed while the repository is private)
# Outputs (GITHUB_OUTPUT): version, path
set -euo pipefail

log() { echo "sdkgen: $*" >&2; }

if [[ -n "${SDKGEN_BINARY:-}" ]]; then
  [[ -x "$SDKGEN_BINARY" ]] || { log "SDKGEN_BINARY is not an executable: $SDKGEN_BINARY"; exit 1; }
  dir="$(cd "$(dirname "$SDKGEN_BINARY")" && pwd)"
  echo "$dir" >>"$GITHUB_PATH"
  version="$("$SDKGEN_BINARY" --version | awk '{print $2}')"
  log "using $SDKGEN_BINARY ($version)"
  { echo "version=v${version}"; echo "path=$SDKGEN_BINARY"; } >>"$GITHUB_OUTPUT"
  exit 0
fi

repo="${SDKGEN_REPO:?SDKGEN_REPO is not set}"
requested="${SDKGEN_VERSION:-latest}"
[[ -z "$requested" ]] && requested=latest

case "${RUNNER_OS:-}-${RUNNER_ARCH:-}" in
  Linux-X64) target=x86_64-unknown-linux-musl; ext=tar.gz ;;
  Linux-ARM64) target=aarch64-unknown-linux-musl; ext=tar.gz ;;
  macOS-ARM64) target=aarch64-apple-darwin; ext=tar.gz ;;
  macOS-X64) target=x86_64-apple-darwin; ext=tar.gz ;;
  Windows-X64) target=x86_64-pc-windows-gnu; ext=zip ;;
  *) log "no sdkgen build for ${RUNNER_OS:-?} ${RUNNER_ARCH:-?}; set SDKGEN_BINARY"; exit 1 ;;
esac

api() {
  local auth=()
  [[ -n "${GH_TOKEN:-}" ]] && auth=(-H "Authorization: Bearer ${GH_TOKEN}")
  curl -fsSL --retry 3 -H "Accept: application/vnd.github+json" "${auth[@]}" "https://api.github.com/repos/${repo}/$1"
}

# Newest release tag that matches the request: `latest`, a major (`v1`), a minor (`v1.2`) or an exact tag.
resolve() {
  if [[ "$requested" == latest ]]; then
    api "releases/latest" | jq -r '.tag_name'
  elif [[ "$requested" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+([-+].*)?$ ]]; then
    echo "v${requested#v}"
  elif [[ "$requested" =~ ^v?[0-9]+(\.[0-9]+)?$ ]]; then
    local prefix="v${requested#v}."
    api "releases?per_page=100" |
      jq -r --arg p "$prefix" '[.[] | select(.draft | not) | select(.prerelease | not) | .tag_name | select(startswith($p))]
        | sort_by(ltrimstr("v") | split(".") | map(tonumber? // 0)) | last // empty'
  else
    # A branch or commit of the action (`@main`): use the newest release.
    log "'$requested' is not a version; using the latest release"
    api "releases/latest" | jq -r '.tag_name'
  fi
}

tag="$(resolve)"
[[ -n "$tag" && "$tag" != null ]] || { log "no release of ${repo} matches ${requested}"; exit 1; }

cache="${RUNNER_TOOL_CACHE:-${RUNNER_TEMP:-/tmp}}/sdkgen/${tag}/${target}"
exe=sdkgen
[[ "$target" == *windows* ]] && exe=sdkgen.exe

if [[ ! -x "${cache}/${exe}" ]]; then
  asset="sdkgen-${tag}-${target}.${ext}"
  work="$(mktemp -d)"
  log "downloading ${asset} from ${repo}"
  if command -v gh >/dev/null && [[ -n "${GH_TOKEN:-}" ]]; then
    gh release download "$tag" -R "$repo" -p "$asset" -p "${asset}.sha256" -D "$work"
  else
    base="https://github.com/${repo}/releases/download/${tag}"
    curl -fsSL --retry 3 -o "${work}/${asset}" "${base}/${asset}"
    curl -fsSL --retry 3 -o "${work}/${asset}.sha256" "${base}/${asset}.sha256"
  fi
  (
    cd "$work"
    expected="$(awk '{print $1}' "${asset}.sha256")"
    actual="$( (sha256sum "$asset" 2>/dev/null || shasum -a 256 "$asset") | awk '{print $1}')"
    [[ "$expected" == "$actual" ]] || { log "checksum mismatch for ${asset}"; exit 1; }
    if [[ "$ext" == zip ]]; then unzip -q "$asset"; else tar -xzf "$asset"; fi
  )
  mkdir -p "$cache"
  cp "${work}/sdkgen-${tag}-${target}/${exe}" "${cache}/${exe}"
  chmod +x "${cache}/${exe}"
  rm -rf "$work"
fi

echo "$cache" >>"$GITHUB_PATH"
log "installed ${tag} (${target})"
{ echo "version=${tag}"; echo "path=${cache}/${exe}"; } >>"$GITHUB_OUTPUT"
