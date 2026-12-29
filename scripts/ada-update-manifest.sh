#!/bin/sh
# Generate and validate latest.json for GitHub Releases from the platform update archives.
# The NSH updater in ADA reads
# https://github.com/darkplace/ADA/releases/latest/download/latest.json.
# Usage: scripts/ada-update-manifest.sh [--out DIR] [--dir DIR] [--entry DIR] [ARCHIVE...]
# With no archives, discovers ADA-<version>-linux-<x86_64|aarch64>.tar.gz,
# ADA-<version>-macos-<x86_64|aarch64>.zip and ADA-<version>-windows-<x86_64|aarch64>.zip
# in --dir (default .runtime/package). Requires at least one archive per platform
# (linux, macos, windows), then runs the pinned NSH CLI:
#   ./nsh.sh update-manifest --entry <entry> \
#     --base-url https://github.com/darkplace/ADA/releases/download/v<version> --out <out> ...
# and validates latest.json (id dev.ada.views, version, platforms with 64-hex sha256 and
# size matching each archive and URLs under the release base URL).
set -eu

self_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH= cd -- "$self_dir/.." && pwd)
label=ada-update-manifest
fail() { printf '%s: %s\n' "$label" "$*" >&2; exit 1; }
usage() {
  printf 'Usage: %s [--out DIR] [--dir DIR] [--entry DIR] [ARCHIVE...]\n' "$0"
  printf '  Generates latest.json with nsh update-manifest from the platform update archives\n'
  printf '  (ADA-<version>-linux-<x86_64|aarch64>.tar.gz, ADA-<version>-windows-<x86_64|aarch64>.zip,\n'
  printf '  ADA-<version>-macos-<x86_64|aarch64>.zip) and validates SHA-256, size and URLs.\n'
}

out=
dir=
entry=views
while [ $# -gt 0 ]; do
  case $1 in
    --out)
      [ $# -ge 2 ] || fail '--out requires a directory'
      out=$2
      shift 2
      ;;
    --dir)
      [ $# -ge 2 ] || fail '--dir requires a directory'
      dir=$2
      shift 2
      ;;
    --entry)
      [ $# -ge 2 ] || fail '--entry requires a directory'
      entry=$2
      shift 2
      ;;
    --help|-h)
      usage
      exit 0
      ;;
    -*) fail "unknown option: $1" ;;
    *) break ;;
  esac
done

helper="$repo_root/scripts/ada-env.sh"
[ -r "$helper" ] || fail "missing helper $helper"
. "$helper"
ada_detect_os_arch
ada_find_python "$label"

