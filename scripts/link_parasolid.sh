#!/usr/bin/env bash
set -euo pipefail
if [[ $# -ne 1 ]]; then
  echo "usage: $0 /path/to/parasolid-rs" >&2
  exit 2
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
src="$(cd "$1" && pwd)"
dst="$root/integrations/parasolid-runner/vendor/parasolid-rs"
mkdir -p "$(dirname "$dst")"
rm -f "$dst"
ln -s "$src" "$dst"
echo "linked $dst -> $src"
