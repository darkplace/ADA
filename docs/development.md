# Development

All commands run from the repository root. The app is a Rust workspace in `Cargo.toml`; views
are TSX files in `views/`. For the system map, see [Architecture](architecture.md).

## Requirements

ADA builds for Linux, macOS on Apple silicon (arm64) and Windows 11 x64.

Common requirements:

- Rust toolchain via `rustup` with the host target for your platform.
- NSH CLI 0.9.0 installed from the official nsh.dev installer:
  - macOS: `https://nsh.dev/install.sh` with `NSH_VERSION=v0.9.0` (the `macos-arm64` binary,
    `~/.nsh/bin/nsh`, linked into `~/.local/bin/nsh`).
  - Windows: `https://nsh.dev/install.ps1` with `NSH_VERSION=v0.9.0` (`nsh.exe` under
    `%LOCALAPPDATA%\nsh\bin`).
- `./nsh.sh` finds `nsh` in `.runtime/tools/bin/nsh` (or `nsh.exe`) or on `PATH`, keeps its
  caches under `.runtime/`, and verifies the binary against the single pin file
  `patches/nsh.sha256` (Linux, macOS and Windows, x86_64 and arm64). To update the pin for the
  current host platform only, run `./scripts/ada-verify-build.sh --write-pins`.

Linux (baseline Ubuntu 24.04: glibc 2.39, GTK 4.14):

- An X11 session.
- GTK 4.14 or newer and WebKitGTK 6.0 for the NSH host, GTK 3.24 plus WebKitGTK 4.1 for
  `ada-render` (discovered through `pkg-config`), and their development headers when building.
  WebM export needs FFmpeg with `libvpx-vp9` on `PATH`.
- Bubblewrap (`bwrap`) for the Code Mode sandbox.
- To build the distributable Linux artifacts on a host with glibc newer than 2.39: Docker or
  Podman (default image `ubuntu:24.04`, override `ADA_LINUX_BUILD_IMAGE`), `pkg-config` with
  GTK 3/WebKitGTK 4.1 on the host for the AppImage library closure, and `bsdtar` for the Arch
  package. The container build installs `build-essential`, `pkg-config`, `libgtk-4-dev`,
  `libwebkitgtk-6.0-dev`, `libgtk-3-dev`, `libwebkit2gtk-4.1-dev` and `libasound2-dev`, mounts
  `~/.rustup` and `~/.cargo`, builds offline into `.runtime/linux-build-target`, copies the
  binaries out, and deletes the container target directory. Packaging also needs `rpmbuild` or a
  `fedora:42` container (override `ADA_RPM_DOCKER_IMAGE`), and `appimagetool` plus `patchelf`
  (found on `PATH`, via `NSH_APPIMAGETOOL`/`ADA_PATCHELF`, or downloaded into
  `~/.cache/ada/tools`).

macOS (arm64):

- Rust toolchain via `rustup` with the `aarch64-apple-darwin` target (`~/.cargo/bin` in `PATH`).
- Xcode and its macOS SDK. If `xcrun --show-sdk-path` returns the CommandLineTools SDK and
  linking fails, export `SDKROOT` to the Xcode SDK instead of changing the global selection.
- `ada-render` uses the system AppKit and WKWebView frameworks.

Windows 11 x64:

- Rust toolchain via `rustup` with the `x86_64-pc-windows-msvc` target (`~/.cargo/bin` in `PATH`).
- VS Build Tools 2022 with the MSVC linker and Windows SDK.
- Git for Windows (Git Bash/MSYS, for example `C:\Program Files\Git\bin\bash.exe`) and Python 3
  (`python3` or `python`). In SSH sessions that do not inherit the user `PATH`, add
  `~/.cargo/bin` and `%LOCALAPPDATA%\nsh\bin`.
- `ada-render` uses the system WebView2 runtime.

## Cargo wrapper

Never call `cargo` directly. Use `./scripts/ada-cargo.sh`:

- It uses the shared target directory under `$HOME/.cache` (override with `ADA_TARGET_DIR`),
  keeps temporary files under `.runtime/tmp`, and checks that `$HOME` has at least
  `ADA_MIN_FREE_GB` (default 40) GB free before building.
- It runs offline by default (`CARGO_NET_OFFLINE=true`). On a machine with an empty crates cache
  (for example a new Mac or Windows machine), resolve dependencies once with
  `CARGO_NET_OFFLINE=false`.

## Build and checks

From the repository root:

```sh
./nsh.sh check views
./nsh.sh build views -o views/.nsh/out --release
./scripts/ada-cargo.sh check -p ada-app --all-targets
./scripts/ada-cargo.sh build --release -p ada -p ada-render -p ada-game
```

