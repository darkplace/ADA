#!/usr/bin/env python3
"""Build Linux release artifacts (.deb, .rpm, AppImage) from a finished NSH package tree.

Input: the directory produced by `nsh package views --target linux` plus the helpers and
licenses added by scripts/ada-package.sh. Metadata comes from nsh/app.json.

Outputs in --out:
  ada_<version>_<deb_arch>.deb          Debian/Ubuntu package with declared runtime dependencies
  ada-<version>-1.<rpm_arch>.rpm        RPM package with the same payload and dependencies
  ada-<version>-1-<pac_arch>.pkg.tar.zst
                                        Arch package (PKGINFO + gzip MTREE + root-owned tar)
  ADA-<version>-<appimage_arch>.AppImage
                                        Self-contained AppDir: bundled GTK4/GTK3, WebKitGTK 6.0
                                        and 4.1, GLib/GIO, fonts, MIME data, WebKit helpers,
                                        bubblewrap, xdg-dbus-proxy, ffmpeg and glibc/loader
  ADA-<version>-linux-<x86_64|aarch64>.tar.gz
                                        NSH updater archive with the single top-level ADA/ tree
                                        from ADA.tar.gz, validated for executable ADA, nsh/app.json
                                        (id dev.ada.views) and nsh/assets/nsh-updater.json

The .deb is assembled with Python (ar + tar) and needs no dpkg on the build host.
The .rpm uses rpmbuild when present on PATH, otherwise a controlled Docker container (default
image fedora:42, override ADA_RPM_DOCKER_IMAGE) without sudo. The Arch package uses host
bsdtar and zstd (PKGINFO, gzip-compressed .MTREE, root-owned tar compressed with zstd). The AppImage uses appimagetool
(from NSH_APPIMAGETOOL, PATH or ~/.cache/ada/tools, downloaded if missing) and patchelf (from
ADA_PATCHELF, PATH or ~/.cache/ada/tools, downloaded if missing). Tools and downloaded
bootstrappers live outside the repository and are never committed.

The AppImage patches the built libruntime so it runs from its runtime mount path:
- ADA and the WebKit helpers get a relative PT_INTERP (`lib/ld-linux-*.so.*`) plus an
  $ORIGIN RPATH; AppRun changes to the AppDir before executing them, so the kernel loads the
  bundled glibc loader while /proc/self/exe and the WebKit process name stay correct.
- The WebKit libraries have their hardcoded helper/injected-bundle directories rewritten to
  cwd-relative paths of the same byte length, and their hardcoded /usr/bin/bwrap and
  /usr/bin/xdg-dbus-proxy paths rewritten to length-preserving cwd-relative AppImage wrapper
  paths (bin//////bwrap and bin//////xdg-dbus-proxy); their helpers/processes live in the AppDir.
- Helper programs spawned with arbitrary working directories (ada-render, ada-game, ffmpeg,
  bwrap, xdg-dbus-proxy) are small shell wrappers that exec the bundled loader explicitly.
- The bundled bin/bwrap wrapper is WebKit-aware: only a WebKit sandbox invocation (bwrap --args FD
  before the option separator -- and a patched WebKit helper or xdg-dbus-proxy command after it)
  is rewritten. The NUL-separated sandbox options read from FD have the relative WebKit helper
  bind destination rewritten to /run/ada-app; the CLI gets --ro-bind "$APPDIR" /run/ada-app and
  --chdir /run/ada-app before the separator (replacing any CLI --chdir pair); and the proxy
  command is rewritten to the bundled loader plus bundled xdg-dbus-proxy.bin. Non-WebKit
  invocations (ADA's exec sandbox) execute the bundled bubblewrap with their original arguments
  unchanged.
"""
import argparse
import gzip
import hashlib
import io
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path

APP_ID = "dev.ada.views"
UPDATER_ASSET = "nsh/assets/nsh-updater.json"
PKG_DIR = f"usr/lib/{APP_ID}"

DEB_DEPENDS = [
    "libc6 (>= 2.39)",
    "libgtk-4-1 (>= 4.14)",
    "libwebkitgtk-6.0-4",
    "libgtk-3-0t64 | libgtk-3-0",
    "libwebkit2gtk-4.1-0",
    "libsoup-3.0-0",
    "libgraphene-1.0-0",
    "libharfbuzz0b",
    "libfontconfig1",
    "libpango-1.0-0",
    "libcairo2",
    "libglib2.0-0t64 | libglib2.0-0",
    "libdbus-1-3",
    "bubblewrap",
    "ffmpeg",
]

RPM_REQUIRES = [
    "glibc >= 2.39",
    "gtk4 >= 4.14",
    "gtk3",
    "webkit2gtk4.1",
    "webkitgtk6.0",
    "libsoup3",
    "graphene",
    "harfbuzz",
    "fontconfig",
    "pango",
    "cairo",
    "glib2",
    "dbus-libs",
    "bubblewrap",
    "(ffmpeg or ffmpeg-free)",
]

ARCH_DEPENDS = [
    "glibc>=2.39",
    "gtk4>=4.14",
    "gtk3",
    "webkit2gtk-4.1",
    "webkitgtk-6.0",
    "libsoup3",
    "graphene",
    "harfbuzz",
    "fontconfig",
    "pango",
    "cairo",
    "glib2",
    "dbus",
    "bubblewrap",
    "ffmpeg",
]

PATCHELF_VERSION = "0.18.0"
PATCHELF_SHA256 = {
    "x86_64": "ce84f2447fb7a8679e58bc54a20dc2b01b37b5802e12c57eece772a6f14bf3f0",
}
APPIMAGETOOL_URL = {
    "x86_64": "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-x86_64.AppImage",
    "aarch64": "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-aarch64.AppImage",
}


def fail(message):
    raise SystemExit(f"ada-linux-artifacts: {message}")


def run(command, **kwargs):
    kwargs.setdefault("check", True)
    return subprocess.run(command, **kwargs)


def to_arch(host_arch):
    if host_arch == "x86_64":
        return "x86_64", "amd64", "x86_64", "ld-linux-x86-64.so.2"
    if host_arch == "arm64":
        return "aarch64", "arm64", "aarch64", "ld-linux-aarch64.so.1"
    fail(f"unsupported architecture: {host_arch}")


def png_size(path):
    data = path.read_bytes()[:24]
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        fail(f"invalid PNG icon: {path}")
    return struct.unpack(">II", data[16:24])


def package_meta(package):
    metadata_path = package / "nsh" / "app.json"
    if not metadata_path.is_file():
        fail(f"missing {metadata_path}")
    metadata = json.loads(metadata_path.read_text())
    name = metadata.get("name")
    app_id = metadata.get("id")
    version = metadata.get("version")
    if name != "ADA" or app_id != APP_ID:
        fail(f"unexpected package metadata in {metadata_path}: name={name!r} id={app_id!r}")
    if not version or not re.fullmatch(r"[0-9][A-Za-z0-9._+~]*", version):
        fail(f"unsupported package version for deb/rpm: {version!r}")
    for required in ("ADA", "ada-render", "ada-game", f"{app_id}.desktop", f"{app_id}.png", f"{app_id}.metainfo.xml"):
        if not (package / required).is_file():
            fail(f"missing {package / required}; finish the package tree first")
    return name, app_id, version


def update_arch(host_arch):
    if host_arch == "x86_64":
        return "x86_64"
    if host_arch == "arm64":
        return "aarch64"
    fail(f"unsupported architecture for update archives: {host_arch}")


def validate_updater_asset(updater, label):
    if not updater.is_file() or updater.stat().st_size == 0:
        fail(
            f"missing {label} {updater}: configure "
            '"updater": {"github": "darkplace/ADA"} in views/nsh.json so NSH bundles '
            "nsh/assets/nsh-updater.json"
        )
    try:
        data = json.loads(updater.read_text())
    except Exception as error:
        fail(f"invalid {label} {updater}: {error}")
    if not isinstance(data, dict):
        fail(f"invalid {label} {updater}: expected a JSON object")
    return data


