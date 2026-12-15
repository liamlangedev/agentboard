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
  version="$(curl -fsSL "https://api.github.com/repos/${repo}/releases/latest" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1)"
  [ -n "$version" ] || { echo "install: could not determine latest release" >&2; exit 1; }
fi

asset="agentboard-${version}-${target}.tar.gz"
base="https://github.com/${repo}/releases/download/${version}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

curl -fL "${base}/${asset}" -o "$tmp/$asset"
curl -fL "${base}/${asset}.sha256" -o "$tmp/$asset.sha256"
(
  cd "$tmp"
  sha256sum -c "$asset.sha256"
  tar -xzf "$asset"
)

mkdir -p "$install_dir"
cp "$tmp/${asset%.tar.gz}/agentboard" "$install_dir/agentboard"
cp "$tmp/${asset%.tar.gz}/agentboard-gui" "$install_dir/agentboard-gui"
chmod 0755 "$install_dir/agentboard" "$install_dir/agentboard-gui"

printf 'Installed AgentBoard %s to %s\n' "$version" "$install_dir"
printf 'Run: %s/agentboard doctor\n' "$install_dir"