case $entry in
  /*) entry_dir=$entry ;;
  *) entry_dir=$repo_root/$entry ;;
esac
entry_json="$entry_dir/nsh.json"
[ -f "$entry_json" ] || fail "missing $entry_json"

meta=$("$ADA_PYTHON" -c '
import json, sys
config = json.loads(open(sys.argv[1], encoding="utf-8").read())
missing = [
    key for key in ("name", "id", "version")
    if not isinstance(config.get(key), str) or not config[key]
]
if missing:
    raise SystemExit(sys.argv[1] + " is missing " + ", ".join(missing))
print(config["name"])
print(config["id"])
print(config["version"])
' "$entry_json") || fail "could not read $entry_json"
name=$(printf '%s\n' "$meta" | sed -n '1p')
app_id=$(printf '%s\n' "$meta" | sed -n '2p')
version=$(printf '%s\n' "$meta" | sed -n '3p')
[ -n "$name" ] && [ -n "$version" ] || fail "missing name or version in $entry_json"
[ "$app_id" = dev.ada.views ] || fail "unexpected id in $entry_json: '$app_id' (expected dev.ada.views)"

if [ $# -eq 0 ]; then
  [ -n "$dir" ] || dir="$repo_root/.runtime/package"
  [ -d "$dir" ] || fail "archive directory does not exist: $dir"
  set --
  for candidate in \
    "$dir/$name-$version-linux-x86_64.tar.gz" \
    "$dir/$name-$version-linux-aarch64.tar.gz" \
    "$dir/$name-$version-macos-x86_64.zip" \
    "$dir/$name-$version-macos-aarch64.zip" \
    "$dir/$name-$version-windows-x86_64.zip" \
    "$dir/$name-$version-windows-aarch64.zip"; do
    if [ -f "$candidate" ]; then
      set -- "$@" "$candidate"
    fi
  done
  if [ $# -eq 0 ]; then
    fail "no update archives for $name $version in $dir (expected $name-$version-linux-<x86_64|aarch64>.tar.gz, $name-$version-macos-<x86_64|aarch64>.zip and $name-$version-windows-<x86_64|aarch64>.zip)"
  fi
fi

keys=' '
seen_linux=0
seen_macos=0
seen_windows=0
archives_norm=
for archive in "$@"; do
  [ -f "$archive" ] || fail "archive does not exist: $archive"
  [ -s "$archive" ] || fail "archive is empty: $archive"
  case $archive in
    /*) archive_abs=$archive ;;
    *) archive_abs=$(CDPATH= cd -- "$(dirname -- "$archive")" && pwd)/${archive##*/} ;;
  esac
  base=${archive##*/}
  case $base in
    "$name-$version-linux-x86_64.tar.gz") key=linux-x86_64 ;;
    "$name-$version-linux-aarch64.tar.gz") key=linux-aarch64 ;;
    "$name-$version-macos-x86_64.zip") key=macos-x86_64 ;;
    "$name-$version-macos-aarch64.zip") key=macos-aarch64 ;;
    "$name-$version-windows-x86_64.zip") key=windows-x86_64 ;;
    "$name-$version-windows-aarch64.zip") key=windows-aarch64 ;;
    *)
      fail "unexpected archive name '$base' (expected $name-$version-<linux|macos|windows>-<x86_64|aarch64> with .tar.gz for linux and .zip for macOS/Windows)"
      ;;
  esac
  case $keys in
    *" $key "*) fail "duplicate archive for platform $key: $archive" ;;
  esac
  keys="$keys$key "
  case $key in
    linux-*) seen_linux=1 ;;
    macos-*) seen_macos=1 ;;
    windows-*) seen_windows=1 ;;
  esac
  archives_norm="$archives_norm
$archive_abs"
done

old_ifs=$IFS
IFS='
'
# shellcheck disable=SC2086
set -- $archives_norm
IFS=$old_ifs

missing=
if [ "$seen_linux" -eq 0 ]; then
  missing="$missing $name-$version-linux-<x86_64|aarch64>.tar.gz"
fi
if [ "$seen_macos" -eq 0 ]; then
  missing="$missing $name-$version-macos-<x86_64|aarch64>.zip"
fi
if [ "$seen_windows" -eq 0 ]; then
  missing="$missing $name-$version-windows-<x86_64|aarch64>.zip"
fi
if [ -n "$missing" ]; then
  fail "missing update archives for version $version:$missing (latest.json must cover Linux, macOS and Windows; pass every platform archive)"
fi

