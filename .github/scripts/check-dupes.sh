#!/usr/bin/env bash
# Fail on duplicated production code that the current change introduces.
#
# Two ratchets run together:
#
# - `.github/scripts/jscpd-baseline.json` records the tolerated clones by token
#   fingerprint. A clone missing from it fails, so no new duplication lands.
# - `.github/scripts/dupe-cap.json` caps the total clone count. Every burn-down batch
#   lowers the cap, so the tolerated set must keep shrinking.
#
# Only production code is scanned. `.github/scripts/production-tree.py` mirrors `src/`
# with every `#[cfg(test)]` module truncated, and generated or test-only files
# are ignored by name.
#
# `.github/scripts/check-dupes.sh --update` rewrites the baseline and resets the cap to
# the current count. Do that only when a batch is fully verified.
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)
root=$(cd -- "$script_dir/../.." && pwd)
cd "$root"

baseline="$script_dir/jscpd-baseline.json"
cap_file="$script_dir/dupe-cap.json"
work="target/dupes"

jscpd=$(command -v jscpd || true)
if [ -z "$jscpd" ] && [ -x "$HOME/.local/bin/jscpd" ]; then
    jscpd="$HOME/.local/bin/jscpd"
fi
if [ -z "$jscpd" ]; then
    echo "jscpd is not installed. Install it with 'uv tool install jscpd' or 'cargo install jscpd'." >&2
    exit 2
fi

rm -rf "$work"
mkdir -p "$work/report"
python3 "$script_dir/production-tree.py" "$work/src"

# 12 lines and 80 tokens skip getters and short parallel arms. Keep these in
# step with the baseline and the cap.
args=(
    "$work/src" --format rust --min-lines 12 --min-tokens 80
    --ignore 'theme/assets.rs,ops/tests.rs'
    --reporters console,json --output "$work/report" --report-name report
    --fail-on-empty
)

if [ "${1:-}" = "--update" ]; then
    "$jscpd" "${args[@]}" --baseline "$baseline" --update-baseline >/dev/null
    count=$(python3 -c 'import json,sys;print(len(json.load(open(sys.argv[1]))["duplicates"]))' "$work/report/report.json")
    printf '{\n  "max": %s\n}\n' "$count" > "$cap_file"
    echo "baseline and cap updated: $count tolerated clones"
    exit 0
fi

if [ ! -f "$baseline" ] || [ ! -f "$cap_file" ]; then
    echo "Missing $baseline or $cap_file. Generate both with '.github/scripts/check-dupes.sh --update'." >&2
    exit 2
fi

"$jscpd" "${args[@]}" --baseline "$baseline" --fail-on-new-clones 0 >/dev/null

count=$(python3 -c 'import json,sys;print(len(json.load(open(sys.argv[1]))["duplicates"]))' "$work/report/report.json")
cap=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["max"])' "$cap_file")

if [ "$count" -gt "$cap" ]; then
    echo "duplication count $count is above the cap of $cap" >&2
    echo "Extract the shared code, or raise the cap only for a justified exception." >&2
    exit 1
fi

echo "duplicates: $count (cap $cap)"