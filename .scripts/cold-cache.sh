#!/usr/bin/env bash
# Cold-cache repro helper: drop kernel caches, then start tfm on one path.
#
#   .scripts/cold-cache.sh /bin            # dentry + inode caches (the listing cost)
#   MODE=3 .scripts/cold-cache.sh /bin     # also drop page cache (fully cold)
#   time .scripts/cold-cache.sh /bin       # timed, quit as soon as it paints
#
# Run it as your normal user; it asks sudo only for the cache drop.
# A warm control is the same command again without the drop:
#   time target/release/tfm /bin
set -euo pipefail

path=${1:-/bin}
mode=${MODE:-2}
binary=${TFM_BIN:-target/release/tfm}

case "$mode" in
  1 | 2 | 3) ;;
  *)
    echo "MODE must be 1, 2, or 3" >&2
    exit 2
    ;;
esac

if [[ ! -x "$binary" ]]; then
  echo "no executable at $binary (set TFM_BIN)" >&2
  exit 1
fi

sync
sudo sh -c "echo $mode > /proc/sys/vm/drop_caches"
printf 'dropped caches (mode %s), starting tfm on %s\n' "$mode" "$path" >&2
exec "$binary" "$path"