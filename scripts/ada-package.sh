#!/bin/sh
# Build and package ADA's own host, never the generic NSH desktop runtime.
# POSIX script without host==target assumptions: detects the real OS/architecture
# and checks each target's prerequisites and capabilities before using them.
set -eu

next_dir=$(cd "$(dirname "$0")/.." && pwd)
target=linux
fail() { printf 'ada-package: %s\n' "$*" >&2; exit 1; }
usage() {
  printf 'Usage: %s [--target linux|macos|windows]\n' "$0"
  printf '  linux:   ada + ada-render + ada-game (ada-render uses GTK 3.24/WebKitGTK 4.1); binaries built in an ubuntu:24.04 container (glibc 2.39 baseline; ADA_LINUX_BUILD_IMAGE overrides; docker/podman, no sudo) when host glibc > 2.39; directory + ADA.tar.gz + ADA-<version>-linux-<x86_64|aarch64>.tar.gz (NSH updater archive) + .deb + .rpm + Arch .pkg.tar.zst + self-contained AppImage; .deb/.rpm/.pkg.tar.zst declare GTK4 >= 4.14, GTK3, WebKitGTK 6.0/4.1, bubblewrap and ffmpeg; .rpm uses rpmbuild or a fedora:42 container without sudo (ADA_RPM_DOCKER_IMAGE overrides); AppImage bundles GTK/WebKit/helpers/ffmpeg/glibc and uses appimagetool+patchelf from PATH, NSH_APPIMAGETOOL/ADA_PATCHELF or ~/.cache/ada/tools\n'
  printf '  macos:   ada + ada-render + ada-game (ada-render uses the system AppKit/WKWebView); .app ad-hoc by default; ADA_MACOS_SIGN=<identity> to sign with a certificate (+ notarization credentials to notarize); also builds ADA-<version>-<arch>.dmg with hdiutil (Applications link; signed and notarized when credentials are set) and ADA-<version>-macos-<x86_64|aarch64>.zip (NSH updater archive with top-level ADA.app/)\n'
  printf '  windows: ada + ada-render + ada-game (ada-render uses the system WebView2); directory + .zip + ADA-<version>-windows-<x86_64|aarch64>.zip (NSH updater archive); NSH embeds icon/app.json in .rsrc and ADA.exe keeps the requireAdministrator manifest and the helpers remain non-elevated; the packaged sha256 is that of the packaged ADA.exe and must be consistent across directory, .zip, MSIX and install; Inno Setup 6 (ISCC) is mandatory and the installer embeds the WebView2 Evergreen bootstrapper (official URL, or ADA_WEBVIEW2_BOOTSTRAPPER=<local exe>) and installs it silently when missing; ADA_WINDOWS_CERT=<cert.pfx> + NSH_WINDOWS_CERT_PASSWORD for a signed MSIX (only if the MSIX includes ADA.exe with a manifest and both helpers; Windows 11 supplies WebView2)\n'
  printf '  After packaging, latest.json is generated with scripts/ada-update-manifest.sh when the Linux, macOS and Windows update archives for the release are all present in .runtime/package (staged from other hosts survive a packaging run); otherwise the missing platform archives are reported.\n'
}
while [ $# -gt 0 ]; do
  case $1 in
    --target)
      [ $# -ge 2 ] || fail '--target requires a value'
      target=$2
      shift 2
      ;;
    --help|-h)
      usage
      exit 0
      ;;
    *) fail "unknown argument: $1" ;;
  esac
done

helper="$next_dir/scripts/ada-env.sh"
[ -r "$helper" ] || fail "missing helper $helper"
. "$helper"

ada_detect_os_arch
if [ "$ADA_HOST_OS" = unknown ]; then
  fail "unsupported OS '${ADA_HOST_OS_RAW:-unknown}' (supported: linux, macos, windows)"
fi
if [ "$ADA_HOST_ARCH" = unknown ]; then
  fail "unsupported architecture '${ADA_HOST_ARCH_RAW:-unknown}' (detected OS: $ADA_HOST_OS)"
fi
host_os=$ADA_HOST_OS
host_arch=$ADA_HOST_ARCH

# PE/XML parser shared with ada-install.sh: lives next to ada-env.sh in scripts/.
# If these scripts are copied outside the repo they must carry the whole scripts/ directory.
manifest_helper="$next_dir/scripts/ada_pe_manifest.py"
[ -r "$manifest_helper" ] || fail "missing shared PE manifest helper $manifest_helper"
manifest_helper_arg=$manifest_helper
if [ "$host_os" = windows ] && command -v cygpath >/dev/null 2>&1; then
  manifest_helper_arg=$(cygpath -w "$manifest_helper")
fi

# Explicit helper matrix per target. Nothing that does not apply is promised or built:
# - ada-render: all three native hosts. Linux uses GTK 3.24/WebKitGTK 4.1; macOS, the system
#   AppKit/WKWebView; Windows, the system WebView2 runtime.
# - ada-game: linux, macos and windows (its Wayland/X11 dependencies are Linux-only).
case $target in
  linux)
    runner_name=nsh-linux-app
    exe_suffix=
    build_crates="ada ada-render ada-game"
    packaged_helpers="ada-render ada-game"
    ;;
  macos)
    runner_name=nsh-macos-app
    exe_suffix=
    build_crates="ada ada-render ada-game"
    packaged_helpers="ada-render ada-game"
    ;;
  windows)
    runner_name=nsh-windows-app.exe
    exe_suffix=.exe
    build_crates="ada ada-render ada-game"
    packaged_helpers="ada-render ada-game"
    ;;
  web|android|ios)
    fail "target $target not available: ADA only packages native hosts linux|macos|windows"
    ;;
  *) fail "unknown target: $target (linux|macos|windows)" ;;
esac

# macOS credentials from the environment: never written to the repo or printed.
# Partial credentials or notarization credentials without an identity are an error before packaging.
macos_mode=adhoc
sign_identity=${ADA_MACOS_SIGN:-}
apple_id=${APPLE_ID:-}
apple_pass=${APPLE_APP_PASSWORD:-}
apple_team=${APPLE_TEAM_ID:-}
if [ "$target" = macos ]; then
  apple_count=0
  [ -n "$apple_id" ] && apple_count=$((apple_count + 1))
  [ -n "$apple_pass" ] && apple_count=$((apple_count + 1))
  [ -n "$apple_team" ] && apple_count=$((apple_count + 1))
  if [ "$apple_count" -gt 0 ]; then
    if [ "$apple_count" -ne 3 ]; then
      fail 'partial macOS notarization credentials: APPLE_ID, APPLE_APP_PASSWORD and APPLE_TEAM_ID are required'
    fi
    if [ -z "$sign_identity" ]; then
      fail 'macOS notarization credentials require ADA_MACOS_SIGN to sign the .app'
    fi
    macos_mode=notarize
  elif [ -n "$sign_identity" ]; then
    macos_mode=sign
  else
    macos_mode=adhoc
  fi
fi

# Windows MSIX credentials: only with a real certificate and a non-empty password;
# partial or invalid ones abort before generating. The password is never printed.
win_cert=${ADA_WINDOWS_CERT:-}
win_pass=${NSH_WINDOWS_CERT_PASSWORD:-}
win_msix=0
if [ "$target" = windows ]; then
  if [ -n "$win_cert" ] && [ -z "$win_pass" ]; then
    fail 'ADA_WINDOWS_CERT requires a non-empty NSH_WINDOWS_CERT_PASSWORD to sign the MSIX'
  fi
  if [ -z "$win_cert" ] && [ -n "$win_pass" ]; then
    fail 'NSH_WINDOWS_CERT_PASSWORD requires ADA_WINDOWS_CERT with the path to a real certificate'
  fi
  if [ -n "$win_cert" ]; then
    [ -f "$win_cert" ] || fail "ADA_WINDOWS_CERT does not exist: $win_cert"
    [ -r "$win_cert" ] || fail "ADA_WINDOWS_CERT is not readable: $win_cert"
    win_msix=1
    export NSH_WINDOWS_CERT_PASSWORD
  fi
fi

# Prerequisites common to the build/package phase.
[ -n "${HOME:-}" ] || fail 'missing HOME to resolve the shared target and user resources'
ada_find_python ada-package
python_bin=$ADA_PYTHON
ada_need_tool ada-package cargo "to build the runner and helper crates"
ada_need_tool ada-package bash "interpreter required by scripts/ada-cargo.sh"
[ -x "$next_dir/scripts/ada-cargo.sh" ] || fail "missing or not executable $next_dir/scripts/ada-cargo.sh"

