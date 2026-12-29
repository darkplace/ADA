#!/bin/sh
# Runs the locally installed nsh CLI with every cache/config path kept in .runtime (ignored).
# The binary is .runtime/tools/bin/nsh (or nsh.exe on Windows): see README for installing or
# copying it. Its SHA-256 must match the entry <os>/<arch> detected at runtime in
# patches/nsh.sha256 (single pin file for linux/macos/windows x86_64/arm64); there is no
# fallback to another platform and no network access during verification.
# scripts/ada-verify-build.sh --write-pins updates only the host entry.
# Usage:
#   ./nsh.sh check views | ./nsh.sh test views | ./nsh.sh build views -o views/.nsh/out --release
cd "$(dirname "$0")" || exit 1
R="$PWD/.runtime"
mkdir -p "$R/home" "$R/tmp" || {
  echo "nsh.sh: could not create $R (mkdir required)" >&2
  exit 1
}
real_home=${HOME:-${USERPROFILE:-}}
if [ -z "${RUSTUP_HOME:-}" ] && [ -n "$real_home" ]; then
  RUSTUP_HOME="$real_home/.rustup"
fi
if [ -z "${CARGO_HOME:-}" ] && [ -n "$real_home" ]; then
  CARGO_HOME="$real_home/.cargo"
fi
export PATH="$R/tools/bin:$PATH" TMPDIR="$R/tmp" TMP="$R/tmp" TEMP="$R/tmp" \
  XDG_CACHE_HOME="$R/cache" XDG_CONFIG_HOME="$R/config" XDG_DATA_HOME="$R/data" HOME="$R/home"
[ -n "${RUSTUP_HOME:-}" ] && export RUSTUP_HOME
[ -n "${CARGO_HOME:-}" ] && export CARGO_HOME

helper="$PWD/scripts/ada-env.sh"
[ -r "$helper" ] || {
  echo "nsh.sh: missing helper $helper" >&2
  exit 1
}
. "$helper"

ada_detect_os_arch
if [ "$ADA_HOST_OS" = unknown ]; then
  echo "nsh.sh: unsupported OS '${ADA_HOST_OS_RAW:-unknown}' (supported: linux, macos, windows)" >&2
  exit 1
fi
if [ "$ADA_HOST_ARCH" = unknown ]; then
  echo "nsh.sh: unpinned architecture '${ADA_HOST_ARCH_RAW:-unknown}' for OS $ADA_HOST_OS (pins: $PWD/patches/nsh.sha256)" >&2
  exit 1
fi
host_os=$ADA_HOST_OS

is_nsh_bin() {
  [ -f "$1" ] || return 1
  if [ "$host_os" = windows ]; then
    return 0
  fi
  [ -x "$1" ]
}

bin=
if is_nsh_bin "$R/tools/bin/nsh"; then
  bin="$R/tools/bin/nsh"
elif is_nsh_bin "$R/tools/bin/nsh.exe"; then
  bin="$R/tools/bin/nsh.exe"
else
  bin=$(command -v nsh 2>/dev/null) || bin=
  if [ -n "$bin" ] && ! is_nsh_bin "$bin" && is_nsh_bin "$bin.exe"; then
    bin="$bin.exe"
  fi
  if [ -z "$bin" ] || ! is_nsh_bin "$bin"; then
    bin=$(command -v nsh.exe 2>/dev/null) || bin=
  fi
fi
if [ -z "$bin" ] || ! is_nsh_bin "$bin"; then
  echo "nsh.sh: nsh not found in PATH (expected $R/tools/bin/nsh or nsh.exe)" >&2
  exit 127
fi

pin="$PWD/patches/nsh.sha256"
ada_pin_lookup nsh.sh "$pin" "$host_os" "$ADA_HOST_ARCH"
expected=$ADA_PIN_HASH

if ! ada_have_sha256; then
  echo "nsh.sh: missing SHA-256 checker (requires sha256sum, shasum, openssl or PowerShell Get-FileHash)" >&2
  exit 1
fi
actual=$(ada_sha256_file "$bin") || {
  echo "nsh.sh: could not compute SHA-256 of $bin" >&2
  exit 1
}
if [ "$actual" != "$expected" ]; then
  echo "nsh.sh: nsh hash mismatch for $host_os/$ADA_HOST_ARCH ($bin)" >&2
  echo "  expected $expected ($pin)" >&2
  echo "  current  $actual" >&2
  echo 'Update only the host entry with scripts/ada-verify-build.sh --write-pins after an intentional upgrade.' >&2
  exit 1
fi
exec "$bin" "$@"
