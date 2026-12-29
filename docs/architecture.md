# ADA: architecture

Repository: `darkplace/ADA`

## 1. Decision in one paragraph

ADA is a **Rust-first native desktop application** with **NSH 0.9.0** (`nsh`, `nsh/base`,
`nsh/base/plot`, `nsh/desktop` and the platform crates `nsh-platform-linux`,
`nsh-platform-macos`, `nsh-platform-windows`) as its single UI framework. TSX views in `views/**` are composed only from NSH
primitives and base components and run through the NSH engine; the host is the Rust crate
`ada-app`, which owns the platform window/backend, the typed host bridge and the Rust core. 3D
GLB, terminal, WebView pages and plugin panel HTML remain isolated WebView/canvas islands inside
the NSH surfaces.

## 2. Crates and layout

```text
crates/ada-domain   domain types, commands/events, plugin manifest types
crates/ada-store    SQLite store, migrations, provider/usage/run rows, keyring per OS
crates/ada-llm      OpenAI-compatible chat client, provider/backend abstraction
crates/ada-agent    minimal synchronous command bus
crates/ada-app      host shell, NSH bridge, detection, builder, plugins, media, updates
crates/ada-render   HTML-to-PNG/WebM render helper (native backend per OS)
crates/ada-game     Bevy game companion (platform window features per target)
apps/ada            main binary crate
views               TSX views, NSH app manifest/theme, generated .nsh types and bundle
scripts             disk policy, cargo wrapper, package/install, build verification
nsh.sh              pinned NSH CLI wrapper (verifies the pinned nsh hash)
```

## 3. Platform matrix

| Platform | Host shell / window | `ada-render` backend | `ada-game` window | Command sandbox | Keyring |
| --- | --- | --- | --- | --- | --- |
| Linux X11 | GTK 4 via `nsh-platform-linux` | GTK 3.24 + WebKitGTK 4.1 | Bevy (X11/Wayland) | Bubblewrap (`bwrap`) | `secret-service` |
| macOS arm64 | AppKit via `nsh-platform-macos` | AppKit + WKWebView | Bevy (native window) | Unavailable, reported | `apple-native` |
| Windows 11 x64 | Win32 via `nsh-platform-windows` | WebView2 | Bevy (native window) | Unavailable, reported | `windows-native` |

WebM export needs FFmpeg with `libvpx-vp9` on `PATH`. The command sandbox is Bubblewrap on
Linux only; other platforms report unsupported operations honestly instead of simulating them.
On Linux, an AppImage launch registers or updates the user desktop entry and icon; the same
registration runs without opening a window with `--install-desktop`.

## 4. Host and UI bridge

- `ada-app/src/platform/host/` selects the NSH backend per target: GTK 4 via
  `nsh-platform-linux` on Linux, AppKit via `nsh-platform-macos` on macOS, Win32 via
  `nsh-platform-windows` on Windows. Shared shell code lives outside `cfg`; GTK-specific code is
  confined to `platform/host/linux.rs`.
- On Linux the NSH `AppView` is embedded in a GTK 4 application/window; on macOS/Windows the
  standalone NSH runner (`run_app`/`AppOptions`) runs the NSH engine while the shell communicates
  through `nsh_engine::HostChannel`. Features not exposed by a platform crate are restricted and
  reported honestly rather than stubbed.
- `ada-app/src/nsh.rs` and `ui.rs` own the typed command/event bridge (`host.post` / `host.on`),
  snapshots and background workers. `views` talks only through that bridge; there are no non-NSH
  UI libraries and no raw HTML outside the WebView islands (`Browser`, plugin panels).
- UI components use `nsh`/`nsh/base` (DataTable, Dialog/backdrop, TitleBar, Select/Combobox,
  Plot, Link, Toast/Overlay, Tooltip, etc.) and the shared app primitives in `views/ui/**` that
  fill gaps not present in NSH 0.9.0 (Card, Badge, EmptyState, etc.).
- First Run is a four-step wizard (Preferences, Orchestrator, Specialist, Extras) that lists all
  providers and accepts API keys and endpoints, including the Local engine and OpenAI-compatible
  endpoints. The interface language defaults to `system`: an explicit saved language wins,
  otherwise `ADA_LOCALE`, then the OS locale mapped by language prefix across 14 languages, with
  English as fallback.

## 5. Storage and data

- `crates/ada-store` owns the SQLite database (`ada.db`), migrations, provider/usage/run
  rows and the per-OS keyring. The app creates `ada.db` on first launch; an existing
  database is never automatically reset or overwritten.
- The data directory resolves from `ADA_DATA_DIR`, then `$XDG_CONFIG_HOME/ADA`, then
  `$HOME/.config/ADA` on Linux/macOS. On Windows it resolves from `ADA_DATA_DIR`, then
  `%APPDATA%/ADA`, then `%USERPROFILE%/AppData/Roaming/ADA`, then `%HOME%/.config/ADA`.
- The data folder holds the SQLite database, projects, tasks, events, evidence, plugins and
  runtime artifacts. Provider keys live in the OS keychain; nothing in the repository holds a
  credential, and configuration refers to secrets as `{env:NAME}`.

## 6. Builder and detection

- **Detection (`ada-app/src/detection/**`, `src/platform/{which,dirs}.rs`)**: multiplatform
  `which` (PATH/PATHEXT/usual dirs), per-OS directories, real inventory of Unity/Unreal/Godot/Rust
  and toolchains (`Xcode` on macOS, Visual Studio/MSVC/clang on Windows, Unreal bundled Clang on
  Linux), ported `stacks.toml`/`toolchains.toml` catalogs, CLI agents, REA detection by OS and a
  read-only `doctor`. Exposed in `snapshot.detection`; no hardcoded builder catalog or platform
  list.
- **Builder (`ada-app/src/builder/**`)**: ADA's own harness. `builder.start` runs a detected
  local coding agent through the specialist runners in `<project>/.ada/builder`; runs and messages
  are persisted and streamed via `builder.run`; `builder.cancel` kills the process group;
  `builder.play` opens real output or reports `no output`; media import stays own.
- No external reconstruction sidecar is used. Ported platform/detection code retains its
  MIT/Apache-2.0 attribution.

## 7. Security and platform services

- Approval-bound tool execution: `args_hash` (64 hex) is mandatory, edited arguments recompute
  and re-run policy, and the effective call/hash is recorded.
- Shell and tool runs go through policy approval and a `bwrap` sandbox on Linux (runtime mounts
  only, `--tmpfs /home`, project-scoped bind, `--unshare-user/pid`, network only when allowed);
  platforms without `bwrap` report unsupported operations honestly.
- Plugin capabilities restrict environment variables (sensitive names denied), validate symlinks
  and confine hook paths; plugin processes are bounded and grouped. Plugin panels run in an
  isolated surface and reach the host only through the documented bridge.
- Keyring uses `secret-service` on Linux, `apple-native` on macOS and `windows-native` on Windows
  (or an explicit error where unavailable). Store permissions follow the OS (Unix or non-Unix).
- Update checks are described in [Updates](updates.md).
- Build scripts live in `scripts/` (`ada-cargo.sh`, `ada-clean.sh`, `ada-disk.sh`,
  `ada-package.sh`, `ada-install.sh`, `ada-verify-build.sh`) and share one cargo target under
  `$HOME/.cache`.

## 8. External engine

Sculta is an optional external 3D engine under GPL-3.0-or-later. It is never bundled or
downloaded by ADA and runs as a separate process with its own isolation rules; see
[Sculta](sculta.md).