On macOS arm64 or Windows 11 x64, the first resolution on an empty cache is:

```sh
CARGO_NET_OFFLINE=false ./scripts/ada-cargo.sh check -p ada-app --all-targets
```

After that, the default offline commands work. `./nsh.sh build views -o views/.nsh/out --release`
regenerates `views/.nsh/out/bundle.js` (and `capabilities.json`/`app.json` when they change).
Those generated files are committed; rerun the build and commit them when the TSX views change.
The release binary embeds the bundle, so it does not need that directory at runtime.

## Runtime environment

The data directory resolves from `ADA_DATA_DIR` when set, otherwise `$XDG_CONFIG_HOME/ADA` and
`$HOME/.config/ADA` on Linux/macOS, or `%APPDATA%/ADA` on Windows. The app stores its SQLite
database (`ada.db`), projects, tasks, events and media under that directory. Provider keys
live in the OS keychain, never in the repository or plain-text settings.

Development overrides:

| Variable | Effect |
| --- | --- |
| `ADA_NSH_BUNDLE` | Debug builds only: path to a built `bundle.js`; `capabilities.json` and `app.json` are read from the same directory. Release builds ignore it and use the embedded bundle. |
| `ADA_UI=native` | Debug mode: skip NSH and run the native fallback screens. |
| `ADA_LOCALE` | Test/reproducibility override for the interface language (e.g. `es`). Without it, the saved language is used; with the default `system` setting ADA follows the operating system locale (14 supported languages, `en` fallback). |

## Packaging and installation (Linux)

```sh
./scripts/ada-package.sh --target linux
./scripts/ada-install.sh --target linux
```

`ada-package.sh --target linux` builds the views and the `ada`, `ada-render` and `ada-game`
release binaries (in the `ubuntu:24.04` container when the host glibc is newer than 2.39, with
the GLIBC symbol-version ceiling 2.39 enforced), applies the desktop entry, icon, AppStream
metainfo and licenses, and writes under `.runtime/package`:

- `ADA/` and `ADA.tar.gz` — package tree and archive.
- `ada_<version>_<amd64|arm64>.deb` — Debian/Ubuntu package.
- `ada-<version>-1.<x86_64|aarch64>.rpm` — RPM package.
- `ada-<version>-1-<x86_64|aarch64>.pkg.tar.zst` — Arch Linux package.
- `ADA-<version>-<x86_64|aarch64>.AppImage` — self-contained AppImage (bundles glibc,
  GTK 3/4, WebKitGTK 4.1/6.0, helpers, FFmpeg, bubblewrap, GIO modules, schemas, loaders and
  fonts; GStreamer codec plugins are not bundled).
- `ADA-<version>-linux-<x86_64|aarch64>.tar.gz` — update archive (`ADA/` top directory) with
  `nsh/assets/nsh-updater.json`.

The native packages declare every runtime dependency and require glibc 2.39, GTK 4.14, GTK 3.24,
WebKitGTK 6.0, WebKitGTK 4.1, bubblewrap and FFmpeg, so installing the package pulls the
missing libraries automatically:

```sh
sudo apt install ./ada_<version>_amd64.deb
sudo dnf install ./ada-<version>-1.x86_64.rpm
sudo pacman -U ada-<version>-1-x86_64.pkg.tar.zst
```

The payload installs `/usr/lib/dev.ada.views/`, `/usr/bin/{ADA,ada-render,ada-game}` symlinks,
`/usr/share/applications/dev.ada.views.desktop`, icons, metainfo and licenses under
`/usr/share/doc/ada/licenses/`. The AppImage needs FUSE (libfuse 2) for direct mounting; where
FUSE is unavailable run it with `--appimage-extract-and-run` or `APPIMAGE_EXTRACT_AND_RUN=1`.
When it runs from an AppImage, ADA writes or updates the user desktop entry
`~/.local/share/applications/dev.ada.views.desktop` and the hicolor icon so it appears in the
desktop menu (updated when the AppImage path changes); the same registration can be run without
opening a window with `ADA-<version>-<arch>.AppImage --install-desktop`.
The build stamps the version and tag from git tags (`ADA_BUILD_VERSION`, `ADA_BUILD_TAG`).

`ada-install.sh --target linux` validates the package, installs it under
`~/.local/opt/ada/<version>`, creates the desktop entry in `~/.local/share/applications` and the
icon under `~/.local/share/icons/hicolor/256x256/apps`, and verifies that the SHA-256 of each
packaged binary matches the installed copy.

