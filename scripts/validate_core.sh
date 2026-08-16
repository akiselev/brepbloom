#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

printf '\n== format source ==\n'
cargo fmt --all
printf '\n== formatting check ==\n'
cargo fmt --all -- --check
printf '\n== check all targets ==\n'
cargo check --workspace --all-targets
printf '\n== clippy correctness gate ==\n'
cargo clippy --workspace --all-targets -- -D clippy::correctness
printf '\n== tests ==\n'
cargo test --workspace --all-targets
printf '\n== docs ==\n'
cargo test --workspace --doc

printf '\n== CLI smoke ==\n'
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cargo run -q -p brepbloom -- import-cadfs fixtures/basic.fs --out "$tmp/basic.bbp"
cargo run -q -p brepbloom -- validate "$tmp/basic.bbp"
cargo run -q -p brepbloom -- inspect "$tmp/basic.bbp"
cargo run -q -p brepbloom -- execute "$tmp/basic.bbp" --mock --trace "$tmp/basic.bbtrace"
cargo run -q -p brepbloom -- generate --seed 123 --min 12 --max 12 --score 0 --out "$tmp/a.bbp"
cargo run -q -p brepbloom -- generate --seed 123 --min 12 --max 12 --score 0 --out "$tmp/b.bbp"
cmp "$tmp/a.bbp" "$tmp/b.bbp"
cargo run -q -p brepbloom -- mutate "$tmp/a.bbp" --kind add-boolean --seed 124 --out "$tmp/m.bbp"
cargo run -q -p brepbloom -- validate "$tmp/m.bbp"
mkdir "$tmp/programs" "$tmp/traces"
cp "$tmp/a.bbp" "$tmp/programs/a.bbp"
cargo run -q -p brepbloom -- execute "$tmp/a.bbp" --mock --trace "$tmp/traces/a.bbtrace"
cargo run -q -p brepbloom -- dataset "$tmp/programs" "$tmp/traces" --out "$tmp/train.jsonl"
python3 - <<PY
import json
from pathlib import Path
p=Path("$tmp/train.jsonl")
rows=[json.loads(x) for x in p.read_text().splitlines() if x.strip()]
assert rows, 'dataset exporter produced no rows'
assert all('action_kind' in x and 'outcome' in x for x in rows)
print(f'parsed {len(rows)} trajectory JSON records')
PY
printf '\ncore validation completed\n'