def validate_update_tree(package, app_id):
    metadata_path = package / "nsh" / "app.json"
    if not metadata_path.is_file():
        fail(f"missing {metadata_path}")
    metadata = json.loads(metadata_path.read_text())
    if app_id != APP_ID or metadata.get("id") != APP_ID:
        fail(f"unexpected id in {metadata_path}: {metadata.get('id')!r} (expected {APP_ID})")
    if metadata.get("name") != "ADA":
        fail(f"unexpected name in {metadata_path}: {metadata.get('name')!r}")
    runner = package / "ADA"
    if not runner.is_file() or not os.access(runner, os.X_OK):
        fail(f"package runner is missing or not executable: {runner}")
    validate_updater_asset(package / UPDATER_ASSET, "updater config asset")


def validate_update_tar(archive, name, version, app_id):
    try:
        with tarfile.open(archive, "r:gz") as tar:
            names = {}
            top_levels = set()
            for member in tar.getmembers():
                entry = member.name
                if entry.startswith("/") or ".." in Path(entry).parts:
                    fail(f"unsafe path in update archive {archive}: {entry}")
                while entry.startswith("./"):
                    entry = entry[2:]
                if not entry or entry == ".":
                    continue
                top_levels.add(entry.split("/", 1)[0])
                names[entry] = member
            if top_levels != {name}:
                fail(
                    f"update archive {archive} must have a single top-level directory {name}/ "
                    f"(found: {', '.join(sorted(top_levels)) or 'nothing'})"
                )
            runner_entry = f"{name}/ADA"
            runner = names.get(runner_entry)
            if runner is None or not runner.isfile():
                fail(f"missing {runner_entry} in update archive {archive}")
            if not runner.mode & 0o111:
                fail(
                    f"{runner_entry} is not executable in update archive {archive} "
                    f"(mode {runner.mode:o})"
                )
            metadata_entry = f"{name}/nsh/app.json"
            if metadata_entry not in names or not names[metadata_entry].isfile():
                fail(f"missing {metadata_entry} in update archive {archive}")
            try:
                metadata = json.loads(
                    tar.extractfile(names[metadata_entry]).read().decode("utf-8")
                )
            except Exception as error:
                fail(f"invalid {metadata_entry} in update archive {archive}: {error}")
            if app_id != APP_ID or metadata.get("id") != APP_ID:
                fail(
                    f"unexpected id in {metadata_entry} of {archive}: "
                    f"{metadata.get('id')!r} (expected {APP_ID})"
                )
            if metadata.get("version") not in (None, version):
                fail(
                    f"unexpected version in {metadata_entry} of {archive}: "
                    f"{metadata.get('version')!r} (expected {version})"
                )
            updater_entry = f"{name}/{UPDATER_ASSET}"
            if updater_entry not in names or not names[updater_entry].isfile():
                fail(
                    f"missing {updater_entry} in update archive {archive}: configure "
                    '"updater": {"github": "darkplace/ADA"} in views/nsh.json so NSH bundles '
                    "nsh/assets/nsh-updater.json"
                )
            updater_data = tar.extractfile(names[updater_entry]).read()
            if not updater_data:
                fail(f"{updater_entry} is empty in update archive {archive}")
            try:
                updater = json.loads(updater_data.decode("utf-8"))
            except Exception as error:
                fail(f"invalid {updater_entry} in update archive {archive}: {error}")
            if not isinstance(updater, dict):
                fail(f"invalid {updater_entry} in update archive {archive}: expected a JSON object")
    except tarfile.TarError as error:
        fail(f"invalid tar.gz update archive {archive}: {error}")


def build_update_archive(package, out, name, version, arch_host, app_id):
    validate_update_tree(package, app_id)
    arch = update_arch(arch_host)
    archive = out / f"{name}-{version}-linux-{arch}.tar.gz"
    base_archive = out / f"{name}.tar.gz"
    if base_archive.is_file() and base_archive.stat().st_size > 0:
        shutil.copyfile(base_archive, archive)
    else:
        with tarfile.open(archive, "w:gz", format=tarfile.GNU_FORMAT, compresslevel=9) as tar:
            tar.add(package, arcname=name, recursive=False)
            for path in sorted(package.rglob("*")):
                arcname = f"{name}/{path.relative_to(package).as_posix()}"
                tar.add(path, arcname=arcname, recursive=False)
    os.chmod(archive, 0o644)
    validate_update_tar(archive, name, version, app_id)
    return archive


def walk_package(package, app_id):
    """Returns payload entries: rel -> (kind, mode, source|bytes, target)."""
    files = {}
    for path in sorted(package.rglob("*")):
        if path.is_dir():
            continue
        if path.is_symlink() or not path.is_file():
            fail(f"non-regular entry in package: {path}")
        rel = path.relative_to(package).as_posix()
        mode = 0o755 if os.access(path, os.X_OK) else 0o644
        files[rel] = ("file", mode, path, None)
    entries = {}
    for rel, entry in files.items():
        entries[f"{PKG_DIR}/{rel}"] = entry
        if rel == f"{app_id}.desktop":
            entries[f"usr/share/applications/{rel}"] = entry
        elif rel == f"{app_id}.png":
            width, height = png_size(entry[2])
            entries[f"usr/share/icons/hicolor/{width}x{height}/apps/{rel}"] = entry
        elif rel == f"{app_id}.metainfo.xml":
            entries[f"usr/share/metainfo/{rel}"] = entry
        elif rel.startswith("licenses/"):
            entries[f"usr/share/doc/ada/{rel}"] = entry
            if rel == "licenses/LICENSE":
                entries["usr/share/doc/ada/copyright"] = entry
    for name in ("ADA", "ada-render", "ada-game"):
        entries[f"usr/bin/{name}"] = ("symlink", 0o777, None, f"/{PKG_DIR}/{name}")
    return entries


def materialize(entries, root):
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True)
    os.chmod(root, 0o755)
    dirs = set()
    for rel, (kind, mode, source, target) in entries.items():
        parts = rel.split("/")
        for index in range(1, len(parts)):
            dirs.add("/".join(parts[:index]))
    for rel in sorted(dirs):
        path = root / rel
        path.mkdir(parents=True, exist_ok=True)
        os.chmod(path, 0o755)
    for rel, (kind, mode, source, target) in sorted(entries.items()):
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        if kind == "symlink":
            if path.exists() or path.is_symlink():
                path.unlink()
            path.symlink_to(target)
        else:
            shutil.copy2(source, path, follow_symlinks=True)
            os.chmod(path, mode)


def md5sums(root):
    lines = []
    for path in sorted(root.rglob("*")):
        if path.is_symlink() or not path.is_file():
            continue
        digest = hashlib.md5(path.read_bytes(), usedforsecurity=False).hexdigest()
        lines.append(f"{digest}  {path.relative_to(root).as_posix()}")
    return "\n".join(lines) + "\n"


def tar_gz_bytes(entries, root, prefix_dirs=True):
    buffer = io.BytesIO()
    timestamp = int(os.environ.get("SOURCE_DATE_EPOCH", "0") or "0") or int(time.time())
    with tarfile.open(fileobj=buffer, mode="w:gz", format=tarfile.GNU_FORMAT, compresslevel=9) as archive:
        def add_dir(rel):
            info = tarfile.TarInfo(rel)
            info.type = tarfile.DIRTYPE
            info.mode = 0o755
            info.uid = info.gid = 0
            info.uname = info.gname = "root"
            info.mtime = timestamp
            archive.addfile(info)
        if prefix_dirs:
            add_dir("./")
        directories = set()
        for rel in entries:
            parts = rel.split("/")
            for index in range(1, len(parts)):
                directories.add("/".join(parts[:index]))
        for rel in sorted(directories):
            add_dir(f"./{rel}/")
        for rel, (kind, mode, source, target) in sorted(entries.items()):
            full = root / rel
            if kind == "symlink":
                info = tarfile.TarInfo(f"./{rel}")
                info.type = tarfile.SYMTYPE
                info.linkname = target
                info.mode = 0o777
                info.uid = info.gid = 0
                info.uname = info.gname = "root"
                info.mtime = timestamp
                archive.addfile(info)
            else:
                data = full.read_bytes()
                info = tarfile.TarInfo(f"./{rel}")
                info.type = tarfile.REGTYPE
                info.mode = mode
                info.size = len(data)
                info.uid = info.gid = 0
                info.uname = info.gname = "root"
                info.mtime = timestamp
                archive.addfile(info, io.BytesIO(data))
    return buffer.getvalue()