iscc_path=
win_webview2=${ADA_WEBVIEW2_BOOTSTRAPPER:-}
if [ "$target" = windows ]; then
  if [ -n "$win_webview2" ]; then
    [ -f "$win_webview2" ] || fail "ADA_WEBVIEW2_BOOTSTRAPPER does not exist: $win_webview2"
    [ -r "$win_webview2" ] || fail "ADA_WEBVIEW2_BOOTSTRAPPER is not readable: $win_webview2"
    [ -s "$win_webview2" ] || fail "ADA_WEBVIEW2_BOOTSTRAPPER is empty: $win_webview2"
  fi
  if [ -n "${ISCC:-}" ]; then
    if [ -f "$ISCC" ]; then
      case $ISCC in
        /*|[A-Za-z]:[\\/]*) iscc_path=$ISCC ;;
        *)
          iscc_dir=$(dirname "$ISCC")
          iscc_base=${ISCC##*/}
          iscc_path=$(cd "$iscc_dir" && pwd)/$iscc_base || iscc_path=$ISCC
          ;;
      esac
    else
      resolved_iscc=$(command -v "$ISCC" 2>/dev/null) || resolved_iscc=
      [ -n "$resolved_iscc" ] || fail "ISCC='$ISCC' is neither a file nor a command found in PATH"
      iscc_path=$resolved_iscc
    fi
  else
    for c in ISCC ISCC.exe iscc iscc.exe; do
      if command -v "$c" >/dev/null 2>&1; then
        iscc_path=$(command -v "$c")
        break
      fi
    done
  fi
  if [ -z "$iscc_path" ]; then
    fail 'missing Inno Setup 6 (ISCC): the Windows installer is mandatory; install Inno Setup or set ISCC to the ISCC compiler executable'
  fi
fi

msix_verifier_kind=
msix_verifier_cmd=
if [ "$win_msix" -eq 1 ]; then
  for c in signtool signtool.exe; do
    if command -v "$c" >/dev/null 2>&1; then
      msix_verifier_kind=signtool
      msix_verifier_cmd=$(command -v "$c")
      break
    fi
  done
  if [ -z "$msix_verifier_kind" ]; then
    for c in powershell.exe powershell pwsh; do
      if command -v "$c" >/dev/null 2>&1; then
        msix_verifier_kind=powershell
        msix_verifier_cmd=$(command -v "$c")
        break
      fi
    done
  fi
  [ -n "$msix_verifier_kind" ] || fail 'missing Authenticode signature verifier for the MSIX (requires signtool or PowerShell Get-AuthenticodeSignature)'
fi

verify_authenticode() {
  _va_path=$1
  _va_check=$_va_path
  if [ "$host_os" = windows ] && command -v cygpath >/dev/null 2>&1; then
    _va_check=$(cygpath -w "$_va_path")
  fi
  case $msix_verifier_kind in
    signtool)
      "$msix_verifier_cmd" verify /pa /all "$_va_check" >/dev/null 2>&1
      ;;
    powershell)
      _va_status=$(PWSH_SIGN_PATH=$_va_check "$msix_verifier_cmd" -NoProfile -NonInteractive \
        -Command '(Get-AuthenticodeSignature -LiteralPath $env:PWSH_SIGN_PATH).Status' 2>/dev/null) || return 1
      _va_status=$(printf '%s' "$_va_status" | tr -d '\r\n ')
      [ "$_va_status" = Valid ]
      ;;
    *) return 1 ;;
  esac
}

# Real target Rust toolchain: triple from the detected OS/architecture, effective
# CARGO_BUILD_TARGET and installed target std; never rejected by the host label.
# The triple is then passed to cargo with --target.
case "$target/$host_arch" in
  linux/x86_64) rust_triple=x86_64-unknown-linux-gnu ;;
  linux/arm64) rust_triple=aarch64-unknown-linux-gnu ;;
  macos/x86_64) rust_triple=x86_64-apple-darwin ;;
  macos/arm64) rust_triple=aarch64-apple-darwin ;;
  windows/x86_64) rust_triple=x86_64-pc-windows-msvc ;;
  windows/arm64) rust_triple=aarch64-pc-windows-msvc ;;
  *) fail "no Rust triple for $target/$host_arch on host $host_os/$host_arch" ;;
esac
if [ -n "${CARGO_BUILD_TARGET:-}" ] && [ "${CARGO_BUILD_TARGET}" != "$rust_triple" ]; then
  fail "effective CARGO_BUILD_TARGET '${CARGO_BUILD_TARGET}' does not match the required triple '$rust_triple' for $target/$host_arch on host $host_os/$host_arch"
fi
rust_target_checked=0
if command -v rustup >/dev/null 2>&1; then
  if installed_targets=$(rustup target list --installed 2>/dev/null); then
    rust_target_checked=1
    case " $(printf '%s' "$installed_targets" | tr '\n' ' ') " in
      *" $rust_triple "*) ;;
      *)
        fail "missing Rust toolchain for target $rust_triple for $target/$host_arch on host $host_os/$host_arch (rustup target list --installed does not include that target)"
        ;;
    esac
  fi
fi
if [ "$rust_target_checked" -eq 0 ]; then
  if command -v rustc >/dev/null 2>&1; then
    target_libdir=$(rustc --print target-libdir --target "$rust_triple" 2>/dev/null) || target_libdir=
    if [ -z "$target_libdir" ] || [ ! -d "$target_libdir" ]; then
      fail "missing Rust target std for $rust_triple (rustc --print target-libdir: '${target_libdir:-empty}') for $target/$host_arch on host $host_os/$host_arch"
    fi
  else
    fail "missing rustup or rustc to check the Rust toolchain for target $rust_triple for $target/$host_arch on host $host_os/$host_arch"
  fi
fi

# Linux release binaries must run on the supported desktop baseline (Ubuntu 24.04,
# glibc 2.39). A host with a newer glibc builds inside an Ubuntu 24.04 container.
linux_build_container=0
linux_build_runtime=
linux_build_image=${ADA_LINUX_BUILD_IMAGE:-ubuntu:24.04}
host_glibc=
if [ "$target" = linux ]; then
  host_glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | awk 'NR == 1 { print $2 }') || host_glibc=
  if [ -z "$host_glibc" ]; then
    host_glibc=$(ldd --version 2>&1 | sed -n '1s/.* \([0-9][0-9]*\.[0-9][0-9]*\).*/\1/p') || host_glibc=
  fi
  glibc_major=${host_glibc%%.*}
  glibc_rest=${host_glibc#*.}
  glibc_minor=${glibc_rest%%.*}
  case $glibc_major in ''|*[!0-9]*) glibc_major= ;; esac
  case $glibc_minor in ''|*[!0-9]*) glibc_minor= ;; esac
  if [ -n "$glibc_major" ] && [ -n "$glibc_minor" ] && \
     { [ "$glibc_major" -lt 2 ] || { [ "$glibc_major" -eq 2 ] && [ "$glibc_minor" -le 39 ]; }; }; then
    linux_build_container=0
  else
    linux_build_container=1
    for runtime_tool in docker podman; do
      if command -v "$runtime_tool" >/dev/null 2>&1 && "$runtime_tool" info >/dev/null 2>&1; then
        linux_build_runtime=$runtime_tool
        break
      fi
    done
    if [ -z "$linux_build_runtime" ]; then
      fail "host glibc ${host_glibc:-unknown} is newer than 2.39; building Linux release binaries for the Ubuntu 24.04 baseline requires docker or podman (ADA_LINUX_BUILD_IMAGE overrides $linux_build_image)"
    fi
  fi
fi

# Real capabilities per target: the tools this phase needs are checked; if one is
# missing, the error names it alongside the detected OS/architecture.
case $target in
  linux)
    ada_need_tool ada-package tar "to archive the Linux .tar.gz package"
    ada_need_tool ada-package objdump "to verify the GLIBC symbol versions of the Linux binaries"
    ada_need_tool ada-package bsdtar "to build the Arch .pkg.tar.zst package"
    ada_need_tool ada-package zstd "to compress the Arch package"
    if [ "$linux_build_container" -eq 0 ]; then
      ada_need_tool ada-package pkg-config "to check the GTK/WebKitGTK interface build dependencies"
      if ! pkg-config --exists gtk+-3.0 2>/dev/null || ! pkg-config --exists webkit2gtk-4.1 2>/dev/null; then
        fail "missing Linux build dependencies: pkg-config cannot find gtk+-3.0 and webkit2gtk-4.1 on $host_os/$host_arch"
      fi
    fi
    ;;
  macos)
    ada_need_tool ada-package codesign "to sign and verify the macOS .app"
    ada_need_tool ada-package xcrun "for the macOS signing/notarization tools"
    ada_need_tool ada-package ditto "to stage the .app and package it for notarization"
    ada_need_tool ada-package hdiutil "to create and verify the macOS .dmg"
    if [ "$macos_mode" = notarize ]; then
      xcrun --find notarytool >/dev/null 2>&1 || fail 'missing macOS notarization tool: xcrun --find notarytool failed'
      xcrun --find stapler >/dev/null 2>&1 || fail 'missing macOS notarization tool: xcrun --find stapler failed'
    fi
    ;;
  windows)
    ;;
esac

cd "$next_dir" || fail "could not enter $next_dir"
# nsh.sh confines HOME, XDG paths and temporary files to .runtime.
# Cargo alone uses the mandatory shared target (DISK-POLICY.md).
export PATH="$HOME/.cache/ada/bin:$PATH"
export CARGO_NET_OFFLINE=${CARGO_NET_OFFLINE:-true}
# About shows the tag this binary was built from, not only the crate version: `buildTag` is the
# full describe, and `buildVersion` is the base tag the update feed compares against. `--always`
# still names a commit when the checkout has no tag; `--abbrev=0` is empty then and `build.rs`
# falls back to the crate version.
export ADA_BUILD_TAG ADA_BUILD_VERSION
if command -v git >/dev/null 2>&1; then
  ADA_BUILD_TAG=$(git describe --tags --always 2>/dev/null || true)
  ADA_BUILD_VERSION=$(git describe --tags --abbrev=0 2>/dev/null || true)
