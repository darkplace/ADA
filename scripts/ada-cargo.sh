#!/usr/bin/env bash
# Disk-safe cargo wrapper for ADA. See docs/development.md (Cargo wrapper section).
#
#   scripts/ada-cargo.sh test --workspace
#
# It enforces the free-space floor, the single shared target and offline mode.
set -euo pipefail

next_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
target=${ADA_TARGET_DIR:-$HOME/.cache/ada/target}
min_free=${ADA_MIN_FREE_GB:-40}

avail_kb=$(df -Pk "$HOME" | awk 'NR == 2 { print $4 }')
avail_kb=${avail_kb:-0}
need_kb=$((min_free * 1024 * 1024))
if (( avail_kb < need_kb )); then
  avail=$((avail_kb / 1024 / 1024))
  printf 'ada-cargo: %sG free, need %sG. Run scripts/ada-clean.sh first.\n' \
    "$avail" "$min_free" >&2
  printf 'See docs/development.md (Cargo wrapper section).\n' >&2
  exit 75
fi

mkdir -p -- "$target" "$next_dir/.runtime/tmp"
export CARGO_TARGET_DIR=$target
export TMPDIR=$next_dir/.runtime/tmp
export CARGO_NET_OFFLINE=${CARGO_NET_OFFLINE:-true}

exec cargo "$@"