def ar_member(name, data, mode="100644"):
    now = int(time.time())
    header = (
        f"{name:<16}{now:<12}{0:<6}{0:<6}{mode:<8}{len(data):<10}`\n"
    ).encode("ascii")
    if len(header) != 60:
        fail("internal error: bad ar header length")
    payload = data if len(data) % 2 == 0 else data + b"\n"
    return header + payload


def build_deb(root, entries, out, app_id, version, arch_host):
    _, deb_arch, _, _ = to_arch(arch_host)
    installed_bytes = sum(
        (root / rel).stat().st_size for rel, entry in entries.items() if entry[0] == "file"
    )
    installed_kb = (installed_bytes + 1023) // 1024
    control = "\n".join([
        "Package: ada",
        f"Version: {version}",
        f"Architecture: {deb_arch}",
        "Maintainer: ADA <ada@dev.ada.views>",
        f"Installed-Size: {installed_kb}",
        f"Depends: {', '.join(DEB_DEPENDS)}",
        "Section: utils",
        "Priority: optional",
        "Description: ADA desktop application",
        " ADA is a local-first desktop workbench with native helpers ada-render and ada-game.",
        " This package declares GTK 4, GTK 3, WebKitGTK 6.0, WebKitGTK 4.1, bubblewrap and FFmpeg",
        " so installing it on Debian/Ubuntu resolves every runtime prerequisite automatically.",
        "",
    ]).encode("utf-8")
    control_entries = {
        "control": ("file", 0o644, None, None),
        "md5sums": ("file", 0o644, None, None),
    }
    control_root = Path(tempfile.mkdtemp(prefix="ada-deb-control-"))
    try:
        (control_root / "control").write_bytes(control)
        (control_root / "md5sums").write_bytes(md5sums(root).encode())
        control_tar = tar_gz_bytes(control_entries, control_root, prefix_dirs=False)
    finally:
        shutil.rmtree(control_root, ignore_errors=True)
    data_tar = tar_gz_bytes(entries, root, prefix_dirs=True)
    deb = out / f"ada_{version}_{deb_arch}.deb"
    with deb.open("wb") as handle:
        handle.write(b"!<arch>\n")
        handle.write(ar_member("debian-binary", b"2.0\n"))
        handle.write(ar_member("control.tar.gz", control_tar))
        handle.write(ar_member("data.tar.gz", data_tar))
    os.chmod(deb, 0o644)
    validate_deb(deb)
    return deb


def validate_deb(deb):
    data = deb.read_bytes()
    if not data.startswith(b"!<arch>\n"):
        fail(f"not an ar archive: {deb}")
    pos = 8
    members = []
    while pos + 60 <= len(data):
        header = data[pos:pos + 60]
        if header[58:60] != b"`\n":
            fail(f"malformed ar header in {deb}")
        name = header[:16].decode("ascii").strip().rstrip("/")
        size = int(header[48:58].decode("ascii").strip())
        payload = data[pos + 60:pos + 60 + size]
        if len(payload) != size:
            fail(f"truncated ar member {name} in {deb}")
        members.append((name, payload))
        pos += 60 + size + (size % 2)
    names = [name for name, _ in members]
    if names != ["debian-binary", "control.tar.gz", "data.tar.gz"]:
        fail(f"unexpected ar members in {deb}: {names}")
    with tarfile.open(fileobj=io.BytesIO(members[2][1]), mode="r:gz") as archive:
        archive_names = set(archive.getnames())
    for required in (
        f"./{PKG_DIR}/ADA",
        f"./{PKG_DIR}/ada-render",
        f"./{PKG_DIR}/ada-game",
        "./usr/bin/ADA",
        "./usr/share/applications/dev.ada.views.desktop",
        "./usr/share/metainfo/dev.ada.views.metainfo.xml",
    ):
        if required not in archive_names:
            fail(f"missing {required} in {deb}")


def find_webkit_dirs():
    dirs = {}
    for component in ("webkit2gtk-4.1", "webkitgtk-6.0"):
        candidates = []
        prefix = ""
        try:
            prefix = subprocess.run(
                ["pkg-config", "--variable=prefix", component],
                capture_output=True, text=True, check=False,
            ).stdout.strip()
        except FileNotFoundError:
            pass
        if prefix:
            candidates.extend([Path(prefix) / "lib" / component, Path(prefix) / "lib64" / component])
        candidates.extend([
            Path("/usr/lib") / component,
            Path("/usr/lib64") / component,
            Path("/usr/lib/x86_64-linux-gnu") / component,
            Path("/usr/lib/aarch64-linux-gnu") / component,
        ])
        for candidate in candidates:
            if (candidate / "WebKitWebProcess").is_file():
                dirs[component] = candidate
                break
        else:
            fail(f"cannot find the {component} helper directory (WebKitWebProcess); install the WebKitGTK runtime for this host")
    return dirs


def ldd_paths(binary):
    result = subprocess.run(["ldd", str(binary)], capture_output=True, text=True)
    if result.returncode != 0:
        fail(f"ldd failed for {binary}: {result.stderr.strip()}")
    paths = []
    for line in result.stdout.splitlines():
        line = line.strip()
        if "=>" in line:
            rest = line.split("=>", 1)[1].strip()
            if rest.startswith("not found"):
                fail(f"missing shared library for {binary}: {line}")
            path = rest.split(" (")[0].strip()
            if path:
                paths.append(path)
        elif line.startswith("/"):
            paths.append(line.split(" (")[0].strip())
    return paths


def ensure_tools(tools_dir, host_arch, loader):
    tools_dir.mkdir(parents=True, exist_ok=True)
    appimage_arch = "x86_64" if host_arch == "x86_64" else "aarch64"

    # appimagetool
    appimagetool = os.environ.get("NSH_APPIMAGETOOL") or shutil.which("appimagetool")
    if appimagetool:
        if not Path(appimagetool).is_file():
            fail(f"NSH_APPIMAGETOOL is not a file: {appimagetool}")
    else:
        cached = tools_dir / f"appimagetool-{appimage_arch}.AppImage"
        if not cached.is_file() or cached.stat().st_size == 0:
            url = APPIMAGETOOL_URL.get(appimage_arch)
            if not url:
                fail(f"no appimagetool URL for {appimage_arch}; set NSH_APPIMAGETOOL")
            print(f"ada-linux-artifacts: downloading {url}", flush=True)
            download(url, cached)
        os.chmod(cached, 0o755)
        appimagetool = str(cached)

    # patchelf
    patchelf = os.environ.get("ADA_PATCHELF") or shutil.which("patchelf")
    if not patchelf:
        for candidate in (tools_dir / "patchelf", tools_dir / "patchelf" / "bin" / "patchelf"):
            if candidate.is_file():
                patchelf = str(candidate)
                break
    if not patchelf:
        machine = "x86_64" if host_arch == "x86_64" else "aarch64"
        url = f"https://github.com/NixOS/patchelf/releases/download/{PATCHELF_VERSION}/patchelf-{PATCHELF_VERSION}-{machine}.tar.gz"
        if machine not in PATCHELF_SHA256:
            fail(f"patchelf is not installed and no pinned checksum exists for {machine}; set ADA_PATCHELF")
        archive = tools_dir / f"patchelf-{PATCHELF_VERSION}-{machine}.tar.gz"
        if not archive.is_file() or checksum(archive) != PATCHELF_SHA256[machine]:
            print(f"ada-linux-artifacts: downloading {url}", flush=True)
            download(url, archive)
            if checksum(archive) != PATCHELF_SHA256[machine]:
                archive.unlink(missing_ok=True)
                fail(f"patchelf download checksum mismatch: {url}")
        extract_dir = tools_dir / "patchelf"
        if extract_dir.exists():
            shutil.rmtree(extract_dir)
        extract_dir.mkdir(parents=True)
        with tarfile.open(archive, "r:gz") as archive_file:
            for member in archive_file.getmembers():
                if member.name.startswith("/") or ".." in Path(member.name).parts:
                    fail(f"unsafe path in patchelf archive: {member.name}")
            archive_file.extractall(extract_dir)
        candidate = extract_dir / "bin" / "patchelf"
        if not candidate.is_file():
            fail(f"patchelf archive did not contain bin/patchelf: {archive}")
        os.chmod(candidate, 0o755)
        patchelf = str(candidate)
    if not os.access(patchelf, os.X_OK):
        fail(f"patchelf is not executable: {patchelf}")
    return str(appimagetool), patchelf