else
  ADA_BUILD_TAG=
  ADA_BUILD_VERSION=
fi
./nsh.sh build views -o views/.nsh/out --release || fail "failed: ./nsh.sh build views -o views/.nsh/out --release"
runtime="$next_dir/.runtime/package-runtime"
container_target=
cleanup_runtime() {
  rm -rf "$runtime"
  if [ -n "$container_target" ]; then
    rm -rf "$container_target"
  fi
}
trap cleanup_runtime EXIT
mkdir -p "$runtime" || fail "could not create $runtime"
run_cargo_build() {
  set -- build --release --target "$rust_triple"
  for crate in $build_crates; do
    set -- "$@" -p "$crate"
  done
  ./scripts/ada-cargo.sh "$@" || fail "release build failed with scripts/ada-cargo.sh --target $rust_triple"
}
if [ "$target" = linux ] && [ "$linux_build_container" -eq 1 ]; then
  container_target="$next_dir/.runtime/linux-build-target"
  rm -rf "$container_target"
  mkdir -p "$container_target" || fail "could not create container target $container_target"
  container_script="$runtime/linux-container-build.sh"
  cat > "$container_script" <<'BUILDSH'
#!/bin/bash
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
  build-essential pkg-config \
  libgtk-4-dev libwebkitgtk-6.0-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev \
  libasound2-dev >/dev/null
mkdir -p /tmp/ada-home
chown "$HOST_UID:$HOST_GID" /tmp/ada-home
exec setpriv --reuid="$HOST_UID" --regid="$HOST_GID" --clear-groups \
  env HOME=/tmp/ada-home \
      RUSTUP_HOME="$RUSTUP_HOME_DIR" \
      CARGO_HOME="$CARGO_HOME_DIR" \
      CARGO_NET_OFFLINE=true \
      ADA_TARGET_DIR="$ADA_TARGET_DIR_DIR" \
      ADA_BUILD_TAG="${ADA_BUILD_TAG:-}" \
      ADA_BUILD_VERSION="${ADA_BUILD_VERSION:-}" \
      TMPDIR="$TMPDIR_DIR" \
      PATH="$CARGO_HOME_DIR/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" \
      bash -c 'cd "$ADA_REPO" && ./scripts/ada-cargo.sh build --release --target "$ADA_RUST_TRIPLE" -p ada -p ada-render -p ada-game'
BUILDSH
  chmod 755 "$container_script"
  mkdir -p "$next_dir/.runtime/tmp" || fail "could not create $next_dir/.runtime/tmp"
  # Ubuntu 24.04 container supplies glibc 2.39 headers/libs and the GTK/WebKitGTK build
  # dependencies; offline cargo uses the mounted host rustup/cargo trees and a target
  # directory under .runtime that is deleted after the binaries are copied out.
  "$linux_build_runtime" run --rm \
    --user 0:0 \
    -v "$next_dir:$next_dir" \
    -v "$HOME/.rustup:$HOME/.rustup" \
    -v "$HOME/.cargo:$HOME/.cargo" \
    -v "$container_script:/tmp/ada-build.sh:ro" \
    -e HOST_UID="$(id -u)" \
    -e HOST_GID="$(id -g)" \
    -e ADA_REPO="$next_dir" \
    -e RUSTUP_HOME_DIR="$HOME/.rustup" \
    -e CARGO_HOME_DIR="$HOME/.cargo" \
    -e ADA_TARGET_DIR_DIR="$container_target" \
    -e ADA_BUILD_TAG="${ADA_BUILD_TAG:-}" \
    -e ADA_BUILD_VERSION="${ADA_BUILD_VERSION:-}" \
    -e TMPDIR_DIR="$next_dir/.runtime/tmp" \
    -e ADA_RUST_TRIPLE="$rust_triple" \
    "$linux_build_image" bash /tmp/ada-build.sh \
    || fail "release build failed in the $linux_build_image container (runtime $linux_build_runtime)"
  container_release="$container_target/$rust_triple/release"
  for container_bin in ada ada-render ada-game; do
    [ -f "$container_release/$container_bin" ] && [ -s "$container_release/$container_bin" ] \
      || fail "container build did not produce $container_release/$container_bin"
  done
  bin_stage="$runtime/linux-bin"
  mkdir -p "$bin_stage" || fail "could not create $bin_stage"
  for container_bin in ada ada-render ada-game; do
    cp "$container_release/$container_bin" "$bin_stage/$container_bin" || fail "could not copy $container_bin from the container target"
    chmod 755 "$bin_stage/$container_bin" || fail "could not set mode on $bin_stage/$container_bin"
  done
  rm -rf "$container_target"
  container_target=
  runner="$bin_stage/ada$exe_suffix"
  runner_dir="$bin_stage"
