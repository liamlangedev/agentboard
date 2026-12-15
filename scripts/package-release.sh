#!/usr/bin/env bash
set -euo pipefail

version="${1:?usage: package-release.sh vX.Y.Z [output-dir]}"
out="${2:-dist}"
target="x86_64-unknown-linux-gnu"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
package="agentboard-${version}-${target}"
archive="${out}/${package}.tar.gz"

[[ "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "package-release: expected vX.Y.Z" >&2; exit 2; }
[[ -x "$root/target/release/agentboard" ]] || { echo "package-release: release CLI is missing; build it first" >&2; exit 1; }
[[ -x "$root/target/release/agentboard-gui" ]] || { echo "package-release: release GUI is missing; build it first" >&2; exit 1; }

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$out" "$stage/$package"
cp "$root/target/release/agentboard" "$root/target/release/agentboard-gui" "$root/LICENSE" "$root/CHANGELOG.md" "$stage/$package/"
tar -C "$stage" -czf "$archive" "$package"
(cd "$out" && sha256sum "$package.tar.gz" > "$package.tar.gz.sha256")
printf '%s\n' "$archive"
