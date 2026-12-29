#!/bin/sh
# Verifies the host NSH pin in patches/nsh.sha256 (per OS/architecture, offline)
# and, unless --vendor-only, regenerates and checks the views bundle.
# --write-pins updates only the host entry and preserves the rest byte for byte.
set -eu

next_dir=$(cd "$(dirname "$0")/.." && pwd)
label=ada-verify-build
helper="$next_dir/scripts/ada-env.sh"
[ -r "$helper" ] || {
  printf '%s: missing helper %s\n' "$label" "$helper" >&2
  exit 1
}
. "$helper"

mode=${1:-}
if [ $# -gt 1 ]; then
  printf '%s: usage: %s [--vendor-only|--write-pins]\n' "$label" "$0" >&2
  exit 2
fi
case $mode in
  ''|--vendor-only|--write-pins) ;;
  *)
    printf '%s: unknown mode: %s\n' "$label" "$mode" >&2
    printf 'Usage: %s [--vendor-only|--write-pins]\n' "$0" >&2
    exit 2
    ;;
esac

ada_detect_os_arch
if [ "$ADA_HOST_OS" = unknown ]; then
  ada_die "$label" "unsupported OS '${ADA_HOST_OS_RAW:-unknown}' (supported: linux, macos, windows)"
fi
if [ "$ADA_HOST_ARCH" = unknown ]; then
  ada_die "$label" "unpinned architecture '${ADA_HOST_ARCH_RAW:-unknown}' for OS $ADA_HOST_OS (pin: $next_dir/patches/nsh.sha256)"
fi
host_os=$ADA_HOST_OS
host_arch=$ADA_HOST_ARCH
pin_file=$next_dir/patches/nsh.sha256
key="$host_os/$host_arch"
if [ "$host_os" = windows ]; then
  pin_name=nsh.exe
else
  pin_name=nsh
fi

# Resolves the same nsh binary that nsh.sh runs: .runtime/tools/bin comes first
# in PATH there, with the ambient PATH as fallback. On Windows Git Bash,
# command -v may return the path without .exe; the .exe suffix is tried.
is_nsh_bin() {
  [ -f "$1" ] || return 1
  if [ "$host_os" = windows ]; then
    return 0
  fi
  [ -x "$1" ]
}
nsh_bin=
if is_nsh_bin "$next_dir/.runtime/tools/bin/nsh"; then
  nsh_bin=$next_dir/.runtime/tools/bin/nsh
elif is_nsh_bin "$next_dir/.runtime/tools/bin/nsh.exe"; then
  nsh_bin=$next_dir/.runtime/tools/bin/nsh.exe
else
  nsh_bin=$(command -v nsh 2>/dev/null) || nsh_bin=
  if [ -n "$nsh_bin" ] && ! is_nsh_bin "$nsh_bin" && is_nsh_bin "$nsh_bin.exe"; then
    nsh_bin=$nsh_bin.exe
  fi
  if [ -z "$nsh_bin" ] || ! is_nsh_bin "$nsh_bin"; then
    nsh_bin=$(command -v nsh.exe 2>/dev/null) || nsh_bin=
  fi
fi
if [ -z "$nsh_bin" ] || ! is_nsh_bin "$nsh_bin"; then
  ada_die "$label" "nsh not found (expected $next_dir/.runtime/tools/bin/nsh or nsh.exe, or in PATH)"
fi

if ! ada_have_sha256; then
  ada_die "$label" "missing SHA-256 checker (requires sha256sum, shasum, openssl or PowerShell Get-FileHash)"
fi
actual=$(ada_sha256_file "$nsh_bin") || ada_die "$label" "could not compute SHA-256 of $nsh_bin"

if [ "$mode" = --write-pins ]; then
  if [ -e "$pin_file" ]; then
    ada_pin_validate "$label" "$pin_file"
  fi
  pin_dir=$(dirname "$pin_file")
  mkdir -p "$pin_dir" || ada_die "$label" "could not create $pin_dir"
  ada_need_tool "$label" mktemp "to create the --write-pins temp file in the pin directory"
  tmp=$(mktemp "$pin_dir/.nsh.sha256.tmp.XXXXXX") || ada_die "$label" "could not create temp file for $pin_file with mktemp"
  trap 'rm -f "$tmp"' EXIT HUP INT TERM
  chmod 644 "$tmp" || ada_die "$label" "could not set mode on temp file $tmp"
  found=0
  if [ -e "$pin_file" ]; then
    cr=$(printf '\r')
    while IFS= read -r line || [ -n "$line" ]; do
      t=${line%"$cr"}
      while :; do
        case $t in
          ' '*) t=${t# } ;;
          '	'*) t=${t#	} ;;
          *) break ;;
        esac
      done
      case $t in
        ''|'#'*)
          printf '%s\n' "$line" >> "$tmp"
          continue
          ;;
      esac
      set -f
      # shellcheck disable=SC2086
      set -- $t
      set +f
      if [ "$1" = "$key" ]; then
        if [ "$found" -eq 1 ]; then
          ada_die "$label" "duplicate pin for $key in $pin_file"
        fi
        printf '%s  %s  %s\n' "$key" "$actual" "$pin_name" >> "$tmp"
        found=1
      else
        printf '%s\n' "$line" >> "$tmp"
      fi
    done < "$pin_file"
  fi
  if [ "$found" -eq 0 ]; then
    printf '%s  %s  %s\n' "$key" "$actual" "$pin_name" >> "$tmp"
  fi
  mv -f "$tmp" "$pin_file" || ada_die "$label" "could not replace $pin_file"
  trap - EXIT HUP INT TERM
  exit 0
fi

ada_pin_lookup "$label" "$pin_file" "$host_os" "$host_arch"
expected=$ADA_PIN_HASH
if [ "$actual" != "$expected" ]; then
  printf '%s: nsh hash mismatch for %s (%s)\n' "$label" "$key" "$nsh_bin" >&2
  printf '  expected %s (%s)\n' "$expected" "$pin_file" >&2
  printf '  current  %s\n' "$actual" >&2
  printf 'Run scripts/ada-verify-build.sh --write-pins after an intentional upgrade.\n' >&2
  exit 1
fi
if [ "$mode" = --vendor-only ]; then
  exit 0
fi

ada_need_tool "$label" git "to verify the views bundle matches HEAD"
cd "$next_dir"
./nsh.sh build views -o views/.nsh/out --release || ada_die "$label" "failed: ./nsh.sh build views -o views/.nsh/out --release"
git -C "$next_dir" diff --exit-code HEAD -- views/.nsh/out || {
  printf '%s: bundle differs; regenerate: ./nsh.sh build views -o views/.nsh/out --release; review and commit.\n' "$label" >&2
  exit 1
}
untracked=$(git -C "$next_dir" ls-files --others --exclude-standard -- views/.nsh/out)
if [ -n "$untracked" ]; then
  printf '%s: untracked files in views/.nsh/out; review and commit.\n' "$label" >&2
  exit 1
fi