else
  run_cargo_build
  target_dir=${ADA_TARGET_DIR:-$HOME/.cache/ada/target}
  runner="$target_dir/$rust_triple/release/ada$exe_suffix"
  runner_dir=${runner%/*}
fi
[ -f "$runner" ] && [ -s "$runner" ] || fail "release runner does not exist: $runner"
if [ "$exe_suffix" != .exe ]; then
  [ -x "$runner" ] || fail "release runner is not executable: $runner"
fi
for helper_bin in $packaged_helpers; do
  helper_path="$runner_dir/$helper_bin$exe_suffix"
  [ -f "$helper_path" ] && [ -s "$helper_path" ] || fail "missing packageable binary $helper_bin: $helper_path"
  if [ "$exe_suffix" != .exe ]; then
    [ -x "$helper_path" ] || fail "packageable binary $helper_bin is not executable: $helper_path"
  fi
done

# Validates the real format and architecture of the runner and helpers before packaging:
# a binary of another OS/architecture is never packaged.
validate_binary() {
  "$python_bin" - "$1" "$2" "$3" "$4" "$manifest_helper_arg" <<'PYCHECK' || fail "binary incompatible with $target/$host_arch: $1"
import importlib.util
import sys
from pathlib import Path

path = Path(sys.argv[1])
expected_os = sys.argv[2]
expected_arch = sys.argv[3]
role = sys.argv[4]
manifest_helper_path = sys.argv[5]


def fail(message):
    raise SystemExit(f"ada-package: {message}")


def load_manifest_helper(helper_path):
    spec = importlib.util.spec_from_file_location("ada_pe_manifest", helper_path)
    if spec is None or spec.loader is None:
        fail(f"could not load the shared PE manifest parser: {helper_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


if not path.is_file() or path.stat().st_size == 0:
    fail(f"missing or empty {role}: {path}")
with path.open("rb") as handle:
    head = handle.read(4096)
if len(head) < 64:
    fail(f"{role} too small to identify format: {path}")
detected_os = "unknown"
detected_arch = "unknown"
if head[:4] == b"\x7fELF":
    detected_os = "linux"
    machine = int.from_bytes(head[18:20], "little")
    detected_arch = {0x3E: "x86_64", 0xB7: "arm64"}.get(machine, f"unknown(0x{machine:x})")
elif head[:4] in (b"\xcf\xfa\xed\xfe", b"\xfe\xed\xfa\xcf"):
    detected_os = "macos"
    cputype = int.from_bytes(head[4:8], "little")
    detected_arch = {0x01000007: "x86_64", 0x0100000C: "arm64"}.get(cputype, f"unknown(0x{cputype:x})")
elif head[:2] == b"MZ":
    detected_os = "windows"
    pe_offset = int.from_bytes(head[0x3C:0x40], "little")
    if pe_offset + 6 > len(head):
        fail(f"{role} has an MZ header but the PE offset could not be read: {path}")
    if head[pe_offset:pe_offset + 4] != b"PE\x00\x00":
        fail(f"{role} has an MZ header without a PE signature: {path}")
    machine = int.from_bytes(head[pe_offset + 4:pe_offset + 6], "little")
    detected_arch = {0x8664: "x86_64", 0xAA64: "arm64"}.get(machine, f"unknown(0x{machine:x})")
if detected_os != expected_os or detected_arch != expected_arch:
    fail(
        f"{role} ({path}) does not match {expected_os}/{expected_arch}: "
        f"detected {detected_os}/{detected_arch}; missing target toolchain or binary of another architecture"
    )
if expected_os == "windows":
    manifest_helper = load_manifest_helper(manifest_helper_path)
    try:
        manifest_helper.check_manifest_bytes(
            path.read_bytes(), f"{role} ({path})", role
        )
    except ValueError as error:
        fail(str(error))
PYCHECK
}
validate_binary "$runner" "$target" "$host_arch" runner
for helper_bin in $packaged_helpers; do
  validate_binary "$runner_dir/$helper_bin$exe_suffix" "$target" "$host_arch" "$helper_bin"
done

# The supported Linux desktop baseline is Ubuntu 24.04 (glibc 2.39). Verify the
# real symbol requirements of every packaged Linux binary before packaging.
if [ "$target" = linux ]; then
  "$python_bin" - "$runner" "$runner_dir/ada-render" "$runner_dir/ada-game" <<'PYGLIBC' || fail "Linux release binary requires GLIBC symbols newer than 2.39; build it in the Ubuntu 24.04 container baseline"
import re
import subprocess
import sys

limit = (2, 39)


def key(version):
    return version + (0,) * (4 - len(version))


failed = False
for path in sys.argv[1:]:
    result = subprocess.run(["objdump", "-T", path], capture_output=True, text=True)
    if result.returncode != 0:
        raise SystemExit(f"ada-package: objdump failed for {path}: {result.stderr.strip()}")
    versions = [
        tuple(int(part) for part in match.group(1).split("."))
        for match in re.finditer(r"GLIBC_(\d+(?:\.\d+)*)", result.stdout)
    ]
    if not versions:
        raise SystemExit(f"ada-package: no GLIBC symbol versions found in {path}")
    maximum = max(versions, key=key)
    print(f"ada-package: max GLIBC version {'.'.join(map(str, maximum))} {path}")
    if key(maximum) > key(limit):
        failed = True
if failed:
    raise SystemExit("ada-package: GLIBC symbol version exceeds 2.39")
PYGLIBC
fi

name=$("$python_bin" -c 'import json; print(json.load(open("views/nsh.json"))["name"])') || fail "could not read views/nsh.json"
version=$("$python_bin" -c 'import json; print(json.load(open("views/nsh.json"))["version"])') || fail "could not read views/nsh.json version"
out="$next_dir/.runtime/package"
mkdir -p "$runtime/$target" || fail "could not create $runtime/$target"
cp "$runner" "$runtime/$target/$runner_name" || fail "could not copy the runner to $runtime/$target"
# The packaged icon is the extracted legacy artwork shipped with the views.
icon="$next_dir/views/assets/identity/app-icon.png"
[ -f "$icon" ] || fail "missing package icon: $icon"
# Update archives staged from other hosts for this version survive the clean output directory
# so a release with all three platform archives can get its latest.json generated here.
staged_updates="$runtime/staged-updates"
if [ -d "$out" ]; then
  for staged in "$out/$name-$version"-linux-*.tar.gz "$out/$name-$version"-macos-*.zip "$out/$name-$version"-windows-*.zip; do
    if [ -f "$staged" ]; then
      mkdir -p "$staged_updates" || fail "could not create $staged_updates"
      cp "$staged" "$staged_updates/" || fail "could not stage $staged"
    fi
  done
fi
rm -rf "$out"
mkdir -p "$out" || fail "could not create $out"

run_icon=$icon
run_out=$out
run_runtime=$runtime
if [ "$host_os" = windows ] && command -v cygpath >/dev/null 2>&1; then
  run_icon=$(cygpath -w "$icon")
  run_out=$(cygpath -w "$out")
  run_runtime=$(cygpath -w "$runtime")
fi
set -- package views --target "$target" --icon "$run_icon" --out "$run_out"
if [ "$target" = macos ] && [ -n "$sign_identity" ]; then
  set -- "$@" --sign "$sign_identity"
fi
if [ "$target" = windows ] && [ "$win_msix" -eq 1 ]; then
  cert_path=$win_cert
  if [ "$host_os" = windows ] && command -v cygpath >/dev/null 2>&1; then
    cert_path=$(cygpath -w "$cert_path")
  fi
  set -- "$@" --format msix --sign "$cert_path"
fi
NSH_RUNTIME="$run_runtime" ./nsh.sh "$@" || fail "failed: ./nsh.sh package views --target $target"

copy_file() {
  _cf_mode=$1
  _cf_src=$2
  _cf_dst=$3
  _cf_dir=$(dirname "$_cf_dst")
  mkdir -p "$_cf_dir" || fail "could not create $_cf_dir"
  cp "$_cf_src" "$_cf_dst" || fail "could not copy $_cf_src to $_cf_dst"
  chmod "$_cf_mode" "$_cf_dst" || fail "could not apply mode $_cf_mode to $_cf_dst"
}

if [ "$target" = linux ]; then
  "$python_bin" - "$out" "$icon" <<'PYICON' || exit 1
import json
from pathlib import Path
import sys
package, source = map(Path, sys.argv[1:])
config = json.loads(Path("views/nsh.json").read_text())
root = package / config["name"]
desktop = root / f"{config['id']}.desktop"
expected = config["id"]
lines = desktop.read_text().splitlines()
entries = dict(line.split("=", 1) for line in lines if "=" in line)
if entries.get("Icon") != expected:
    raise SystemExit(f"ada-package: unexpected Icon in {desktop}: {entries.get('Icon')}")
packaged_icon = root / f"{expected}.png"
if not packaged_icon.is_file():
    raise SystemExit(f"ada-package: missing generated icon {packaged_icon}")
packaged_icon.write_bytes(source.read_bytes())
if packaged_icon.read_bytes() != source.read_bytes():
    raise SystemExit("ada-package: generated icon differs from the original")

# Taskbar menu: open the existing window and quit the app. `ada --open` and
# `ada --quit` talk to the running instance over the session bus; `ada-install.sh` keeps
# these groups and only changes the runner to its absolute path.
executable = entries.get("Exec", "")
if not executable:
    raise SystemExit(f"ada-package: {desktop} does not declare Exec")
desktop_entry = []
current = ""
for line in lines:
    if line.startswith("[") and line.endswith("]"):
        current = line
    desktop_entry.append((current, line))
header_end = next(
    (index for index, (group, line) in enumerate(desktop_entry)
     if group != "[Desktop Entry]" and group),
    len(lines),
)
if not any(line.startswith("Actions=") for line in lines):
    lines.insert(header_end, "Actions=Open;Quit;")
existing = {
    line[len("[Desktop Action "):-1]
    for line in lines
    if line.startswith("[Desktop Action ") and line.endswith("]")
}
for name, action in (("Open", "--open"), ("Quit", "--quit")):
    if name in existing:
        continue
    lines += ["", f"[Desktop Action {name}]", f"Name={name} ADA", f"Exec={executable} {action}"]
desktop.write_text("\n".join(lines) + "\n")
print(desktop.read_text(), end="")
PYICON
  package="$out/$name"
  copy_file 755 "$runner_dir/ada-render" "$package/ada-render"
  copy_file 644 "$next_dir/crates/ada-render/README.md" "$package/licenses/ada-render/README.md"
  cp -R "$next_dir/crates/ada-render/licenses" "$package/licenses/ada-render/" || fail "could not copy ada-render licenses"
  copy_file 755 "$runner_dir/ada-game" "$package/ada-game"
  copy_file 644 "$next_dir/crates/ada-game/LICENSES.md" "$package/licenses/ada-game/LICENSES.md"
  [ -f "$next_dir/LICENSE" ] || fail "missing $next_dir/LICENSE"
  copy_file 644 "$next_dir/LICENSE" "$package/licenses/LICENSE"
  tar -C "$out" -czf "$out/$name.tar.gz" "$name" || fail "tar failed creating $out/$name.tar.gz"
  # Final artifacts from the completed package tree: .deb, .rpm and self-contained AppImage.
  "$python_bin" "$next_dir/scripts/ada_linux_artifacts.py" \
    --package "$package" --out "$out" --work-dir "$runtime/linux-artifacts" --arch "$host_arch" \
    || fail "failed building Linux .deb/.rpm/AppImage artifacts"
  printf 'ada-package: package available at %s\n' "$out"
elif [ "$target" = macos ]; then
  app="$out/$name.app"
  "$python_bin" - "$app" "$host_arch" <<'PYMACOS' || exit 1
import json
import plistlib
from pathlib import Path
import sys

app = Path(sys.argv[1])
host_arch = sys.argv[2]
config = json.loads(Path("views/nsh.json").read_text())
if not app.is_dir():
    raise SystemExit(f"ada-package: missing macOS package {app}")
contents = app / "Contents"
plist_path = contents / "Info.plist"
if not plist_path.is_file():
    raise SystemExit(f"ada-package: missing {plist_path}")
try:
    plist = plistlib.loads(plist_path.read_bytes())
except Exception as error:
    raise SystemExit(f"ada-package: invalid Info.plist: {error}")
if plist.get("CFBundleIdentifier") != config["id"]:
    raise SystemExit(
        f"ada-package: unexpected CFBundleIdentifier: {plist.get('CFBundleIdentifier')}"
    )
executable = plist.get("CFBundleExecutable")
if not executable:
    raise SystemExit("ada-package: Info.plist does not declare CFBundleExecutable")
runner = contents / "MacOS" / executable
if not runner.is_file() or runner.stat().st_size == 0:
    raise SystemExit(f"ada-package: missing or empty runner {runner}")
with runner.open("rb") as handle:
    head = handle.read(16)
if head[:4] not in (b"\xcf\xfa\xed\xfe", b"\xfe\xed\xfa\xcf"):
    raise SystemExit(f"ada-package: .app runner is not Mach-O: {runner}")
cputype = int.from_bytes(head[4:8], "little")
detected_arch = {0x01000007: "x86_64", 0x0100000C: "arm64"}.get(cputype, f"unknown(0x{cputype:x})")
if detected_arch != host_arch:
    raise SystemExit(
        f"ada-package: macOS runner architecture mismatch: detected {detected_arch}, expected {host_arch}"
    )
resources = contents / "Resources"
metadata = resources / "nsh" / "app.json"
if not metadata.is_file():
    raise SystemExit(f"ada-package: missing {metadata}")
app_meta = json.loads(metadata.read_text())
if app_meta.get("id") != config["id"]:
    raise SystemExit(f"ada-package: unexpected id in {metadata}: {app_meta.get('id')}")
icon = resources / "AppIcon.icns"
if not icon.is_file() or icon.stat().st_size == 0:
    raise SystemExit(f"ada-package: missing generated icon {icon}")
print(f"ada-package: macOS app validated {app}")
PYMACOS
  render="${runner_dir}/ada-render"
  copy_file 755 "$render" "$app/Contents/MacOS/ada-render"
  copy_file 644 "$next_dir/crates/ada-render/README.md" "$app/Contents/Resources/licenses/ada-render/README.md"
  cp -R "$next_dir/crates/ada-render/licenses" "$app/Contents/Resources/licenses/ada-render/" || fail "could not copy ada-render licenses"
  game="${runner_dir}/ada-game"
  copy_file 755 "$game" "$app/Contents/MacOS/ada-game"
  copy_file 644 "$next_dir/crates/ada-game/LICENSES.md" "$app/Contents/Resources/licenses/ada-game/LICENSES.md"
  # We add ada-render and ada-game to the bundle: the helpers must be signed first and the
  # signature nsh made refreshed so the .app seal is valid. Without an identity it signs ad hoc,
  # like nsh; it is never notarized.
  if [ "$macos_mode" = adhoc ]; then
    codesign --force --sign - --timestamp=none "$app/Contents/MacOS/ada-render" || fail "ad-hoc codesign failed for ada-render"
    codesign --force --sign - --timestamp=none "$app/Contents/MacOS/ada-game" || fail "ad-hoc codesign failed for ada-game"
    codesign --force --sign - --timestamp=none "$app" || fail "ad-hoc codesign failed for $app"
  else
    codesign --force --sign "$sign_identity" --options runtime --timestamp "$app/Contents/MacOS/ada-render" || fail "codesign with ADA_MACOS_SIGN failed for ada-render"
    codesign --force --sign "$sign_identity" --options runtime --timestamp "$app/Contents/MacOS/ada-game" || fail "codesign with ADA_MACOS_SIGN failed for ada-game"
    codesign --force --sign "$sign_identity" --options runtime --timestamp "$app" || fail "codesign with ADA_MACOS_SIGN failed for $app"
  fi
  codesign --verify --deep --strict "$app" || fail "codesign --verify --deep --strict failed for $app"
  if [ "$macos_mode" = notarize ]; then
    zip_path="$runtime/$name-notarize.zip"
    ditto -c -k --keepParent "$app" "$zip_path" || fail "ditto failed packaging $app for notarization"
    if notary_out=$(xcrun notarytool submit "$zip_path" --apple-id "$apple_id" --password "$apple_pass" --team-id "$apple_team" --wait 2>&1); then
      :
    else
      fail 'xcrun notarytool rejected or failed notarization; package is not notarized'
    fi
    case $notary_out in
      *"status: Accepted"*) ;;
      *) fail 'xcrun notarytool did not accept notarization (status other than Accepted); package is not notarized' ;;
    esac
    xcrun stapler staple "$app" || fail "xcrun stapler staple failed for $app"
    xcrun stapler validate "$app" || fail "xcrun stapler validate failed for $app"
    printf 'ada-package: macOS package signed and notarized: %s\n' "$app"
  elif [ "$macos_mode" = sign ]; then
    printf 'ada-package: macOS package signed (not notarized): %s\n' "$app"
  else
    printf 'ada-package: macOS package with ad-hoc signature (not notarized): %s\n' "$app"
  fi
  # Disk image with the validated .app and the /Applications link.
  dmg="$out/$name-$version-$host_arch.dmg"
  dmg_stage="$runtime/dmg-stage"
  dmg_mount="$runtime/dmg-mount"
  mkdir -p "$dmg_stage" "$dmg_mount" || fail "could not create the .dmg staging directories"
  ditto "$app" "$dmg_stage/$name.app" || fail "ditto failed staging $app for the .dmg"
  ln -s /Applications "$dmg_stage/Applications" || fail "could not create the Applications link in the .dmg staging directory"
  hdiutil create -volname "$name" -srcfolder "$dmg_stage" -ov -format UDZO "$dmg" || fail "hdiutil create failed for $dmg"
  hdiutil verify "$dmg" || fail "hdiutil verify failed for $dmg"
  if [ -n "$sign_identity" ]; then
    codesign --force --sign "$sign_identity" --timestamp "$dmg" || fail "codesign with ADA_MACOS_SIGN failed for $dmg"
    codesign --verify --verbose=2 "$dmg" || fail "codesign --verify failed for $dmg"
  fi
  if [ "$macos_mode" = notarize ]; then
    if dmg_notary_out=$(xcrun notarytool submit "$dmg" --apple-id "$apple_id" --password "$apple_pass" --team-id "$apple_team" --wait 2>&1); then
      :
    else
      fail 'xcrun notarytool rejected or failed .dmg notarization; disk image is not notarized'
    fi
    case $dmg_notary_out in
      *"status: Accepted"*) ;;
      *) fail 'xcrun notarytool did not accept .dmg notarization (status other than Accepted); disk image is not notarized' ;;
    esac
    xcrun stapler staple "$dmg" || fail "xcrun stapler staple failed for $dmg"
    xcrun stapler validate "$dmg" || fail "xcrun stapler validate failed for $dmg"
    hdiutil verify "$dmg" || fail "hdiutil verify failed after stapling $dmg"
  fi
  hdiutil attach -readonly -nobrowse -mountpoint "$dmg_mount" "$dmg" >/dev/null || fail "hdiutil attach failed for $dmg"
  if [ ! -d "$dmg_mount/$name.app/Contents/MacOS" ] || [ ! -L "$dmg_mount/Applications" ] || [ "$(readlink "$dmg_mount/Applications")" != /Applications ]; then
    hdiutil detach "$dmg_mount" >/dev/null 2>&1 || true
    fail "the .dmg does not contain $name.app and the /Applications link: $dmg"
  fi
  hdiutil detach "$dmg_mount" >/dev/null || fail "hdiutil detach failed for $dmg"
  if [ -n "$sign_identity" ]; then
    printf 'ada-package: macOS disk image at %s (signed with ADA_MACOS_SIGN; notarized when credentials are set)\n' "$dmg"
  else
    printf 'ada-package: macOS disk image at %s (ad-hoc build, not signed with a certificate, not notarized)\n' "$dmg"
  fi
  # NSH updater archive: top-level ADA.app/ with permissions, symlinks and signature preserved.
  update_arch=$host_arch
  if [ "$host_arch" = arm64 ]; then update_arch=aarch64; fi
  update_zip="$out/$name-$version-macos-$update_arch.zip"
  ditto -c -k --keepParent "$app" "$update_zip" || fail "ditto failed creating macOS update archive $update_zip"
  "$python_bin" - "$update_zip" "$name.app" <<'PYMACZIP' || exit 1
import json
import plistlib
from pathlib import Path
import sys
import zipfile

zip_path = Path(sys.argv[1])
app_name = sys.argv[2]
config = json.loads(Path("views/nsh.json").read_text())


def fail(message):
    raise SystemExit(f"ada-package: {message}")


if not zip_path.is_file() or zip_path.stat().st_size == 0:
    fail(f"missing or empty macOS update archive: {zip_path}")
with zipfile.ZipFile(zip_path) as archive:
    names = archive.namelist()
    tops = {name.split("/", 1)[0] for name in names}
    if tops != {app_name} or any(
        name.startswith("/") or ".." in Path(name).parts for name in names
    ):
        fail(
            f"macOS update archive {zip_path} must have a single top-level directory {app_name}/ "
            f"(found: {', '.join(sorted(tops)) or 'nothing'})"
        )
    required = (
        f"{app_name}/Contents/Info.plist",
        f"{app_name}/Contents/Resources/nsh/app.json",
        f"{app_name}/Contents/Resources/nsh/assets/nsh-updater.json",
    )
    for expected in required:
        if expected not in names:
            if expected.endswith("nsh/assets/nsh-updater.json"):
                fail(
                    f"missing {expected} in {zip_path}: configure "
                    '"updater": {"github": "darkplace/ADA"} in views/nsh.json so NSH bundles '
                    "the updater config asset"
                )
            fail(f"missing {expected} in {zip_path}")
    plist = plistlib.loads(archive.read(f"{app_name}/Contents/Info.plist"))
    executable = plist.get("CFBundleExecutable")
    if not executable:
        fail(f"Info.plist in {zip_path} does not declare CFBundleExecutable")
    runner_entry = f"{app_name}/Contents/MacOS/{executable}"
    if runner_entry not in names:
        fail(f"missing {runner_entry} in {zip_path}")
    runner_info = archive.getinfo(runner_entry)
    if not (runner_info.external_attr >> 16) & 0o111:
        fail(f"{runner_entry} in {zip_path} is not executable")
    metadata = json.loads(
        archive.read(f"{app_name}/Contents/Resources/nsh/app.json").decode("utf-8")
    )
    if metadata.get("id") != config["id"]:
        fail(f"unexpected id in {zip_path} nsh/app.json: {metadata.get('id')!r}")
    updater_bytes = archive.read(f"{app_name}/Contents/Resources/nsh/assets/nsh-updater.json")
    if not updater_bytes:
        fail(f"empty {app_name}/Contents/Resources/nsh/assets/nsh-updater.json in {zip_path}")
    try:
        updater = json.loads(updater_bytes.decode("utf-8"))
    except Exception as error:
        fail(f"invalid nsh-updater.json in {zip_path}: {error}")
    if not isinstance(updater, dict):
        fail(f"invalid nsh-updater.json in {zip_path}: expected a JSON object")
print(f"ada-package: macOS update archive validated {zip_path}")
PYMACZIP
  update_verify="$runtime/macos-update-verify"
  mkdir -p "$update_verify" || fail "could not create $update_verify"
  ditto -x -k "$update_zip" "$update_verify" || fail "ditto failed extracting $update_zip for signature verification"
  [ -d "$update_verify/$name.app" ] || fail "extracted macOS update archive has no top-level $name.app: $update_zip"
  codesign --verify --deep --strict "$update_verify/$name.app" || fail "codesign --verify --deep --strict failed for $name.app extracted from $update_zip"
  printf 'ada-package: macOS update archive at %s (top-level %s.app; codesign --verify --deep --strict passed on the extracted app)\n' "$update_zip" "$name"
elif [ "$target" = windows ]; then
  win_dir="$out/$name"
  [ -d "$win_dir" ] || fail "missing generated directory $win_dir"
  render="${runner_dir}/ada-render.exe"
  game="${runner_dir}/ada-game.exe"
  # Git Bash may not ship GNU install; cp/mkdir suffice on Windows (no Unix mode bits).
  mkdir -p "$win_dir/licenses/ada-render" || fail "could not create $win_dir/licenses/ada-render"
  cp "$render" "$win_dir/ada-render.exe" || fail "could not copy ada-render.exe to the package"
  cp "$next_dir/crates/ada-render/README.md" "$win_dir/licenses/ada-render/README.md" || fail "could not copy ada-render README.md to the package"
  cp -R "$next_dir/crates/ada-render/licenses" "$win_dir/licenses/ada-render/" || fail "could not copy ada-render licenses"
  mkdir -p "$win_dir/licenses/ada-game" || fail "could not create $win_dir/licenses/ada-game"
  cp "$game" "$win_dir/ada-game.exe" || fail "could not copy ada-game.exe to the package"
  cp "$next_dir/crates/ada-game/LICENSES.md" "$win_dir/licenses/ada-game/LICENSES.md" || fail "could not copy LICENSES.md to the package"
  py_out=$out
  py_win_dir=$win_dir
  py_iscc=$iscc_path
  py_runner=$runner
  py_webview2=$win_webview2
  if [ -n "$py_webview2" ]; then
    if [ "$host_os" = windows ] && command -v cygpath >/dev/null 2>&1; then
      py_webview2=$(cygpath -w "$py_webview2")
    else
      wv2_dir=$(dirname "$py_webview2")
      wv2_base=${py_webview2##*/}
      py_webview2=$(cd "$wv2_dir" && pwd)/$wv2_base || py_webview2=$win_webview2
    fi
  fi
  if [ "$host_os" = windows ] && command -v cygpath >/dev/null 2>&1; then
    py_out=$(cygpath -w "$out")
    py_win_dir=$(cygpath -w "$win_dir")
    py_runner=$(cygpath -w "$py_runner")
    if [ -n "$py_iscc" ]; then
      py_iscc=$(cygpath -w "$py_iscc")
    fi
  fi
  "$python_bin" - "$py_out" "$py_win_dir" "$host_arch" "$py_iscc" "$py_runner" "$manifest_helper_arg" "$py_webview2" <<'PYWINDOWS' || exit 1
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import urllib.request
import zipfile
import xml.etree.ElementTree as ET

