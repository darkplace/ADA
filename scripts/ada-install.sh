#!/bin/sh
# Install an already built package; never builds or launches the app.
# POSIX script with real OS/architecture detection and checked prerequisites.
set -eu

next_dir=$(cd "$(dirname "$0")/.." && pwd)
target=linux
label=ada-install
fail() { printf '%s: %s\n' "$label" "$*" >&2; exit 1; }
usage() { printf 'Usage: %s [--target linux|macos|windows]\n' "$0"; }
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
    *)
      usage >&2
      exit 1
      ;;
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

ada_find_python "$label"
python_bin=$ADA_PYTHON

case $target in
  linux)
    [ -n "${HOME:-}" ] || fail 'missing HOME to install into ~/.local/opt/ada'
    case $HOME in
      /*) ;;
      *) fail "HOME must be an absolute path (POSIX path required for Linux install): $HOME" ;;
    esac
    "$python_bin" - "$next_dir/.runtime/package" "$HOME" <<'PY' || exit 1
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile


def fail(message):
    sys.exit(f"ada-install: {message}")


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


root = Path(sys.argv[1])
home = Path(sys.argv[2])
if not home.is_absolute():
    fail("HOME must be absolute")
packages = list(root.glob("*/nsh/app.json"))
if len(packages) != 1:
    fail("exactly one Linux package is required; run ada-package.sh first")
metadata = json.loads(packages[0].read_text())
package = packages[0].parent.parent
app_id = metadata["id"]
version = metadata["version"]
if app_id != "dev.ada.views" or not re.fullmatch(r"[0-9][A-Za-z0-9.+-]*", version):
    fail("invalid package id or version")
desktop = package / f"{app_id}.desktop"
if not desktop.is_file():
    fail(f"missing {desktop}")
lines = desktop.read_text().splitlines()


def group_lines(name):
    """The lines of a launcher group, without its header."""
    inside = False
    for line in lines:
        if line.startswith("[") and line.endswith("]"):
            inside = line[1:-1] == name
            continue
        if inside:
            yield line


entry = dict(line.split("=", 1) for line in group_lines("Desktop Entry") if "=" in line)
executable = entry.get("Exec", "")
if not executable or Path(executable).name != executable:
    fail("package Exec must be the runner name")
if not os.access(package / executable, os.X_OK):
    fail("package runner is not executable")
icon = package / f"{app_id}.png"
if not icon.is_file():
    fail("missing package icon")
destination = home / ".local/opt/ada" / version
destination.parent.mkdir(parents=True, exist_ok=True)
destination.mkdir(parents=True, exist_ok=True)


def install_file(source, target):
    """Copies a file to a temp file in its destination directory and replaces it atomically."""
    mode = stat.S_IMODE(source.stat().st_mode)
    target.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(
        prefix=f".{target.name}.tmp.{os.getpid()}-", dir=target.parent
    )
    temp_path = Path(temp_name)
    try:
        with os.fdopen(fd, "wb") as out, source.open("rb") as inp:
            shutil.copyfileobj(inp, out)
            out.flush()
            os.fsync(out.fileno())
        os.chmod(temp_path, mode)
        os.replace(temp_path, target)
    except BaseException:
        temp_path.unlink(missing_ok=True)
        raise


def write_atomic(target, data, mode=0o644):
    """Writes a unique temp file in the destination directory and replaces it atomically."""
    target.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(prefix=f".{target.name}.tmp.", dir=target.parent)
    temp_path = Path(temp_name)
    try:
        with os.fdopen(fd, "wb") as out:
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
        os.chmod(temp_path, mode)
        os.replace(temp_path, target)
    except BaseException:
        temp_path.unlink(missing_ok=True)
        raise


for source in sorted(package.rglob("*")):
    if source.is_dir() and not source.is_symlink():
        continue
    if source.is_symlink() or not source.is_file():
        fail(f"non-regular entry in package: {source}")
    install_file(source, destination / source.relative_to(package))

# Desktop Entry string escaping precedes Exec argument escaping. Percent
# signs must also be escaped to prevent their interpretation as field codes.
def desktop_string(value):
    return str(value).replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t")


def exec_argument(value):
    value = str(value).replace("%", "%%")
    for char in ('\\', '"', '`', '$'):
        value = value.replace(char, "\\" + char)
    return desktop_string('"' + value + '"')


