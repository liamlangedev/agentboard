#!/usr/bin/env bash
set -euo pipefail

archive="${1:?usage: smoke-release.sh archive.tar.gz}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

name="$(basename -- "$archive")"
cd "$(dirname -- "$archive")"
sha256sum --strict -c "$name.sha256"
tar -xzf "$name" -C "$tmp"
root="$tmp/${name%.tar.gz}"
version="${name#agentboard-}"
version="${version%%-*}"
test "$("$root/agentboard" --version)" = "agentboard ${version#v}"
"$root/agentboard" --help >/dev/null
timeout 30s xvfb-run -a env \
  AGENTBOARD_CONFIG="$tmp/absent.toml" \
  AGENTBOARD_DATA_DIR="$tmp/data" \
  AGENTBOARD_GUI_SHOT="$tmp/gui.png" \
  AGENTBOARD_GUI_SIZE=800x600 \
  "$root/agentboard-gui"
test -s "$tmp/gui.png"