out_arg, win_dir_arg, host_arch, iscc_arg, runner_arg, manifest_helper_path, webview2_arg = sys.argv[1:8]
WEBVIEW2_URL = "https://go.microsoft.com/fwlink/p/?LinkId=2124703"
WEBVIEW2_NAME = "MicrosoftEdgeWebview2Setup.exe"


def fail(message):
    raise SystemExit(f"ada-package: {message}")


def normalize_path(label, raw):
    value = os.fspath(raw)
    if os.name == "nt":
        match = re.match(r"^/(?:cygdrive/)?([A-Za-z])(?:/(.*))?$", value)
        if match:
            drive = match.group(1).upper()
            rest = (match.group(2) or "").replace("/", "\\")
            value = f"{drive}:\\{rest}" if rest else f"{drive}:\\"
        path = Path(value)
    else:
        match = re.match(r"^([A-Za-z]):[\\/](.*)$", value)
        if match and os.environ.get("MSYSTEM"):
            value = "/" + match.group(1).lower() + "/" + match.group(2).replace("\\", "/")
        path = Path(value)
    if not path.is_absolute():
        fail(
            f"{label} is not an absolute path usable by Python "
            f"(os.name={os.name}, value={raw!r}); if it is an MSYS path without cygpath, "
            "use a path with a recognizable drive/root or define cygpath"
        )
    return path


