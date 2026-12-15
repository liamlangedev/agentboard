#!/usr/bin/env bash
set -euo pipefail

repo="liamlangedev/agentboard"
install_dir="${AGENTBOARD_INSTALL_DIR:-$HOME/.local/bin}"
version="${AGENTBOARD_VERSION:-latest}"

command -v curl >/dev/null 2>&1 || { echo "install: curl is required" >&2; exit 1; }
command -v tar >/dev/null 2>&1 || { echo "install: tar is required" >&2; exit 1; }
command -v sha256sum >/dev/null 2>&1 || { echo "install: sha256sum is required" >&2; exit 1; }

case "$(uname -s):$(uname -m)" in
  Linux:x86_64|Linux:amd64) target="x86_64-unknown-linux-gnu" ;;
  *) echo "install: only Linux x86_64 release binaries are published currently" >&2; exit 1 ;;
esac

if [ "$version" = "latest" ]; then
  version="$(curl -fsSLo /dev/null -w '%{url_effective}' "https://github.com/${repo}/releases/latest")"
  version="${version##*/}"
fi
[[ "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "install: expected a published version like v0.1.0" >&2; exit 2; }

asset="agentboard-${version}-${target}.tar.gz"
base="https://github.com/${repo}/releases/download/${version}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

curl -fsSL "${base}/${asset}" -o "$tmp/$asset"
curl -fsSL "${base}/${asset}.sha256" -o "$tmp/$asset.sha256"
(
  cd "$tmp"
  read -r digest listed extra < "$asset.sha256"
  [[ "$digest" =~ ^[[:xdigit:]]{64}$ && "$listed" == "$asset" && -z "$extra" ]] || { echo 'install: invalid checksum file' >&2; exit 1; }
  printf '%s  %s\n' "$digest" "$asset" | sha256sum --strict -c -
  tar -xzf "$asset" -- "${asset%.tar.gz}/agentboard" "${asset%.tar.gz}/agentboard-gui"
)

mkdir -p "$install_dir"
install -m 0755 -- "$tmp/${asset%.tar.gz}/agentboard" "$tmp/${asset%.tar.gz}/agentboard-gui" "$install_dir/"

printf 'Installed AgentBoard %s to %s\n' "$version" "$install_dir"
printf 'Run: %s/agentboard doctor\n' "$install_dir"