runner = exec_argument(destination / executable)
icon_path = desktop_string(destination / icon.name)


def rewrite(line, group):
    """`[Desktop Entry]` carries the absolute runner; actions keep their arguments."""
    if "=" not in line:
        return line
    key, value = line.split("=", 1)
    if key == "Exec":
        if group == "Desktop Entry":
            return f"Exec={runner}"
        arguments = value.split(" ", 1)
        rest = f" {arguments[1]}" if len(arguments) > 1 else ""
        return f"Exec={runner}{rest}"
    if key == "Icon":
        return f"Icon={icon_path}"
    return line


group = ""
rewritten = []
for line in lines:
    if line.startswith("[") and line.endswith("]"):
        group = line[1:-1]
        rewritten.append(line)
        continue
    rewritten.append(rewrite(line, group))
entry_text = "\n".join(line for line in rewritten) + "\n"
applications = home / ".local/share/applications"
installed_desktop = applications / desktop.name
write_atomic(installed_desktop, entry_text.encode())

# The icon theme looks up by name in the declared size; without this file the taskbar
# only has the generic icon even if the launcher points to the package's absolute path.
hicolor = home / ".local/share/icons/hicolor/256x256/apps"
installed_icon = hicolor / f"{app_id}.png"
write_atomic(installed_icon, icon.read_bytes())
print(f"ada-install: installed at {destination}")
print(f"ada-install: launcher {installed_desktop}")
print(f"ada-install: icon {installed_icon}")

for name in (executable, "ada-render", "ada-game"):
    packaged_file = package / name
    if not packaged_file.is_file():
        if name == executable:
            fail(f"missing packaged runner {packaged_file}")
        continue
    installed_file = destination / name
    if not installed_file.is_file():
        fail(f"missing installed copy {installed_file}")
    expected_hash = sha256(packaged_file)
    installed_hash = sha256(installed_file)
    if expected_hash != installed_hash:
        fail(
            f"sha256 of {name} does not match: packaged {expected_hash} ({packaged_file}) "
            f"!= installed {installed_hash} ({installed_file})"
        )
    print(f"ada-install: sha256 {name} {installed_hash} (package = installed)")