def checksum(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def download(url, destination):
    request = urllib.request.Request(url, headers={"User-Agent": "ada-package"})
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            data = response.read()
    except Exception as error:
        fail(f"could not download {url}: {error}")
    if not data:
        fail(f"empty download from {url}")
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_bytes(data)


WEBKIT_LIBRARY_SONAMES = {
    "webkitgtk-6.0": "libwebkitgtk-6.0.so.4",
    "webkit2gtk-4.1": "libwebkit2gtk-4.1.so.0",
}

# WebKit hardcodes these host sandbox tool paths; redirect them to the AppImage bin/ wrappers.
WEBKIT_SANDBOX_TOOLS = {
    b"/usr/bin/bwrap": "bin/bwrap",
    b"/usr/bin/xdg-dbus-proxy": "bin/xdg-dbus-proxy",
}

SANDBOX_DISABLE_VARS = ("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS",)


def padded_relative_path(relative, length, original):
    """Return a cwd-relative path padded with redundant / to match the original byte length."""
    if len(relative) > length:
        fail(f"internal error: relative path {relative!r} is longer than {original!r}")
    head, _, tail = relative.partition("/")
    if not tail:
        fail(f"internal error: relative path has no directory component: {relative!r}")
    padded = head + "/" * (1 + length - len(relative)) + tail
    return padded.encode()


def patch_webkit_library(path, webkit_name):
    old_base = f"/usr/lib/{webkit_name}".encode()
    old_injected = f"/usr/lib/{webkit_name}/injected-bundle/".encode()
    replacements = [
        (old_injected, old_injected.lstrip(b"/") + b"/"),
        (old_base, old_base.lstrip(b"/") + b"/"),
    ]
    for old_path, relative in WEBKIT_SANDBOX_TOOLS.items():
        replacements.append((old_path, padded_relative_path(relative, len(old_path), old_path)))
    data = path.read_bytes()
    for old, new in replacements:
        if len(old) != len(new):
            fail(f"internal error: webkit path patch length mismatch for {old!r}")
        if old not in data:
            fail(f"cannot find {old!r} in {path}; unsupported WebKit build")
        data = data.replace(old, new)
    for old, _ in replacements:
        if old in data:
            fail(f"webkit path patch incomplete in {path}: {old!r} remains")
    path.write_bytes(data)


def wrapper_script(api_depth, real_path, loader):
    return (
        "#!/bin/sh\n"
        "set -eu\n"
        "if [ -z \"${APPDIR:-}\" ]; then\n"
        "  dir=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\n"
        f"  APPDIR=$(CDPATH= cd -- \"$dir/{api_depth}\" && pwd)\n"
        "fi\n"
        f"exec \"$APPDIR/lib/{loader}\" --library-path \"$APPDIR/lib\" \"$APPDIR/{real_path}\" \"$@\"\n"
    )


def bwrap_wrapper_script(api_depth, real_path, loader):
    return (
        "#!/bin/sh\n"
        "set -eu\n"
        "if [ -z \"${APPDIR:-}\" ]; then\n"
        "  dir=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\n"
        f"  APPDIR=$(CDPATH= cd -- \"$dir/{api_depth}\" && pwd)\n"
        "fi\n"
        "run_bwrap() {\n"
        f"  exec \"$APPDIR/lib/{loader}\" --library-path \"$APPDIR/lib\" \"$APPDIR/{real_path}\" \"$@\"\n"
        "}\n"
        "ada_webkit_mode=none\n"
        "ada_args_fd=\n"
        "probe_webkit() {\n"
        "  p_prev=0\n"
        "  p_sep=0\n"
        "  p_n=$#\n"
        "  while [ \"$p_n\" -gt 0 ]; do\n"
        "    p_arg=$1\n"
        "    shift\n"
        "    p_n=$((p_n - 1))\n"
        "    if [ \"$p_prev\" -eq 1 ]; then\n"
        "      ada_args_fd=$p_arg\n"
        "      p_prev=0\n"
        "      continue\n"
        "    fi\n"
        "    if [ \"$p_sep\" -eq 0 ]; then\n"
        "      if [ \"$p_arg\" = \"--args\" ]; then\n"
        "        p_prev=1\n"
        "        continue\n"
        "      fi\n"
        "      if [ \"$p_arg\" = \"--\" ]; then\n"
        "        p_sep=1\n"
        "        if [ \"$p_n\" -gt 0 ]; then\n"
        "          case \"$1\" in\n"
        "            bin/*xdg-dbus-proxy) ada_webkit_mode=proxy ;;\n"
        "            usr/lib/webkitgtk-6.0/*|usr/lib/webkit2gtk-4.1/*) ada_webkit_mode=webkit ;;\n"
        "          esac\n"
        "        fi\n"
        "        break\n"
        "      fi\n"
        "    fi\n"
        "  done\n"
        "  if [ -z \"$ada_args_fd\" ]; then\n"
        "    ada_webkit_mode=none\n"
        "  fi\n"
        "}\n"
        "probe_webkit \"$@\"\n"
        "if [ \"$ada_webkit_mode\" = none ]; then\n"
        "  run_bwrap \"$@\"\n"
        "fi\n"
        "case \"$ada_args_fd\" in\n"
        "  ''|*[!0-9]*)\n"
        "    printf '%s\\n' 'ada bwrap wrapper: invalid --args descriptor for WebKit invocation' >&2\n"
        "    exit 1\n"
        "    ;;\n"
        "esac\n"
        "for tool in sed tr mktemp rm; do\n"
        "  if ! command -v \"$tool\" >/dev/null 2>&1; then\n"
        "    printf '%s\\n' \"ada bwrap wrapper: required host tool is missing: $tool\" >&2\n"
        "    exit 1\n"
        "  fi\n"
        "done\n"
        "tmpbase=${TMPDIR:-/tmp}\n"
        "if [ ! -d \"$tmpbase\" ]; then\n"
        "  tmpbase=/tmp\n"
        "fi\n"
        "tmpfile=$(mktemp \"$tmpbase/ada-bwrap.XXXXXX\")\n"
        "if ! tr '\\0' '\\n' <&\"$ada_args_fd\" | sed \\\n"
        "    -e 's|^usr/lib/webkitgtk-6\\.0/|/run/ada-app/usr/lib/webkitgtk-6.0/|' \\\n"
        "    -e 's|^usr/lib/webkit2gtk-4\\.1/|/run/ada-app/usr/lib/webkit2gtk-4.1/|' \\\n"
        "    | tr '\\n' '\\0' > \"$tmpfile\"; then\n"
        "  rm -f \"$tmpfile\"\n"
        "  printf '%s\\n' 'ada bwrap wrapper: failed to rewrite WebKit sandbox arguments' >&2\n"
        "  exit 1\n"
        "fi\n"
        "if [ ! -s \"$tmpfile\" ]; then\n"
        "  rm -f \"$tmpfile\"\n"
        "  printf '%s\\n' 'ada bwrap wrapper: rewritten WebKit sandbox arguments are empty' >&2\n"
        "  exit 1\n"
        "fi\n"
        "newfd=\n"
        "for candidate in 100 101 102 103; do\n"
        "  if [ ! -e \"/proc/self/fd/$candidate\" ]; then\n"
        "    case \"$candidate\" in\n"
        "      100) exec 100<\"$tmpfile\" ;;\n"
        "      101) exec 101<\"$tmpfile\" ;;\n"
        "      102) exec 102<\"$tmpfile\" ;;\n"
        "      103) exec 103<\"$tmpfile\" ;;\n"
        "    esac\n"
        "    newfd=$candidate\n"
        "    break\n"
        "  fi\n"
        "done\n"
        "rm -f \"$tmpfile\"\n"
        "if [ -z \"$newfd\" ]; then\n"
        "  printf '%s\\n' 'ada bwrap wrapper: no free file descriptor for rewritten sandbox arguments' >&2\n"
        "  exit 1\n"
        "fi\n"
        "cd \"$APPDIR\"\n"
        "ada_before=1\n"
        "ada_expect_args=0\n"
        "ada_cmd_pending=0\n"
        "ada_remaining=$#\n"
        "while [ \"$ada_remaining\" -gt 0 ]; do\n"
        "  ada_arg=$1\n"
        "  shift\n"
        "  ada_remaining=$((ada_remaining - 1))\n"
        "  if [ \"$ada_expect_args\" -eq 1 ]; then\n"
        "    set -- \"$@\" \"$newfd\"\n"
        "    ada_expect_args=0\n"
        "    continue\n"
        "  fi\n"
        "  if [ \"$ada_before\" -eq 1 ]; then\n"
        "    if [ \"$ada_arg\" = \"--args\" ]; then\n"
        "      set -- \"$@\" \"$ada_arg\"\n"
        "      ada_expect_args=1\n"
        "      continue\n"
        "    fi\n"
        "    if [ \"$ada_arg\" = \"--chdir\" ] && [ \"$ada_remaining\" -gt 0 ]; then\n"
        "      shift\n"
        "      ada_remaining=$((ada_remaining - 1))\n"
        "      continue\n"
        "    fi\n"
        "    if [ \"$ada_arg\" = \"--\" ]; then\n"
        "      set -- \"$@\" --ro-bind \"$APPDIR\" /run/ada-app --chdir /run/ada-app --\n"
        "      ada_before=0\n"
        "      ada_cmd_pending=1\n"
        "      continue\n"
        "    fi\n"
        "    set -- \"$@\" \"$ada_arg\"\n"
        "    continue\n"
        "  fi\n"
        "  if [ \"$ada_cmd_pending\" -eq 1 ]; then\n"
        "    if [ \"$ada_webkit_mode\" = proxy ]; then\n"
        f"      set -- \"$@\" \"/run/ada-app/lib/{loader}\" --library-path /run/ada-app/lib /run/ada-app/bin/xdg-dbus-proxy.bin\n"
        "    else\n"
        "      set -- \"$@\" \"$ada_arg\"\n"
        "    fi\n"
        "    ada_cmd_pending=0\n"
        "    continue\n"
        "  fi\n"
        "  set -- \"$@\" \"$ada_arg\"\n"
        "done\n"
        "run_bwrap \"$@\"\n"
    )


def self_check_appimage(app, webkit_dirs):
    """Fail the AppImage build if the WebKit sandbox patch or wrapper is incomplete."""
    for webkit_name in webkit_dirs:
        soname = WEBKIT_LIBRARY_SONAMES.get(webkit_name)
        if not soname:
            fail(f"AppImage self-check: no library name mapped for {webkit_name}")
        webkit_lib = app / "lib" / soname
        if not webkit_lib.is_file():
            fail(f"AppImage self-check: missing bundled WebKit library {soname}")
        data = webkit_lib.read_bytes()
        absolute_paths = [
            f"/usr/lib/{webkit_name}".encode(),
            f"/usr/lib/{webkit_name}/injected-bundle/".encode(),
            *WEBKIT_SANDBOX_TOOLS.keys(),
        ]
        for absolute in absolute_paths:
            if absolute in data:
                fail(f"AppImage self-check: {soname} still contains {absolute.decode()}")
    bwrap = app / "bin" / "bwrap"
    bwrap_bin = app / "bin" / "bwrap.bin"
    proxy = app / "bin" / "xdg-dbus-proxy"
    for path in (bwrap, bwrap_bin, proxy):
        if not path.is_file():
            fail(f"AppImage self-check: missing bundled sandbox tool {path}")
    wrapper = bwrap.read_text()
    for token in (
        "--args",
        "probe_webkit",
        "usr/lib/webkitgtk-6.0/",
        "usr/lib/webkit2gtk-4.1/",
        "bin/*xdg-dbus-proxy",
        "/run/ada-app/usr/lib/webkitgtk-6.0/",
        "/run/ada-app/lib/",
        "/run/ada-app/bin/xdg-dbus-proxy.bin",
        "--ro-bind",
        "/run/ada-app",
        "--chdir",
    ):
        if token not in wrapper:
            fail(f"AppImage self-check: bin/bwrap wrapper lacks {token!r}")
    app_run = app / "AppRun"
    if not app_run.is_file():
        fail("AppImage self-check: missing AppRun")
    app_run_text = app_run.read_text()
    if 'cd "$APPDIR"' not in app_run_text:
        fail("AppImage self-check: AppRun does not change to $APPDIR")
    for path in (app_run, bwrap, proxy):
        text = path.read_text()
        for variable in SANDBOX_DISABLE_VARS:
            if variable in text:
                fail(f"AppImage self-check: {path} mentions {variable}")


def build_appimage(package, out, app_id, name, version, arch_host, work_dir):
    _, _, appimage_arch, loader = to_arch(arch_host)
    tools_dir = Path(os.environ.get("ADA_TOOLS_DIR") or (Path.home() / ".cache/ada/tools"))
    appimagetool, patchelf = ensure_tools(tools_dir, arch_host, loader)
    webkit_dirs = find_webkit_dirs()
    for tool in ("ffmpeg", "bwrap", "xdg-dbus-proxy"):
        if not shutil.which(tool):
            fail(f"missing host tool to bundle in the AppImage: {tool}")
    app = work_dir / "AppDir"
    if app.exists():
        shutil.rmtree(app)
    lib_dir = app / "lib"
    lib_dir.mkdir(parents=True)
    copied_libs = {}

    def add_lib(path):
        source = Path(path)
        if not source.exists():
            fail(f"missing runtime library: {path}")
        name_only = source.name
        if name_only in copied_libs:
            return
        destination = lib_dir / name_only
        shutil.copy2(source.resolve(), destination, follow_symlinks=True)
        os.chmod(destination, 0o755)
        copied_libs[name_only] = True

    binaries = [
        package / "ADA", package / "ada-render", package / "ada-game",
        Path(shutil.which("ffmpeg")), Path(shutil.which("bwrap")),
        Path(shutil.which("xdg-dbus-proxy")),
    ]
    helpers = ["WebKitWebProcess", "WebKitNetworkProcess", "WebKitGPUProcess"]
    for webkit_name, webkit_dir in webkit_dirs.items():
        for helper in helpers:
            path = webkit_dir / helper
            if path.is_file():
                binaries.append(path)
    extra_libs = []
    loaders_src = Path("/usr/lib/gdk-pixbuf-2.0/2.10.0/loaders")
    if loaders_src.is_dir():
        extra_libs.extend(sorted(loaders_src.glob("*.so")))
    gio_src = Path("/usr/lib/gio/modules")
    if gio_src.is_dir():
        extra_libs.extend(sorted(gio_src.glob("*.so")))
    for binary in binaries + extra_libs:
        for path in ldd_paths(binary):
            add_lib(path)
    loader_candidates = [
        f"/usr/lib/{loader}", f"/lib64/{loader}", f"/usr/lib64/{loader}",
        f"/lib/{loader}",
    ]
    loader_path = next((Path(c) for c in loader_candidates if Path(c).exists()), None)
    if not loader_path:
        fail(f"missing ELF loader {loader}")
    add_lib(loader_path)
    if loader not in copied_libs:
        shutil.copy2(loader_path.resolve(), lib_dir / loader)
        copied_libs[loader] = True
    for nss in ("libnss_files.so.2", "libnss_dns.so.2"):
        for base in ("/usr/lib", "/lib", "/usr/lib64"):
            candidate = Path(base) / nss
            if candidate.exists():
                add_lib(candidate)
                break

    # Package contents and helpers
    app_pkg = app / PKG_DIR
    shutil.copytree(package, app_pkg, symlinks=False)
    for helper in ("ada-render", "ada-game"):
        source = app_pkg / helper
        if not source.is_file():
            fail(f"missing helper in package: {helper}")
        real = app_pkg / f"{helper}.bin"
        source.rename(real)
        source.write_text(wrapper_script("../../..", f"{PKG_DIR}/{helper}.bin", loader))
        os.chmod(source, 0o755)
    run([
        patchelf,
        "--set-interpreter", f"lib/{loader}",
        "--force-rpath", "--set-rpath", "$ORIGIN/../../../lib",
        str(app_pkg / "ADA"),
    ])
    bin_dir = app / "usr/bin"
    bin_dir.mkdir(parents=True)
    for binary in ("ADA", "ada-render", "ada-game"):
        (bin_dir / binary).symlink_to(f"../lib/{APP_ID}/{binary}")

    # Desktop, icon, metainfo, licenses in standard locations
    desktop = package / f"{app_id}.desktop"
    icon = package / f"{app_id}.png"
    metainfo = package / f"{app_id}.metainfo.xml"
    shutil.copy2(desktop, app / desktop.name)
    shutil.copy2(icon, app / icon.name)
    shutil.copy2(icon, app / ".DirIcon")
    (app / "usr/share/applications").mkdir(parents=True)
    shutil.copy2(desktop, app / "usr/share/applications" / desktop.name)
    width, height = png_size(icon)
    icon_dir = app / f"usr/share/icons/hicolor/{width}x{height}/apps"
    icon_dir.mkdir(parents=True)
    shutil.copy2(icon, icon_dir / icon.name)
    (app / "usr/share/metainfo").mkdir(parents=True)
    shutil.copy2(metainfo, app / "usr/share/metainfo" / metainfo.name)
    if (package / "licenses").is_dir():
        shutil.copytree(package / "licenses", app / "usr/share/doc/ada/licenses")

    # WebKit helpers (keep their basename as process name) and injected bundles
    for webkit_name, webkit_dir in webkit_dirs.items():
        destination = app / "usr/lib" / webkit_name
        destination.mkdir(parents=True)
        for helper in helpers:
            source = webkit_dir / helper
            if not source.is_file():
                continue
            target = destination / helper
            shutil.copy2(source, target)
            os.chmod(target, 0o755)
            run([
                patchelf,
                "--set-interpreter", f"lib/{loader}",
                "--force-rpath", "--set-rpath", "$ORIGIN/../../../lib",
                str(target),
            ])
        injected_src = webkit_dir / "injected-bundle"
        if injected_src.is_dir():
            shutil.copytree(injected_src, destination / "injected-bundle")
        soname = "libwebkitgtk-6.0.so.4" if webkit_name == "webkitgtk-6.0" else "libwebkit2gtk-4.1.so.0"
        webkit_lib = lib_dir / soname
        if not webkit_lib.is_file():
            fail(f"bundled WebKit library missing: {soname}")
        patch_webkit_library(webkit_lib, webkit_name)

    # Software rasterizer for headless/GPU-less systems
    dri_src = Path("/usr/lib/dri/swrast_dri.so")
    if dri_src.is_file():
        (app / "lib/dri").mkdir(parents=True)
        shutil.copy2(dri_src.resolve(), app / "lib/dri/swrast_dri.so")
        for path in ldd_paths(dri_src):
            add_lib(path)

    # Fix absolute RUNPATH/RPATH values that would escape to the host
    def fix_rpaths(directory, desired):
        if not directory.is_dir():
            return
        for path in sorted(directory.iterdir()):
            if not path.is_file() or path.is_symlink():
                continue
            if ".so" not in path.name and not os.access(path, os.X_OK):
                continue
            current = subprocess.run(
                [patchelf, "--print-rpath", str(path)],
                capture_output=True, text=True, check=False,
            ).stdout.strip()
            if current and current != desired:
                run([patchelf, "--set-rpath", desired, str(path)])

    fix_rpaths(lib_dir, "$ORIGIN")
    fix_rpaths(app / "lib/dri", "$ORIGIN/..")
    fix_rpaths(app / "lib/gdk-pixbuf-2.10.0/loaders", "$ORIGIN/../../..")
    fix_rpaths(app / "lib/gio/modules", "$ORIGIN/../..")

    # gdk-pixbuf loaders with a relative cache (resolved after AppRun chdir to the AppDir)
    gdk_loaders = app / "lib/gdk-pixbuf-2.10.0/loaders"
    if loaders_src.is_dir() and any(loaders_src.glob("*.so")):
        gdk_loaders.mkdir(parents=True)
        for path in sorted(loaders_src.glob("*.so")):
            shutil.copy2(path, gdk_loaders / path.name)
            os.chmod(gdk_loaders / path.name, 0o755)
        query = shutil.which("gdk-pixbuf-query-loaders")
        cache_text = ""
        if query:
            files = [str(gdk_loaders / p.name) for p in sorted(loaders_src.glob("*.so"))]
            result = subprocess.run([query, *files], capture_output=True, text=True, check=False)
            if result.returncode == 0 and result.stdout.strip():
                cache_text = result.stdout
        if not cache_text:
            source_cache = loaders_src.parent / "loaders.cache"
            if source_cache.is_file():
                cache_text = source_cache.read_text()
        if cache_text:
            staging = str(gdk_loaders) + "/"
            cache_text = cache_text.replace(staging, "lib/gdk-pixbuf-2.10.0/loaders/")
            cache_text = cache_text.replace(str(gdk_loaders), "lib/gdk-pixbuf-2.10.0/loaders")
            (app / "lib/gdk-pixbuf-2.10.0/loaders.cache").write_text(cache_text)

    if gio_src.is_dir():
        shutil.copytree(gio_src, app / "lib/gio/modules")
    # schemas
    schemas_src = Path("/usr/share/glib-2.0/schemas")
    if schemas_src.is_dir():
        shutil.copytree(schemas_src, app / "share/glib-2.0/schemas")
        compiled = app / "share/glib-2.0/schemas/gschemas.compiled"
        if not compiled.is_file():
            compiler = shutil.which("glib-compile-schemas")
            if not compiler:
                fail("host schemas lack gschemas.compiled and glib-compile-schemas is missing")
            run([compiler, str(app / "share/glib-2.0/schemas")])
    # shared-mime-info: needed so WebKit reports text/html instead of text/plain for file:// URLs
    mime_src = Path("/usr/share/mime")
    if not mime_src.is_dir():
        fail("missing /usr/share/mime (shared-mime-info) to bundle in the AppImage")
    shutil.copytree(mime_src, app / "share/mime")
    # fonts and a relative fontconfig file
    fonts_dir = app / "share/fonts"
    fonts_dir.mkdir(parents=True)
    font_candidates = [
        Path("/usr/share/fonts/TTF/DejaVuSans.ttf"),
        Path("/usr/share/fonts/noto/NotoSans-Regular.ttf"),
        Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
    ]
    found_font = False
    for candidate in font_candidates:
        if candidate.is_file():
            shutil.copy2(candidate, fonts_dir / candidate.name)
            found_font = True
    if not found_font:
        fail("no font found to bundle in the AppImage (tried DejaVu Sans and Noto Sans)")
    (app / "etc/fonts").mkdir(parents=True)
    (app / "etc/fonts/fonts.conf").write_text(
        '<?xml version="1.0"?>\n'
        '<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">\n'
        "<fontconfig>\n"
        '  <dir prefix="relative">../../share/fonts</dir>\n'
        '  <cachedir prefix="xdg">fontconfig</cachedir>\n'
        '  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>\n'
        "</fontconfig>\n"
    )
    # ffmpeg, bubblewrap, xdg-dbus-proxy wrapped with the bundled loader
    app_bin = app / "bin"
    app_bin.mkdir()
    for tool in ("ffmpeg", "bwrap", "xdg-dbus-proxy"):
        source = Path(shutil.which(tool))
        real = app_bin / f"{tool}.bin"
        shutil.copy2(source.resolve(), real)
        os.chmod(real, 0o755)
        wrapper = app_bin / tool
        if tool == "bwrap":
            wrapper.write_text(bwrap_wrapper_script("..", f"bin/{tool}.bin", loader))
        else:
            wrapper.write_text(wrapper_script("..", f"bin/{tool}.bin", loader))
        os.chmod(wrapper, 0o755)

    app_run = app / "AppRun"
    app_run.write_text(f'''#!/bin/sh
set -eu
APPDIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export APPDIR
export PATH="$APPDIR/bin:$PATH"
export XDG_DATA_DIRS="$APPDIR/share:${{XDG_DATA_DIRS:-/usr/local/share:/usr/share}}"
export GSETTINGS_SCHEMA_DIR="$APPDIR/share/glib-2.0/schemas"
export GIO_EXTRA_MODULES="$APPDIR/lib/gio/modules"
export FONTCONFIG_FILE="$APPDIR/etc/fonts/fonts.conf"
export LIBGL_DRIVERS_PATH="$APPDIR/lib/dri"
export GDK_PIXBUF_MODULEDIR="$APPDIR/lib/gdk-pixbuf-2.10.0/loaders"
export GDK_PIXBUF_MODULE_FILE="$APPDIR/lib/gdk-pixbuf-2.10.0/loaders.cache"
# GTK 4's GL renderer crashes on systems without a working DRI/GBM device in this bundle;
# Cairo keeps the shell working everywhere. Override with GSK_RENDERER=gl on capable hosts.
export GSK_RENDERER="${{GSK_RENDERER:-cairo}}"
orig_pwd=$PWD
abs_path() {{
  case $1 in
    /*) printf '%s' "$1" ;;
    *) printf '%s/%s' "$orig_pwd" "$1" ;;
  esac
}}
mode=ADA
case "${{1:-}}" in
  ada-render|--ada-render)
    shift
    if [ "${{1:-}}" = "--pdf" ]; then
      if [ $# -ge 3 ]; then
        flag=$1; html=$(abs_path "$2"); out=$(abs_path "$3"); shift 3
        set -- "$flag" "$html" "$out" "$@"
      fi
    elif [ $# -ge 2 ]; then
      html=$(abs_path "$1"); out=$(abs_path "$2"); shift 2
      set -- "$html" "$out" "$@"
    fi
    mode=ada-render
    ;;
  ada-game|--ada-game)
    shift
    if [ "${{1:-}}" = "--export" ] && [ $# -ge 3 ]; then
      flag=$1; dir=$(abs_path "$2"); level=$(abs_path "$3"); shift 3
      set -- "$flag" "$dir" "$level" "$@"
    elif [ $# -ge 1 ]; then
      level=$(abs_path "$1"); shift
      set -- "$level" "$@"
    fi
    mode=ada-game
    ;;
esac
cd "$APPDIR"
exec "$APPDIR/{PKG_DIR}/$mode" "$@"
''')
    os.chmod(app_run, 0o755)
    self_check_appimage(app, webkit_dirs)

    output = out / f"{name}-{version}-{appimage_arch}.AppImage"
    env = dict(os.environ)
    env["ARCH"] = appimage_arch
    result = subprocess.run(
        [appimagetool, str(app), str(output)],
        capture_output=True, text=True, env=env,
    )
    if result.returncode != 0:
        combined = (result.stdout or "") + (result.stderr or "")
        if "libfuse" in combined.lower() or "fuse" in combined.lower():
            extract_dir = work_dir / "appimagetool-extract"
            if extract_dir.exists():
                shutil.rmtree(extract_dir)
            extract_dir.mkdir(parents=True)
            subprocess.run(
                [appimagetool, "--appimage-extract"],
                cwd=str(extract_dir), capture_output=True, text=True,
            )
            extracted = extract_dir / "squashfs-root" / "AppRun"
            if not extracted.is_file():
                fail("appimagetool failed and could not be extracted (missing FUSE?)")
            result = subprocess.run(
                [str(extracted), str(app), str(output)],
                capture_output=True, text=True, env=env,
            )
    if result.returncode != 0:
        tail = ((result.stdout or "") + (result.stderr or "")).strip().splitlines()[-10:]
        fail("appimagetool failed: " + " | ".join(line.strip() for line in tail))
    if not output.is_file() or output.stat().st_size == 0:
        fail(f"appimagetool did not produce {output}")
    os.chmod(output, 0o755)
    data = output.read_bytes()[:4]
    if data != b"\x7fELF":
        fail(f"AppImage is not an ELF executable: {output}")
    return output


def build_arch_package(root, entries, out, name, version, arch_host, work_dir):
    pac_arch = "x86_64" if arch_host == "x86_64" else "aarch64"
    bsdtar = shutil.which("bsdtar")
    zstd = shutil.which("zstd")
    if not bsdtar:
        fail("missing bsdtar to build the Arch package")
    if not zstd:
        fail("missing zstd to compress the Arch package")
    stage = work_dir / "arch-stage"
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    try:
        for rel, (kind, mode, source, target) in sorted(entries.items()):
            src = root / rel
            dst = stage / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            if kind == "symlink":
                dst.symlink_to(target)
            else:
                try:
                    os.link(src, dst)
                except OSError:
                    shutil.copy2(src, dst)
                os.chmod(dst, mode)
        installed_size = sum(
            (root / rel).stat().st_size for rel, entry in entries.items() if entry[0] == "file"
        )
        pkgver = f"{version}-1"
        pkg_info = "\n".join([
            "# Generated by ada-package",
            f"pkgname = ada",
            f"pkgbase = ada",
            "xdata = pkgtype=pkg",
            f"pkgver = {pkgver}",
            "pkgdesc = ADA desktop application",
            f"builddate = {int(time.time())}",
            "packager = ADA <ada@dev.ada.views>",
            f"size = {installed_size}",
            f"arch = {pac_arch}",
            "license = MIT",
            *[f"depend = {dependency}" for dependency in ARCH_DEPENDS],
            "",
        ]).encode("utf-8")
        (stage / ".PKGINFO").write_bytes(pkg_info)
        os.chmod(stage / ".PKGINFO", 0o644)
        result = subprocess.run(
            [
                bsdtar, "-czf", str(stage / ".MTREE"), "--format=mtree",
                "--options=!all,use-set,type,uid,gid,mode,time,size,md5,sha256,link",
                "--uid", "0", "--gid", "0", "--uname", "root", "--gname", "root",
                "-C", str(stage), ".PKGINFO", "usr",
            ],
            capture_output=True, text=True,
        )
        if result.returncode != 0:
            fail(f"bsdtar failed creating .MTREE: {result.stderr.strip()}")
        try:
            mtree_text = gzip.decompress((stage / ".MTREE").read_bytes())
        except OSError as error:
            fail(f"invalid .MTREE generated for the Arch package: {error}")
        if not mtree_text.startswith(b"#mtree"):
            fail("invalid .MTREE generated for the Arch package")
        tar_path = work_dir / "ada-arch.tar"
        result = subprocess.run(
            [
                bsdtar, "-cf", str(tar_path),
                "--uid", "0", "--gid", "0", "--uname", "root", "--gname", "root",
                "-C", str(stage), ".PKGINFO", ".MTREE", "usr",
            ],
            capture_output=True, text=True,
        )
        if result.returncode != 0:
            fail(f"bsdtar failed creating the Arch package tar: {result.stderr.strip()}")
        output = out / f"ada-{version}-1-{pac_arch}.pkg.tar.zst"
        result = subprocess.run(
            [zstd, "-T0", "-q", "-f", str(tar_path), "-o", str(output)],
            capture_output=True, text=True,
        )
        if result.returncode != 0:
            fail(f"zstd failed creating {output}: {result.stderr.strip()}")
        os.chmod(output, 0o644)
        listing = subprocess.run(
            [bsdtar, "-tf", str(output)], capture_output=True, text=True
        )
        if listing.returncode != 0:
            fail(f"cannot list the Arch package {output}: {listing.stderr.strip()}")
        names = set(listing.stdout.splitlines())
        for required in (
            ".PKGINFO", ".MTREE", "usr/bin/ADA", "usr/lib/dev.ada.views/ADA",
            "usr/lib/dev.ada.views/ada-render", "usr/lib/dev.ada.views/ada-game",
            "usr/share/applications/dev.ada.views.desktop",
            "usr/share/metainfo/dev.ada.views.metainfo.xml",
        ):
            if required not in names:
                fail(f"missing {required} in {output}")
        return output
    finally:
        if stage.exists():
            shutil.rmtree(stage, ignore_errors=True)
        tar_path = work_dir / "ada-arch.tar"
        if tar_path.exists():
            tar_path.unlink(missing_ok=True)


def build_rpm(root, entries, out, name, version, arch_host, work_dir):
    rpm_arch, _, _, _ = to_arch(arch_host)
    spec_path = work_dir / "ada.spec"
    file_paths = []
    for rel in sorted(entries):
        file_paths.append("/" + rel)
    spec = "\n".join([
        "%global debug_package %{nil}",
        "%define __os_install_post %{nil}",
        "%define _build_id_links none",
        "Name: ada",
        f"Version: {version}",
        "Release: 1",
        "Summary: ADA desktop application",
        "License: MIT",
        f"BuildArch: {rpm_arch}",
        "AutoReqProv: no",
        *[f"Requires: {requirement}" for requirement in RPM_REQUIRES],
        "%description",
        "ADA is a local-first desktop workbench with native helpers ada-render and ada-game.",
        "This package declares GTK 4, GTK 3, WebKitGTK 6.0, WebKitGTK 4.1, bubblewrap and FFmpeg",
        "so installing it on Fedora/RPM systems resolves every runtime prerequisite automatically.",
        "%install",
        "rm -rf %{buildroot}",
        "mkdir -p %{buildroot}",
        "cp -a %{ada_rootfs}/. %{buildroot}/",
        "%files",
        "%defattr(-,root,root,-)",
        *file_paths,
        "",
    ])
    spec_path.write_text(spec)
    output = out / f"ada-{version}-1.{rpm_arch}.rpm"
    host_rpmbuild = shutil.which("rpmbuild")
    if host_rpmbuild:
        topdir = work_dir / "rpmbuild"
        if topdir.exists():
            shutil.rmtree(topdir)
        topdir.mkdir(parents=True)
        result = subprocess.run(
            [
                host_rpmbuild, "-bb",
                "--define", f"_topdir {topdir}",
                "--define", f"ada_rootfs {root}",
                str(spec_path),
            ],
            capture_output=True, text=True,
        )
        if result.returncode != 0:
            tail = ((result.stdout or "") + (result.stderr or "")).strip().splitlines()[-12:]
            fail("rpmbuild failed: " + " | ".join(line.strip() for line in tail))
        built = sorted((topdir / "RPMS").rglob("ada-*.rpm"))
        if len(built) != 1:
            fail(f"rpmbuild produced {len(built)} RPMs: {built}")
        shutil.copy2(built[0], output)
    else:
        docker = shutil.which("docker")
        if not docker:
            fail("no rpmbuild on PATH and no docker available to build the .rpm (install rpm-build or Docker)")
        image = os.environ.get("ADA_RPM_DOCKER_IMAGE", "fedora:42")
        container_work = work_dir / "rpm-container"
        if container_work.exists():
            shutil.rmtree(container_work)
        container_work.mkdir(parents=True)
        shutil.copy2(spec_path, container_work / "ada.spec")
        build_script = container_work / "build.sh"
        expected = f"ada-{version}-1.{rpm_arch}.rpm"
        build_script.write_text(
            "#!/bin/bash\n"
            "set -euo pipefail\n"
            "dnf -y -q install rpm-build >/dev/null\n"
            "rpmbuild -bb --define '_topdir /tmp/rpmbuild' --define 'ada_rootfs /rootfs' /work/ada.spec\n"
            f"cp /tmp/rpmbuild/RPMS/*/{expected} /out/{expected}\n"
            f"chown {os.getuid()}:{os.getgid()} /out/{expected}\n"
        )
        result = subprocess.run(
            [
                docker, "run", "--rm",
                "--user", "0:0",
                "-v", f"{container_work}:/work:ro",
                "-v", f"{root}:/rootfs:ro",
                "-v", f"{out}:/out",
                "-w", "/work",
                image,
                "bash", "/work/build.sh",
            ],
            capture_output=True, text=True,
        )
        if result.returncode != 0:
            tail = ((result.stdout or "") + (result.stderr or "")).strip().splitlines()[-15:]
            fail("docker rpmbuild failed: " + " | ".join(line.strip() for line in tail))
        if not output.is_file():
            fail(f"docker rpmbuild did not produce {output}")
    data = output.read_bytes()[:4]
    if data != b"\xed\xab\xee\xdb":
        fail(f"not an RPM package: {output}")
    return output


def main():
    parser = argparse.ArgumentParser(description="Build Linux release artifacts from the ADA package tree")
    parser.add_argument("--package", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--work-dir", required=True)
    parser.add_argument("--arch", required=True, choices=["x86_64", "arm64"])
    args = parser.parse_args()
    package = Path(args.package).resolve()
    out = Path(args.out).resolve()
    work_dir = Path(args.work_dir).resolve()
    if not package.is_dir():
        fail(f"package directory does not exist: {package}")
    out.mkdir(parents=True, exist_ok=True)
    work_dir.mkdir(parents=True, exist_ok=True)
    name, app_id, version = package_meta(package)
    arch_host = args.arch
    _, _, _, loader = to_arch(arch_host)
    if not os.access(package / "ADA", os.X_OK):
        fail(f"package runner is not executable: {package / 'ADA'}")
    update_archive = build_update_archive(package, out, name, version, arch_host, app_id)
    print(f"ada-linux-artifacts: update archive {update_archive}", flush=True)

    entries = walk_package(package, app_id)
    root = work_dir / "rootfs"
    try:
        materialize(entries, root)
        deb = build_deb(root, entries, out, app_id, version, arch_host)
        print(f"ada-linux-artifacts: .deb {deb}", flush=True)
        rpm = build_rpm(root, entries, out, name, version, arch_host, work_dir)
        print(f"ada-linux-artifacts: .rpm {rpm}", flush=True)
        arch_pkg = build_arch_package(root, entries, out, name, version, arch_host, work_dir)
        print(f"ada-linux-artifacts: Arch package {arch_pkg}", flush=True)
    finally:
        if root.exists():
            shutil.rmtree(root, ignore_errors=True)
        for temp in ("rpmbuild", "rpm-container", "arch-stage", "ada-arch.tar"):
            path = work_dir / temp
            if path.is_dir():
                shutil.rmtree(path, ignore_errors=True)
            elif path.exists():
                path.unlink(missing_ok=True)
    try:
        appimage = build_appimage(package, out, app_id, name, version, arch_host, work_dir)
        print(f"ada-linux-artifacts: AppImage {appimage}", flush=True)
        for artifact in (update_archive, deb, rpm, arch_pkg, appimage):
            digest = checksum(artifact)
            print(f"ada-linux-artifacts: sha256 {digest} {artifact}", flush=True)
    finally:
        for temp in ("AppDir", "appimagetool-extract", "ada.spec"):
            path = work_dir / temp
            if path.is_dir():
                shutil.rmtree(path, ignore_errors=True)
            elif path.exists():
                path.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