## Packaging and installation (macOS)

```sh
./scripts/ada-package.sh --target macos
codesign --verify --deep --strict .runtime/package/ADA.app
./scripts/ada-install.sh --target macos
```

`ada-package.sh --target macos` builds and bundles `ada`, `ada-render` and `ada-game` into
`ADA.app` under `.runtime/package`, then builds `ADA-<version>-<arch>.dmg` with `hdiutil`
(`UDZO` compression, `ADA.app` plus the `/Applications` link) and verifies it with
`hdiutil verify`. It also writes the update archive `ADA-<version>-macos-<arch>.zip`
(`ditto -c -k --keepParent ADA.app`, one top-level `ADA.app/` with
`Contents/Resources/nsh/assets/nsh-updater.json`, extracted and code-signature verified). By default the app gets an ad-hoc signature and is not notarized. Set
`ADA_MACOS_SIGN` to a signing identity to sign with a certificate (the `.dmg` is signed and
verified too); notarization also requires `APPLE_ID`, `APPLE_APP_PASSWORD` and `APPLE_TEAM_ID`,
and uses `xcrun notarytool`, `xcrun stapler staple` and `xcrun stapler validate`. The script
fails if notarization is rejected. macOS AppKit and WKWebView frameworks come from the system, so
the app has no external runtime dependencies.

`ada-install.sh --target macos` verifies the bundle signature and installs `ADA.app` into
`~/Applications`.

## Packaging and installation (Windows)

On Windows 11 x64, from Git Bash:

```sh
./scripts/ada-package.sh --target windows
./scripts/ada-install.sh --target windows
```

`ada-package.sh --target windows` builds the views and the `ada`, `ada-render` and `ada-game`
release binaries, validates the package directory and `.zip` under `.runtime/package`
(`ADA.exe`, `ada-render.exe`, `ada-game.exe`, `nsh/icon.ico` and `nsh/app.json`), and generates
the Inno Setup installer `ADA-Setup-<version>.exe` and the update archive
`ADA-<version>-windows-<arch>.zip` (`ADA/` top directory with `ADA.exe`, the helpers and
`nsh/assets/nsh-updater.json`). Inno Setup 6 is mandatory: the script fails
when `ISCC` is not found (set `ISCC` to the compiler executable if it is not on `PATH`). The
installer is per-user, embeds the Microsoft Edge WebView2 Evergreen bootstrapper (downloaded
from `https://go.microsoft.com/fwlink/p/?LinkId=2124703` into
`.runtime/package/MicrosoftEdgeWebview2Setup.exe`, or supplied with
`ADA_WEBVIEW2_BOOTSTRAPPER=<local exe>`), detects the WebView2 runtime under
`HKLM`/`HKCU\...\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}`, installs
it silently (`/silent /install`) when missing, and aborts installation on failure. A signed MSIX
is produced only when `ADA_WINDOWS_CERT` points to a real certificate and
`NSH_WINDOWS_CERT_PASSWORD` is set; its `AppxManifest.xml` and payload hashes are validated, the
signature is verified, and no MSIX is emitted or simulated without a certificate. MSIX targets
Windows 11, which includes the WebView2 runtime; the Inno installer is the WebView2-installing
artifact for clean systems. The packaging script does not Authenticode-sign the Inno Setup
installer, so Windows may show an unknown publisher warning unless you sign it yourself.

`ada-install.sh --target windows` validates the same package, installs it under
`%LOCALAPPDATA%\Programs\ADA`, and compares the SHA-256 of the packaged and installed `ADA.exe`.

### Update manifest

Every packaged app carries `nsh/assets/nsh-updater.json` from `views/nsh.json` (`"updater":
{ "github": "darkplace/ADA" }`); packaging fails if it is missing. With the Linux, macOS and
Windows update archives for the same version collected in `.runtime/package`,
`ada-package.sh` runs `scripts/ada-update-manifest.sh`, which calls
`./nsh.sh update-manifest --entry views --base-url
https://github.com/darkplace/ADA/releases/download/v<version>` and validates
`.runtime/package/latest.json` (id `dev.ada.views`, version, exact platform entries, SHA-256 and
size matching each archive). A single-OS build reports which platform archives are still needed;
it only writes `latest.json` when all three are present.

## Secrets

Provider keys live in the OS keychain. Nothing in the repository may contain a key, secret or
local endpoint; configuration refers to secrets as `{env:NAME}` and examples use fake values.

## Related documents

- [Architecture](architecture.md)
- [Updates](updates.md)
- [Sculta](sculta.md)