if [ -n "$dir" ]; then
  case $dir in
    /*) ;;
    *) dir=$(CDPATH= cd -- "$dir" && pwd) || fail "archive directory does not exist: $dir" ;;
  esac
fi
if [ -z "$out" ]; then
  if [ -n "$dir" ]; then
    out=$dir
  else
    out=$(dirname -- "$1")
  fi
fi
mkdir -p "$out" || fail "could not create $out"
out_abs=$(CDPATH= cd -- "$out" && pwd) || fail "could not resolve $out"
manifest="$out_abs/latest.json"

native_path() {
  if [ "${ADA_HOST_OS:-}" = windows ] && command -v cygpath >/dev/null 2>&1; then
    cygpath -w "$1"
  else
    printf '%s\n' "$1"
  fi
}
entry_native=$(native_path "$entry_dir")
out_native=$(native_path "$out_abs")
archive_args=$(native_path "$1")
shift
for archive in "$@"; do
  archive_args="$archive_args
$(native_path "$archive")"
done
IFS='
'
# shellcheck disable=SC2086
set -- $archive_args
IFS=$old_ifs
manifest_native=$(native_path "$manifest")
entry_json_native=$(native_path "$entry_json")

cd "$repo_root" || fail "could not enter $repo_root"
./nsh.sh update-manifest --entry "$entry_native" \
  --base-url "https://github.com/darkplace/ADA/releases/download/v$version" \
  --out "$out_native" "$@" \
  || fail "nsh update-manifest failed (the entry must configure \"updater\": {\"github\": \"darkplace/ADA\"} in nsh.json)"
[ -s "$manifest" ] || fail "nsh update-manifest did not write $manifest"

"$ADA_PYTHON" - "$manifest_native" "$entry_json_native" "$@" <<'PYVALIDATE' || fail "latest.json validation failed"
import hashlib
import json
from pathlib import Path
import re
import sys

manifest_arg, entry_arg, *archive_args = sys.argv[1:]
manifest_path = Path(manifest_arg)


def fail(message):
    try:
        manifest_path.unlink()
    except OSError:
        pass
    raise SystemExit(f"ada-update-manifest: {message}")


try:
    config = json.loads(Path(entry_arg).read_text(encoding="utf-8"))
except Exception as error:
    fail(f"cannot read {entry_arg}: {error}")
name = config.get("name")
app_id = config.get("id")
version = config.get("version")
if app_id != "dev.ada.views":
    fail(f"unexpected id in {entry_arg}: {app_id!r} (expected 'dev.ada.views')")
if not isinstance(name, str) or not name or not isinstance(version, str) or not version:
    fail(f"missing name or version in {entry_arg}")

extensions = {"linux": ".tar.gz", "macos": ".zip", "windows": ".zip"}
pattern = re.compile(
    r"^" + re.escape(name) + "-" + re.escape(version)
    + r"-(linux|macos|windows)-(x86_64|aarch64)(\.tar\.gz|\.zip)$"
)
base_url = f"https://github.com/darkplace/ADA/releases/download/v{version}"


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


expected = {}
for archive_arg in archive_args:
    archive = Path(archive_arg)
    if not archive.is_file() or archive.stat().st_size == 0:
        fail(f"missing or empty archive: {archive_arg}")
    match = pattern.match(archive.name)
    if match is None:
        fail(f"archive name does not match {name}-{version}-<os>-<arch>.<ext>: {archive.name}")
    platform_os, arch, extension = match.groups()
    if extensions[platform_os] != extension:
        fail(f"wrong extension for {platform_os}: {archive.name} (expected {extensions[platform_os]})")
    key = f"{platform_os}-{arch}"
    if key in expected:
        fail(f"duplicate archive for platform {key}")
    expected[key] = {
        "filename": archive.name,
        "sha256": sha256_file(archive),
        "size": archive.stat().st_size,
    }

try:
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
except Exception as error:
    fail(f"cannot read {manifest_path}: {error}")
if not isinstance(manifest, dict):
    fail("latest.json is not a JSON object")
if manifest.get("id") != "dev.ada.views":
    fail(f"latest.json id mismatch: {manifest.get('id')!r} (expected 'dev.ada.views')")
if manifest.get("version") != version:
    fail(f"latest.json version mismatch: {manifest.get('version')!r} (expected {version!r})")
platforms = manifest.get("platforms")
if not isinstance(platforms, dict):
    fail("latest.json has no platforms object")
if set(platforms) != set(expected):
    fail(f"latest.json platforms {sorted(platforms)} do not match the archives {sorted(expected)}")
for key in sorted(expected):
    entry = platforms[key]
    want = expected[key]
    if not isinstance(entry, dict):
        fail(f"latest.json platform {key} is not an object")
    sha = entry.get("sha256")
    if not isinstance(sha, str) or re.fullmatch(r"[0-9a-f]{64}", sha) is None:
        fail(f"latest.json platform {key} has an invalid sha256: {sha!r}")
    if sha != want["sha256"]:
        fail(f"latest.json sha256 mismatch for {key}: manifest {sha}, archive {want['sha256']}")
    size = entry.get("size")
    if not isinstance(size, int) or isinstance(size, bool) or size != want["size"]:
        fail(f"latest.json size mismatch for {key}: manifest {size!r}, archive {want['size']}")
    url = entry.get("url")
    expected_url = f"{base_url}/{want['filename']}"
    if url != expected_url:
        fail(f"latest.json url mismatch for {key}: {url!r} (expected {expected_url!r})")
for key in sorted(expected):
    want = expected[key]
    print(f"ada-update-manifest: {key} {want['filename']} sha256 {want['sha256']} size {want['size']}")
PYVALIDATE

printf 'ada-update-manifest: latest.json written and validated at %s\n' "$manifest"