def load_manifest_helper(helper_path):
    import importlib.util

    spec = importlib.util.spec_from_file_location("ada_pe_manifest", helper_path)
    if spec is None or spec.loader is None:
        fail(f"could not load the shared PE manifest parser: {helper_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


manifest_helper = load_manifest_helper(manifest_helper_path)


def checked_manifest(data, label, role):
    try:
        manifest_helper.check_manifest_bytes(data, label, role)
    except ValueError as error:
        fail(str(error))


out = normalize_path("output directory", out_arg)
win_dir = normalize_path("package directory", win_dir_arg)
runner = normalize_path("compiled runner", runner_arg)
iscc = ""
if iscc_arg:
    iscc = str(normalize_path("ISCC", iscc_arg))
if not iscc:
    fail("missing Inno Setup 6 (ISCC): the Windows installer is mandatory")
webview2_source = ""
if webview2_arg:
    webview2_source = str(normalize_path("ADA_WEBVIEW2_BOOTSTRAPPER", webview2_arg))


def file_stem(value):
    stem = "".join(
        ch for ch in value
        if ord(ch) >= 32 and ch not in '<>:"/\\|?*'
    )
    stem = stem.lstrip().rstrip(". ")
    return stem or "App"


config = json.loads(Path("views/nsh.json").read_text())
name = config["name"]
version = config.get("version")
if not isinstance(version, str) or not version:
    fail("views/nsh.json has no version for the Windows update archive")

source_licenses = Path("crates/ada-render/licenses")

# WebView2 Evergreen bootstrapper: never committed, kept in the output directory only.
bootstrapper = out / WEBVIEW2_NAME
if webview2_source:
    source_bootstrapper = Path(webview2_source)
    if not source_bootstrapper.is_file() or source_bootstrapper.stat().st_size == 0:
        fail(f"ADA_WEBVIEW2_BOOTSTRAPPER is missing or empty: {webview2_source}")
    shutil.copyfile(source_bootstrapper, bootstrapper)
else:
    request = urllib.request.Request(WEBVIEW2_URL, headers={"User-Agent": "ada-package"})
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            bootstrapper_bytes = response.read()
    except Exception as error:
        fail(f"could not download the WebView2 Evergreen bootstrapper from {WEBVIEW2_URL}: {error}")
    if not bootstrapper_bytes:
        fail(f"empty WebView2 Evergreen bootstrapper download from {WEBVIEW2_URL}")
    bootstrapper.write_bytes(bootstrapper_bytes)
if not bootstrapper.is_file() or bootstrapper.stat().st_size == 0 or bootstrapper.read_bytes()[:2] != b"MZ":
    fail(f"the WebView2 Evergreen bootstrapper is not a valid Windows executable: {bootstrapper}")
print(f"ada-package: WebView2 Evergreen bootstrapper ready at {bootstrapper}")


def pe_arch(path):
    if not path.is_file() or path.stat().st_size == 0:
        fail(f"missing or empty {path}")
    with path.open("rb") as handle:
        head = handle.read(4096)
    if head[:2] != b"MZ":
        fail(f"{path} is not a Windows executable")
    pe_offset = int.from_bytes(head[0x3C:0x40], "little")
    if pe_offset + 6 > len(head) or head[pe_offset:pe_offset + 4] != b"PE\x00\x00":
        fail(f"{path} has an MZ header without a PE signature")
    machine = int.from_bytes(head[pe_offset + 4:pe_offset + 6], "little")
    arch = {0x8664: "x86_64", 0xAA64: "arm64"}.get(machine, f"unknown(0x{machine:x})")
    if arch != host_arch:
        fail(f"unexpected PE architecture in {path}: detected {arch}, expected {host_arch}")
    return arch


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


exe = win_dir / f"{file_stem(name)}.exe"
game_exe = win_dir / "ada-game.exe"
render_exe = win_dir / "ada-render.exe"
for packaged_exe in (exe, game_exe, render_exe):
    pe_arch(packaged_exe)
metadata = win_dir / "nsh" / "app.json"
if not metadata.is_file():
    fail(f"missing {metadata}")
app_meta = json.loads(metadata.read_text())
if app_meta.get("id") != config["id"]:
    fail(f"unexpected id in {metadata}: {app_meta.get('id')}")
icon = win_dir / "nsh" / "icon.ico"
if not icon.is_file() or icon.stat().st_size == 0:
    fail(f"missing generated icon {icon}")
license_entries = ["licenses/ada-render/README.md"] + [
    f"licenses/ada-render/licenses/{path.name}"
    for path in sorted(source_licenses.iterdir())
    if path.is_file()
]
for entry in license_entries:
    license_file = win_dir / entry
    if not license_file.is_file() or license_file.stat().st_size == 0:
        fail(f"missing license {license_file}")

if not runner.is_file() or runner.stat().st_size == 0:
    fail(f"missing or empty compiled runner: {runner}")
checked_manifest(runner.read_bytes(), str(runner), "runner")
exe_bytes = exe.read_bytes()
# NSH embeds icon/app.json in the packaged PE and rewrites .rsrc keeping the
# RT_MANIFEST manifest (requireAdministrator uiAccess=false); that is why the sha256 of the
# packaged ADA.exe can differ from the compiled runner. The manifest is validated in
# both and the real packaged hash is taken as the reference for .zip, MSIX and
# install (which must keep that same ADA.exe).
checked_manifest(exe_bytes, str(exe), "runner")
expected_exe_hashes = {exe.name: sha256_bytes(exe_bytes)}
for helper_exe in (game_exe, render_exe):
    helper_bytes = helper_exe.read_bytes()
    checked_manifest(helper_bytes, str(helper_exe), "helper")
    expected_exe_hashes[helper_exe.name] = sha256_bytes(helper_bytes)

# nsh creates the .zip before we add the helpers and licenses: it is regenerated in full.
archive = out / f"{name}.zip"
with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as package:
    for path in sorted(win_dir.rglob("*")):
        if path.is_dir():
            continue
        entry = f"{name}/{path.relative_to(win_dir).as_posix()}"
        info = zipfile.ZipInfo(entry)
        info.compress_type = zipfile.ZIP_DEFLATED
        info.external_attr = (path.stat().st_mode & 0xFFFF) << 16
        package.writestr(info, path.read_bytes())

with zipfile.ZipFile(archive) as package:
    names = set(package.namelist())
    for expected in (
        f"{name}/{exe.name}",
        f"{name}/nsh/app.json",
        f"{name}/nsh/icon.ico",
        f"{name}/ada-game.exe",
        f"{name}/ada-render.exe",
        *(f"{name}/{entry}" for entry in license_entries),
    ):
        if expected not in names:
            fail(f"missing {expected} in {archive}")
    for label, role in ((exe.name, "runner"), ("ada-game.exe", "helper"), ("ada-render.exe", "helper")):
        entry = f"{name}/{label}"
        with package.open(entry) as zipped:
            zipped_bytes = zipped.read()
        if not zipped_bytes or zipped_bytes[:2] != b"MZ":
            fail(f"{entry} in {archive} is not a Windows executable")
        if sha256_bytes(zipped_bytes) != expected_exe_hashes[label]:
            fail(f"{entry} in {archive} does not match packaged {label}")
        checked_manifest(zipped_bytes, f"{entry} in {archive}", role)
print(
    f"ada-package: requireAdministrator manifest verified in {exe.name} "
    "(directory and .zip); ada-render.exe/ada-game.exe without elevation"
)

# NSH updater archive: same top-level directory as ADA.zip under the release archive name.
update_arch = "aarch64" if host_arch == "arm64" else "x86_64"
update_archive = out / f"{name}-{version}-windows-{update_arch}.zip"
with zipfile.ZipFile(update_archive, "w", zipfile.ZIP_DEFLATED) as package:
    for path in sorted(win_dir.rglob("*")):
        if path.is_dir():
            continue
        entry = f"{name}/{path.relative_to(win_dir).as_posix()}"
        info = zipfile.ZipInfo(entry)
        info.compress_type = zipfile.ZIP_DEFLATED
        info.external_attr = (path.stat().st_mode & 0xFFFF) << 16
        package.writestr(info, path.read_bytes())
with zipfile.ZipFile(update_archive) as package:
    names = package.namelist()
    tops = {entry.split("/", 1)[0] for entry in names}
    if tops != {name} or any(
        entry.startswith("/") or ".." in Path(entry).parts for entry in names
    ):
        fail(
            f"update archive {update_archive} must have a single top-level directory {name}/ "
            f"(found: {', '.join(sorted(tops)) or 'nothing'})"
        )
    for expected in (
        f"{name}/{exe.name}",
        f"{name}/ada-game.exe",
        f"{name}/ada-render.exe",
        f"{name}/nsh/app.json",
        f"{name}/nsh/assets/nsh-updater.json",
    ):
        if expected not in names:
            if expected.endswith("nsh/assets/nsh-updater.json"):
                fail(
                    f"missing {expected} in {update_archive}: configure "
                    '"updater": {"github": "darkplace/ADA"} in views/nsh.json so NSH bundles '
                    "the updater config asset"
                )
            fail(f"missing {expected} in {update_archive}")
    update_meta = json.loads(package.read(f"{name}/nsh/app.json").decode("utf-8"))
    if update_meta.get("id") != config["id"]:
        fail(f"unexpected id in {update_archive} nsh/app.json: {update_meta.get('id')!r}")
    updater_bytes = package.read(f"{name}/nsh/assets/nsh-updater.json")
    if not updater_bytes:
        fail(f"empty {name}/nsh/assets/nsh-updater.json in {update_archive}")
    try:
        updater_data = json.loads(updater_bytes.decode("utf-8"))
    except Exception as error:
        fail(f"invalid {name}/nsh/assets/nsh-updater.json in {update_archive}: {error}")
    if not isinstance(updater_data, dict):
        fail(
            f"invalid {name}/nsh/assets/nsh-updater.json in {update_archive}: "
            "expected a JSON object"
        )
    for label, role in ((exe.name, "runner"), ("ada-game.exe", "helper"), ("ada-render.exe", "helper")):
        entry = f"{name}/{label}"
        with package.open(entry) as zipped:
            zipped_bytes = zipped.read()
        if not zipped_bytes or zipped_bytes[:2] != b"MZ":
            fail(f"{entry} in {update_archive} is not a Windows executable")
        if sha256_bytes(zipped_bytes) != expected_exe_hashes[label]:
            fail(f"{entry} in {update_archive} does not match packaged {label}")
        checked_manifest(zipped_bytes, f"{entry} in {update_archive}", role)
print(
    f"ada-package: Windows update archive available at {update_archive} "
    f"(single top-level {name}/ with nsh/app.json and nsh/assets/nsh-updater.json)"
)

if os.environ.get("ADA_WINDOWS_CERT"):
    msix = out / f"{name}.msix"
    if not msix.is_file() or msix.stat().st_size == 0:
        fail(f"nsh did not generate the MSIX {msix}")
    try:
        with zipfile.ZipFile(msix) as package:
            infos = package.infolist()
            manifest_infos = [
                info for info in infos
                if info.filename.replace("\\", "/").rsplit("/", 1)[-1].lower() == "appxmanifest.xml"
            ]
            if not manifest_infos:
                raise ValueError("does not include AppxManifest.xml")
            try:
                manifest_root = ET.fromstring(package.read(manifest_infos[0]))
            except ET.ParseError as error:
                raise ValueError(f"invalid AppxManifest.xml: {error}")
            if not manifest_root.tag.rsplit("}", 1)[-1] == "Package":
                raise ValueError(f"unexpected AppxManifest.xml root: {manifest_root.tag}")
            for required, expected_hash, role in (
                (exe.name, expected_exe_hashes[exe.name], "runner"),
                ("ada-render.exe", expected_exe_hashes["ada-render.exe"], "helper"),
                ("ada-game.exe", expected_exe_hashes["ada-game.exe"], "helper"),
            ):
                matches = [
                    info for info in infos
                    if info.filename.replace("\\", "/").rsplit("/", 1)[-1].lower()
                    == required.lower()
                ]
                if not matches:
                    raise ValueError(f"does not include {required}")
                for info in matches:
                    zipped_bytes = package.read(info)
                    if not zipped_bytes or zipped_bytes[:2] != b"MZ":
                        raise ValueError(f"{info.filename} is not a non-empty Windows executable")
                    if sha256_bytes(zipped_bytes) != expected_hash:
                        raise ValueError(
                            f"{info.filename} does not match packaged {required}"
                        )
                    try:
                        manifest_helper.check_manifest_bytes(zipped_bytes, info.filename, role)
                    except ValueError as error:
                        raise ValueError(str(error))
    except Exception as error:
        msix.unlink(missing_ok=True)
        fail(
            f"the signed MSIX {msix} does not contain ADA.exe with consistent manifest and sha256 "
            f"nor valid helpers ({error}); nsh 0.9.0 cannot add helpers to the "
            "MSIX and an incomplete MSIX is not emitted"
        )
    print(
        f"ada-package: signed MSIX available at {msix} "
        "(AppxManifest.xml validated; MSIX targets Windows 11, which includes the WebView2 runtime; "
        "the mandatory Inno Setup .exe installer installs WebView2 on systems without it)"
    )


def inventory_exes(root):
    return {
        path: (path.stat().st_size, path.stat().st_mtime_ns)
        for path in root.rglob("*.exe")
        if path.is_file()
    }


def validate_installer(path):
    if not path.is_file() or path.stat().st_size == 0:
        fail(f"missing or empty Windows installer: {path}")
    with path.open("rb") as handle:
        if handle.read(2) != b"MZ":
            fail(f"the Windows installer has no MZ header: {path}")
    return path


def verify_source_binaries():
    for packaged_exe in (exe, game_exe, render_exe):
        data = packaged_exe.read_bytes()
        if sha256_bytes(data) != expected_exe_hashes[packaged_exe.name]:
            fail(f"{packaged_exe} changed during Windows packaging")
        checked_manifest(
            data, str(packaged_exe), "runner" if packaged_exe == exe else "helper"
        )


def write_inno_script(iss_path):
    package_files = sorted(
        path for path in win_dir.rglob("*") if path.is_file()
    )
    version = config.get("version", "0.0.0")
    lines = [
        "[Setup]",
        f"AppId={config['id']}",
        f"AppName={name}",
        f"AppVersion={version}",
        f"DefaultDirName={{localappdata}}\\Programs\\{file_stem(name)}",
        f"DefaultGroupName={name}",
        "PrivilegesRequired=lowest",
        "DisableProgramGroupPage=yes",
        "OutputDir=.",
        f"OutputBaseFilename={file_stem(name)}-Setup-{version}",
        "Compression=lzma",
        "SolidCompression=yes",
        "",
        "[Files]",
    ]
    for path in package_files:
        rel = path.relative_to(win_dir)
        rel_text = rel.as_posix()
        if any(ch in rel_text for ch in ('"', "\n", "\r")):
            fail(f"file name unsuitable for Inno Setup: {rel_text}")
        rel_win = rel_text.replace("/", "\\")
        parent = rel.parent.as_posix()
        dest_dir = "{app}" if parent == "." else "{app}\\" + parent.replace("/", "\\")
        lines.append(
            f'Source: "{name}\\{rel_win}"; DestDir: "{dest_dir}"; Flags: ignoreversion'
        )
    lines += [
        f'Source: "{WEBVIEW2_NAME}"; Flags: dontcopy',
        "",
        "[Icons]",
        f'Name: "{{userprograms}}\\{name}"; Filename: "{{app}}\\{file_stem(name)}.exe"',
        "",
        "[Code]",
        "function WebView2Installed(): Boolean;",
        "var",
        "  Version: String;",
        "begin",
        "  Result := False;",
        "  if RegQueryStringValue(HKLM, 'SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) then",
        "    if (Version <> '') and (Version <> '0.0.0.0') then",
        "      Result := True;",
        "  if not Result then",
        "    if RegQueryStringValue(HKLM, 'SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) then",
        "      if (Version <> '') and (Version <> '0.0.0.0') then",
        "        Result := True;",
        "  if not Result then",
        "    if RegQueryStringValue(HKCU, 'SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) then",
        "      if (Version <> '') and (Version <> '0.0.0.0') then",
        "        Result := True;",
        "end;",
        "",
        "function PrepareToInstall(var NeedsRestart: Boolean): String;",
        "var",
        "  ResultCode: Integer;",
        "begin",
        "  Result := '';",
        "  if not WebView2Installed() then",
        "  begin",
        f"    ExtractTemporaryFile('{WEBVIEW2_NAME}');",
        f"    if not Exec(ExpandConstant('{{tmp}}\\{WEBVIEW2_NAME}'), '/silent /install', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then",
        "      Result := 'The Microsoft Edge WebView2 runtime installer could not be started.'",
        "    else if ResultCode <> 0 then",
        "      Result := Format('The Microsoft Edge WebView2 runtime installer failed (exit code %d).', [ResultCode])",
        "    else if not WebView2Installed() then",
        "      Result := 'The Microsoft Edge WebView2 runtime is still missing after installation.';",
        "  end;",
        "end;",
    ]
    iss_path.write_text("\r\n".join(lines) + "\r\n", encoding="utf-8")
    print(
        f"ada-package: generated {iss_path} (per-user install into "
        "%LOCALAPPDATA%\\Programs)"
    )


if iscc:
    iss = out / "ADA.iss"
    write_inno_script(iss)
    verify_source_binaries()
    before = inventory_exes(out)
    result = subprocess.run(
        [iscc, str(iss)],
        cwd=str(out),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
    )
    if result.returncode != 0:
        tail = (result.stdout or "").strip().splitlines()[-8:]
        detail = " | ".join(line.strip() for line in tail if line.strip())
        fail(f"ISCC failed with code {result.returncode}" + (f": {detail}" if detail else ""))
    after = inventory_exes(out)
    changed = [
        path for path, stat_value in after.items()
        if path not in before or before[path] != stat_value
    ]
    output_path = None
    match = re.search(r"Resulting Setup program filename:\s*(.+)", result.stdout or "", re.IGNORECASE)
    if match:
        candidate = Path(match.group(1).strip().strip('"'))
        if not candidate.is_absolute():
            candidate = out / candidate
        if candidate.suffix.lower() == ".exe" and candidate.is_file():
            output_path = candidate
    exe_changed = sorted(path for path in changed if path.suffix.lower() == ".exe")
    if output_path is not None:
        installer = validate_installer(output_path)
    elif len(exe_changed) == 1:
        installer = validate_installer(exe_changed[0])
    elif len(exe_changed) > 1:
        installer = validate_installer(max(exe_changed, key=lambda path: path.stat().st_mtime_ns))
    else:
        fail(f"ISCC exited with code 0 but no new .exe installer was generated in {out}")
    verify_source_binaries()
    print(
        f"ada-package: Windows installer {installer} "
        "(ADA.exe source with manifest and helpers verified before/after ISCC; "
        "WebView2 Evergreen bootstrapper embedded and installed silently when missing; "
        "the installed content is verified in the Windows VM)"
    )
else:
    fail("missing Inno Setup 6 (ISCC): the Windows installer is mandatory")

print(f"ada-package: Windows package available at {win_dir} and {archive}")
PYWINDOWS
  if [ "$win_msix" -eq 1 ]; then
    msix="$out/$name.msix"
    [ -f "$msix" ] && [ -s "$msix" ] || fail "nsh did not generate the expected MSIX: $msix"
    if ! verify_authenticode "$msix"; then
      rm -f "$msix"
      fail "the MSIX Authenticode signature is not valid: $msix (removed, not emitted without a valid signature)"
    fi
    printf 'ada-package: MSIX signed and verified at %s\n' "$msix"
  else
    [ ! -e "$out/$name.msix" ] || fail "unexpected MSIX exists with no certificate defined: $out/$name.msix (neither signed nor simulated)"
    printf 'ada-package: no MSIX (no simulated signature; define ADA_WINDOWS_CERT and NSH_WINDOWS_CERT_PASSWORD to sign it)\n'
  fi
else
  fail "unhandled target: $target"
fi

if [ -d "$staged_updates" ]; then
  for staged in "$staged_updates"/*; do
    [ -f "$staged" ] || continue
    cp "$staged" "$out/" || fail "could not restore staged update archive $staged"
  done
fi
have_linux=0
have_macos=0
have_windows=0
for candidate in "$out/$name-$version"-linux-*.tar.gz; do
  if [ -f "$candidate" ]; then have_linux=1; fi
done
for candidate in "$out/$name-$version"-macos-*.zip; do
  if [ -f "$candidate" ]; then have_macos=1; fi
done
for candidate in "$out/$name-$version"-windows-*.zip; do
  if [ -f "$candidate" ]; then have_windows=1; fi
done
if [ "$have_linux" -eq 1 ] && [ "$have_macos" -eq 1 ] && [ "$have_windows" -eq 1 ]; then
  manifest_script="$next_dir/scripts/ada-update-manifest.sh"
  [ -x "$manifest_script" ] || fail "missing or not executable $manifest_script"
  "$manifest_script" --dir "$out" --out "$out" || fail "failed: scripts/ada-update-manifest.sh"
  printf 'ada-package: update manifest at %s/latest.json\n' "$out"
else
  missing_updates=
  if [ "$have_linux" -eq 0 ]; then
    missing_updates="$missing_updates linux ($name-$version-linux-<x86_64|aarch64>.tar.gz)"
  fi
  if [ "$have_macos" -eq 0 ]; then
    missing_updates="$missing_updates macos ($name-$version-macos-<x86_64|aarch64>.zip)"
  fi
  if [ "$have_windows" -eq 0 ]; then
    missing_updates="$missing_updates windows ($name-$version-windows-<x86_64|aarch64>.zip)"
  fi
  printf 'ada-package: latest.json not generated; update archives still needed for this release:%s\n' "$missing_updates"
fi
