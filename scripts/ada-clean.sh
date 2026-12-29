#!/usr/bin/env bash
# Remove ADA build artifacts only. Never touches data or other projects.
# See docs/development.md (Cargo wrapper section). Run it when no build is active, after a phase is
# committed and pushed.
set -euo pipefail

next_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

# Resolve the real project root (primary checkout, not a worktree checkout).
project_root=${ADA_PROJECT_ROOT:-}
if [[ -z $project_root ]]; then
  if common=$(git -C "$next_dir" rev-parse --git-common-dir 2>/dev/null); then
    case $common in
      /*) ;;
      *) common="$next_dir/$common" ;;
    esac
    if common=$(cd -- "$common" 2>/dev/null && pwd); then
      project_root=$(cd -- "$(dirname -- "$common")" && pwd)
    fi
  fi
fi
if [[ -z $project_root || ! -d $project_root ]]; then
  if [[ -d $HOME/ADA ]]; then
    project_root=$HOME/ADA
  else
    project_root=$(cd -- "$next_dir" && pwd)
  fi
fi

target=${ADA_TARGET_DIR:-$HOME/.cache/ada/target}
target=$(realpath -m -- "$target")
allowed="$HOME/.cache/ada"
case "$target" in
  "$allowed"/*) ;;
  *) printf 'ada-clean: target outside ~/.cache/ada/; refusing.\n' >&2; exit 78 ;;
esac
if [[ ${1:-} == --dry-run ]]; then
  printf 'ada-clean: validated %s (dry-run)\n' "$target"
  exit 0
fi

if pgrep -x cargo >/dev/null || pgrep -x rustc >/dev/null; then
  printf 'ada-clean: cargo/rustc is running; refusing to delete build dirs.\n' >&2
  exit 1
fi

rm -rf -- "$target"
rm -rf -- "$next_dir/.runtime/tmp" "$next_dir/.runtime/logs"
rm -rf -- "$next_dir/apps/ada/logs" "$next_dir/apps/ada/.cache"

# Any target or cargo home inside the primary checkout or a worktree is a
# policy violation. Remove it too. The primary root and .ada/worktrees/* are
# both real trees; avoid walking the same worktree twice.
shopt -s nullglob
checkouts=("$project_root")
for w in "$project_root"/.ada/worktrees/*; do
  [ -d "$w" ] || continue
  checkouts+=("$w")
done
for w in "${checkouts[@]}"; do
  for p in \
    "$w/target" \
    "$w/.cargo-home" \
    "$w/.runtime/tmp" \
    "$w/.runtime/logs" \
    "$w/apps/ada/logs" \
    "$w/apps/ada/.cache"; do
    if [ -e "$p" ] || [ -L "$p" ]; then
      printf 'ada-clean: removing stray %s\n' "$p"
      rm -rf -- "$p"
    fi
  done
done

du -sh "$next_dir" 2>/dev/null || true
df -Pk "$HOME" | awk 'NR == 1 || NR == 2'
