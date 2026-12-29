#!/usr/bin/env bash
# Report the ADA disk ledger and enforce DISK-POLICY.md budgets.
# Exit 0 only when the free-space floor and the project budget are met.
set -euo pipefail

next_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

# Resolve the real project root: the primary checkout even when this script runs
# from a worktree under <root>/.ada/worktrees/<name>.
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
min_free=${ADA_MIN_FREE_GB:-40}
budget=${ADA_PROJECT_BUDGET_GB:-20}

# df -Pk is POSIX; --output=avail -BG is GNU-only. Available is field NF-2 in
# POSIX (-P) output (Filesystem blocks used avail capacity mountpoint).
avail_kb=$(df -Pk "$HOME" | awk 'NR == 2 { print $(NF - 2) }')
avail_kb=${avail_kb:-0}
if [[ ! $avail_kb =~ ^[0-9]+$ ]]; then
  avail_kb=0
fi

human_kb() {
  awk -v kb="$1" 'BEGIN {
    if (kb >= 1048576) printf "%8.1fG", kb / 1048576;
    else if (kb >= 1024) printf "%8.1fM", kb / 1024;
    else printf "%8dK", kb;
  }'
}

canonical_path() {
  realpath -m -- "$1" 2>/dev/null || printf '%s\n' "$1"
}

total_kb=0
shopt -s nullglob
# The project root already contains .runtime and .ada/worktrees/*, so the
# worktrees are accounted for without double counting. Add the shared target
# separately unless it lives inside the project root.
entries=("$project_root")
project_real=$(canonical_path "$project_root")
target_real=$(canonical_path "$target")
case "$target_real" in
  "$project_real"|"$project_real"/*) ;;
  *) entries+=("$target") ;;
esac
for d in "${entries[@]}"; do
  [ -e "$d" ] || continue
  kb=$(du -sk -- "$d" 2>/dev/null | cut -f1)
  kb=${kb:-0}
  total_kb=$((total_kb + kb))
  printf '%s  %s\n' "$(human_kb "$kb")" "$d"
done
worktrees=("$project_root"/.ada/worktrees/*)
if (( ${#worktrees[@]} > 0 )); then
  printf '         %d worktree(s) under %s/.ada/worktrees\n' "${#worktrees[@]}" "$project_root"
fi
total_gb=$((total_kb / 1024 / 1024))
avail_gb=$((avail_kb / 1024 / 1024))

printf '%8s  %s\n' "${avail_gb}G" "free on /home (floor ${min_free}G)"
printf '%8s  %s\n' "${total_gb}G" "ADA total (budget ${budget}G)"

status=0
if (( avail_kb < min_free * 1024 * 1024 )); then
  printf 'FAIL: free space below the %sG floor; clean before building.\n' "$min_free" >&2
  status=1
fi
if (( total_gb > budget )); then
  printf 'FAIL: ADA is over the %sG budget.\n' "$budget" >&2
  status=1
fi
exit $status
