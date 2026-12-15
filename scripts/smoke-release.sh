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
"$root/agentboard-gui" --help >/dev/null