PY
    ;;
  macos)
    ada_need_tool "$label" codesign "to verify the macOS .app signature"
    [ -n "${HOME:-}" ] || fail 'missing HOME to install into ~/Applications'
    case $HOME in
      /*) ;;
      *) fail "HOME must be an absolute path to install into ~/Applications: $HOME" ;;
    esac
    "$python_bin" - "$next_dir/.runtime/package" "$HOME" "$next_dir/views/nsh.json" <<'PY' || exit 1
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import stat
import subprocess
import sys
import tempfile


def fail(message):
    sys.exit(f"ada-install: {message}")


def reject_links(root):
    """Rejects symbolic links, junctions and reparse points throughout the tree."""
    for current, dirnames, filenames in os.walk(root, followlinks=False):
        for entry in list(dirnames) + list(filenames):
            path = Path(current) / entry
            info = path.lstat()
            if stat.S_ISLNK(info.st_mode):
                fail(f"non-regular entry (symbolic link) in package: {path}")
            if getattr(info, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0):
                fail(f"non-regular entry (reparse/junction) in package: {path}")


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


root = Path(sys.argv[1])
home = Path(sys.argv[2])
config = json.loads(Path(sys.argv[3]).read_text())
if not home.is_absolute():
    fail("HOME must be absolute")
apps = sorted(path for path in root.glob("*.app") if path.is_dir())
if len(apps) != 1:
    fail("exactly one macOS .app package is required; run ada-package.sh --target macos first")
app = apps[0]
config_id = config.get("id")
config_version = config.get("version")
if not config_id:
    fail("views/nsh.json does not declare an id")
contents = app / "Contents"
plist_path = contents / "Info.plist"
if not plist_path.is_file():
    fail(f"missing {plist_path}")
try:
    plist = plistlib.loads(plist_path.read_bytes())
except Exception as error:
    fail(f"invalid Info.plist: {error}")
if plist.get("CFBundleIdentifier") != config_id:
    fail(f"unexpected CFBundleIdentifier: {plist.get('CFBundleIdentifier')}")
if config_version and plist.get("CFBundleShortVersionString") not in (None, config_version):
    fail(f"unexpected version in Info.plist: {plist.get('CFBundleShortVersionString')}")
executable_name = plist.get("CFBundleExecutable")
if not executable_name:
    fail("Info.plist does not declare CFBundleExecutable")
executable = contents / "MacOS" / executable_name
if not executable.is_file() or not os.access(executable, os.X_OK):
    fail(f"missing or not executable: {executable}")
render = contents / "MacOS" / "ada-render"
if not render.is_file() or not os.access(render, os.X_OK):
    fail(f"missing or not executable helper: {render}")
metadata_path = contents / "Resources" / "nsh" / "app.json"
if not metadata_path.is_file():
    fail(f"missing {metadata_path}")
metadata = json.loads(metadata_path.read_text())
if metadata.get("id") != config_id:
    fail(f"unexpected id in package: {metadata.get('id')}")
icon = contents / "Resources" / "AppIcon.icns"
if not icon.is_file() or icon.stat().st_size == 0:
    fail(f"missing package icon: {icon}")


def verify_signature(path):
    verify = subprocess.run(
        ["codesign", "--verify", "--deep", "--strict", str(path)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    if verify.returncode != 0:
        fail(f"invalid .app signature ({path}): {verify.stderr.strip()}")


if app.is_symlink():
    fail(f"non-regular entry (symbolic link) in package: {app}")
reject_links(app)
verify_signature(app)
destination = home / "Applications" / app.name
destination.parent.mkdir(parents=True, exist_ok=True)
staging_root = Path(tempfile.mkdtemp(prefix=f".{destination.name}.new.", dir=destination.parent))
staging_app = staging_root / destination.name
backup_root = None
backup_app = None
try:
    shutil.copytree(app, staging_app, symlinks=False)
    if destination.exists() or destination.is_symlink():
        backup_root = Path(tempfile.mkdtemp(prefix=f".{destination.name}.old.", dir=destination.parent))
        backup_app = backup_root / destination.name
        destination.rename(backup_app)
    staging_app.rename(destination)
except BaseException:
    if backup_app is not None and backup_app.exists() and not destination.exists() and not destination.is_symlink():
        backup_app.rename(destination)
    if staging_root.exists():
        shutil.rmtree(staging_root)
    if backup_root is not None and backup_root.exists():
        shutil.rmtree(backup_root)
    raise
else:
    if staging_root.exists():
        shutil.rmtree(staging_root)
    if backup_root is not None and backup_root.exists():
        shutil.rmtree(backup_root)
verify_signature(destination)
for name in (executable_name, "ada-render", "ada-game"):
    packaged_file = contents / "MacOS" / name
    installed_file = destination / "Contents" / "MacOS" / name
    if not packaged_file.is_file():
        fail(f"missing {packaged_file} in macOS package")
    if not installed_file.is_file():
        fail(f"missing installed copy {installed_file}")
    expected_hash = sha256(packaged_file)
    installed_hash = sha256(installed_file)
    if expected_hash != installed_hash:
        fail(
            f"sha256 of {name} does not match: packaged {expected_hash} ({packaged_file}) "
            f"!= installed {installed_hash} ({installed_file})"
        )
    print(f"ada-install: sha256 {name} {installed_hash} (package = installed)")
print(f"ada-install: installed at {destination}")
print(f"ada-install: executable {destination / 'Contents' / 'MacOS' / executable_name}")
PY
    ;;
  windows)
    # The PE architecture must match the host and be pinned for windows/<arch>.
    ada_pin_lookup "$label" "$next_dir/patches/nsh.sha256" windows "$host_arch"
    local_appdata=${LOCALAPPDATA:-}
    if [ -z "$local_appdata" ]; then
      if [ "$host_os" = windows ]; then
        [ -n "${HOME:-}" ] || fail 'LOCALAPPDATA required to install the Windows package (empty and HOME undefined for fallback)'
        local_appdata="$HOME/AppData/Local"
      else
        fail 'LOCALAPPDATA required to install the Windows package'
      fi
    fi
    # Same PE/XML parser as ada-package.sh (standard library only). If ada-install.sh
    # is copied outside the repo it must carry the scripts/ directory (ada-env.sh, ada_pe_manifest.py).
    manifest_helper="$next_dir/scripts/ada_pe_manifest.py"
    [ -r "$manifest_helper" ] || fail "missing shared PE manifest helper $manifest_helper"
    manifest_helper_arg=$manifest_helper
    package_dir=$next_dir/.runtime/package
    config_file=$next_dir/views/nsh.json
    if [ "$host_os" = windows ] && command -v cygpath >/dev/null 2>&1; then
      package_dir=$(cygpath -w "$package_dir")
      config_file=$(cygpath -w "$config_file")
      manifest_helper_arg=$(cygpath -w "$manifest_helper")
      case $local_appdata in
        /*) local_appdata=$(cygpath -w "$local_appdata") ;;
      esac
    fi
    "$python_bin" - "$package_dir" "$local_appdata" "$config_file" "$host_arch" "$manifest_helper_arg" <<'PY' || exit 1
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile
import zipfile


def fail(message):
    sys.exit(f"ada-install: {message}")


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


manifest_helper = load_manifest_helper(sys.argv[5])


def checked_manifest(data, label, role):
    try:
        manifest_helper.check_manifest_bytes(data, label, role)
    except ValueError as error:
        fail(str(error))


def reject_links(root):
    for current, dirnames, filenames in os.walk(root, followlinks=False):
        for entry in list(dirnames) + list(filenames):
            path = Path(current) / entry
            info = path.lstat()
            if stat.S_ISLNK(info.st_mode):
                fail(f"non-regular entry (symbolic link) in package: {path}")
            if getattr(info, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0):
                fail(f"non-regular entry (reparse/junction) in package: {path}")


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def sha256_stream(stream):
    digest = hashlib.sha256()
    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
        digest.update(chunk)
    return digest.hexdigest()


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


root = normalize_path("package directory", sys.argv[1])
local_appdata = normalize_path("LOCALAPPDATA", sys.argv[2])
config = json.loads(normalize_path("views/nsh.json", sys.argv[3]).read_text())
host_arch = sys.argv[4]
name = config.get("name")
config_id = config.get("id")
if not name or not config_id:
    fail("views/nsh.json does not declare name or id")


def file_stem(value):
    stem = "".join(
        ch for ch in value
        if ord(ch) >= 32 and ch not in '<>:"/\\|?*'
    )
    stem = stem.lstrip().rstrip(". ")
    return stem or "App"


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
        fail(f"PE architecture of {path} does not match host {host_arch}: detected {arch}")


package = root / name
if not package.is_dir():
    fail(f"missing package directory: {package}; run ada-package.sh --target windows first")
executable = package / f"{file_stem(name)}.exe"
game = package / "ada-game.exe"
render_helper = package / "ada-render.exe"
for packaged_exe in (executable, game, render_helper):
    pe_arch(packaged_exe)
checked_manifest(executable.read_bytes(), str(executable), "runner")
checked_manifest(game.read_bytes(), str(game), "helper")
checked_manifest(render_helper.read_bytes(), str(render_helper), "helper")
metadata_path = package / "nsh" / "app.json"
if not metadata_path.is_file():
    fail(f"missing {metadata_path}")
metadata = json.loads(metadata_path.read_text())
if metadata.get("id") != config_id:
    fail(f"unexpected id in package: {metadata.get('id')}")
icon = package / "nsh" / "icon.ico"
if not icon.is_file() or icon.stat().st_size == 0:
    fail(f"missing package icon: {icon}")
archive = root / f"{name}.zip"
if not archive.is_file() or archive.stat().st_size == 0:
    fail(f"missing archive {archive}")
if package.is_symlink():
    fail(f"non-regular entry (symbolic link) in package: {package}")
reject_links(package)
package_files = sorted(
    path.relative_to(package).as_posix()
    for path in package.rglob("*")
    if path.is_file()
)
if not package_files:
    fail(f"the Windows package is empty: {package}")
package_hashes = {
    rel: sha256(package / rel)
    for rel in package_files
}
expected_entries = {f"{name}/{rel}" for rel in package_files}
with zipfile.ZipFile(archive) as zipped:
    names = set(zipped.namelist())
    missing = sorted(expected_entries - names)
    if missing:
        fail(f"missing in {archive}: {', '.join(missing)}")
    unexpected = sorted(names - expected_entries)
    if unexpected:
        fail(f"unexpected entries in {archive}: {', '.join(unexpected)}")
    for rel in package_files:
        entry = f"{name}/{rel}"
        zipped_bytes = zipped.read(entry)
        packaged_file = package / rel
        if len(zipped_bytes) != packaged_file.stat().st_size:
            fail(
                f"size of {entry} in {archive} does not match: "
                f"{len(zipped_bytes)} != {packaged_file.stat().st_size} ({packaged_file})"
            )
        zipped_hash = sha256_bytes(zipped_bytes)
        if zipped_hash != package_hashes[rel]:
            fail(
                f"sha256 of {entry} in {archive} does not match: "
                f"{zipped_hash} != {package_hashes[rel]} ({packaged_file})"
            )
        if rel == executable.relative_to(package).as_posix():
            checked_manifest(zipped_bytes, f"{entry} in {archive}", "runner")
        elif rel in ("ada-game.exe", "ada-render.exe"):
            checked_manifest(zipped_bytes, f"{entry} in {archive}", "helper")
print(
    f"ada-install: package and {archive.name} verified (presence, size, sha256 and "
    "requireAdministrator manifest in ADA.exe; helpers without elevation)"
)
destination = local_appdata / "Programs" / file_stem(name)
destination.parent.mkdir(parents=True, exist_ok=True)
staging_root = Path(tempfile.mkdtemp(prefix=f".{destination.name}.new.", dir=destination.parent))
staging_package = staging_root / destination.name
backup_root = None
backup_app = None
try:
    shutil.copytree(package, staging_package, symlinks=False)
    if destination.exists() or destination.is_symlink():
        backup_root = Path(tempfile.mkdtemp(prefix=f".{destination.name}.old.", dir=destination.parent))
        backup_app = backup_root / destination.name
        destination.rename(backup_app)
    staging_package.rename(destination)
except BaseException:
    if backup_app is not None and backup_app.exists() and not destination.exists() and not destination.is_symlink():
        backup_app.rename(destination)
    if staging_root.exists():
        shutil.rmtree(staging_root)
    if backup_root is not None and backup_root.exists():
        shutil.rmtree(backup_root)
    raise
else:
    if staging_root.exists():
        shutil.rmtree(staging_root)
    if backup_root is not None and backup_root.exists():
        shutil.rmtree(backup_root)

reject_links(destination)
installed_files = sorted(
    path.relative_to(destination).as_posix()
    for path in destination.rglob("*")
    if path.is_file() or path.is_symlink()
)
if installed_files != package_files:
    missing = sorted(set(package_files) - set(installed_files))
    unexpected = sorted(set(installed_files) - set(package_files))
    fail(
        "installed structure differs from the Windows package: "
        f"missing {missing or 'none'}, unexpected {unexpected or 'none'}"
    )
for rel in package_files:
    packaged_file = package / rel
    installed_file = destination / rel
    if installed_file.is_symlink() or not installed_file.is_file():
        fail(f"missing or non-regular installed copy {installed_file}")
    packaged_size = packaged_file.stat().st_size
    installed_size = installed_file.stat().st_size
    if packaged_size != installed_size:
        fail(
            f"size of {rel} does not match: packaged {packaged_size} ({packaged_file}) "
            f"!= installed {installed_size} ({installed_file})"
        )
    expected_hash = package_hashes[rel]
    installed_hash = sha256(installed_file)
    if expected_hash != installed_hash:
        fail(
            f"sha256 of {rel} does not match: packaged {expected_hash} ({packaged_file}) "
            f"!= installed {installed_hash} ({installed_file})"
        )
    if rel == executable.relative_to(package).as_posix():
        checked_manifest(installed_file.read_bytes(), str(installed_file), "runner")
    elif rel in ("ada-game.exe", "ada-render.exe"):
        checked_manifest(installed_file.read_bytes(), str(installed_file), "helper")
    if rel in (
        executable.relative_to(package).as_posix(),
        "ada-game.exe",
        "ada-render.exe",
    ):
        print(f"ada-install: sha256 {rel} {installed_hash} (package = installed)")
print(
    f"ada-install: requireAdministrator manifest verified in "
    f"{destination / executable.name}; helpers without elevation"
)
print(f"ada-install: installed at {destination}")
print(f"ada-install: executable {destination / executable.name}")
print(f"ada-install: distribution archive {archive}")
PY
    ;;
  web|android|ios)
    fail "target $target not available: ADA only installs native hosts linux|macos|windows"
    ;;
  *) fail "unknown target: $target (linux|macos|windows)" ;;
esac
