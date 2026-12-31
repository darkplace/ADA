<p align="center"><img src="docs/assets/ada.svg" alt="ADA" width="160" /></p>

<h1 align="center">ADA</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
  <a href="https://github.com/darkplace/ADA/releases"><img src="https://img.shields.io/badge/version-0.1.3-blue.svg" alt="Version" /></a>
  <a href="docs/updates.md"><img src="https://img.shields.io/badge/channel-Beta-orange.svg" alt="Channel" /></a>
</p>

<p align="center">ADA is a local-first desktop AI workbench for building software and for reverse engineering or porting projects. Start from a prompt to build a website, desktop app, 2D game, API or video; ADA keeps the brief, the files and the work from each phase together in one workspace.</p>

## Capabilities

- **Create an app.** Choose **New project → Create an app**, enter a name and a brief, pick the project type, then run the plan. ADA creates a task per phase, from brief and specification through implementation, assets, verification and packaging. **Work** opens the current task; **Plan** shows progress, check results and decisions. Project checks run from the project folder.
- **Analyze or port with REA.** Start from an existing file, folder or URL. Use this mode only with software you own or are authorized to study; see the [End User Responsibility Notice](docs/EULA.md).
- **Local engines.** ADA integrates local media generation with ComfyUI (the local media engine) and works with any OpenAI-compatible inference endpoint (local or remote) you configure; it is engine-agnostic. It also ships its own helpers:
  - [ada-render](crates/ada-render/README.md) renders HTML compositions to PNG sequences and exports WebM.
  - [ada-game](crates/ada-game/README.md) plays and exports standalone games from JSON levels.
- **First Run.** A four-step wizard — **Preferences**, **Orchestrator**, **Specialist** and **Extras** — prepares ADA. It sets the interface language (system language by default, across 14 languages), theme and card corners; lists every provider and lets you enter its API key, endpoint and model, including the Local engine and OpenAI-compatible endpoints (the Orchestrator step can be skipped when no provider is available yet); chooses the Specialist runtime and model, using the orchestrator model by default; and sets notifications and spending limits.
- **Optional tooling.** ADA can install and verify local tooling from **Settings → Integrations**: radare2 with r2pm (`r2`, `r2ai`, `decai`) and the Specialist CLIs (Claude Code, Codex, OpenCode, Command Code, Grok Build, Antigravity). User-level recipes need no administrator rights; recipes that need elevation show the exact command and run only after you confirm the OS prompt. Every install is verified afterwards.
- **Code Mode sandbox.** Shell and code checks run in Bubblewrap (`bwrap`) on Linux, with system tools, a private loopback network and a ten-minute per-check timeout. macOS and Windows report the sandbox as unavailable.

## Preview

<p align="center">
  <a href="docs/assets/screenshots/workspace-night-owl.png"><img src="docs/assets/screenshots/workspace-night-owl.png" alt="ADA workspace in Night Owl" width="32%" /></a>
  <a href="docs/assets/screenshots/workspace-github-light.png"><img src="docs/assets/screenshots/workspace-github-light.png" alt="ADA workspace in GitHub Light" width="32%" /></a>
  <a href="docs/assets/screenshots/workspace-dracula.png"><img src="docs/assets/screenshots/workspace-dracula.png" alt="ADA workspace in Dracula" width="32%" /></a>
</p>

## Requirements and platforms

ADA targets **Linux (X11)**, **macOS on Apple silicon (arm64)** and **Windows 11 x64**.

- First run needs a configured model provider or local inference endpoint and a selected specialist runtime and model; when no provider is available yet, the Orchestrator step can be skipped and completed later in **Settings → Models**.
- **Linux** (baseline Ubuntu 24.04): GTK 4.14 or newer and WebKitGTK 6.0 for the NSH host; GTK 3.24 and WebKitGTK 4.1 for `ada-render` with a compatible display; FFmpeg with VP9 for WebM export; Bubblewrap (`bwrap`) for the Code Mode sandbox.
- **macOS on Apple silicon (arm64):** uses the system AppKit and WKWebView frameworks and has no external runtime dependencies.
- **Windows 11 x64:** uses the Microsoft Edge WebView2 runtime; the Inno Setup installer installs it when missing. Windows builds are currently unsigned, so Windows may show an unknown publisher warning.
- Local media generation depends on the models, workflows and hardware you configure.
- Mobile builds, cloud deployment and audio generation are outside the app pipelines.

## Installation

Prebuilt packages are published on the [Releases](https://github.com/darkplace/ADA/releases) page. Open the release for your version and download the artifact for your platform:

- **Linux:** `.deb`, `.rpm`, Arch `.pkg.tar.zst` or self-contained `.AppImage` (x86_64 or aarch64 where published). The AppImage registers itself in the desktop menu on first run; `--install-desktop` performs the same registration without opening the window.
- **macOS (Apple silicon):** `.dmg` containing the `ADA.app` bundle.
- **Windows 11 x64:** Inno Setup `ADA-Setup-<version>.exe` installer; it installs the WebView2 runtime when missing.

Release artifacts are installed and verified on clean systems before publication. See the [0.1.3 release notes](docs/releases/0.1.3.md) for details and known limitations.

To build and install from source, see [Build from source](#build-from-source) and [Development](docs/development.md).

## Build from source

Prerequisites per platform, the pinned NSH CLI and signing details are in [Development](docs/development.md).

From the repository root:

```sh
./nsh.sh check views
./nsh.sh build views -o views/.nsh/out --release
./scripts/ada-cargo.sh build --release -p ada -p ada-render -p ada-game
./scripts/ada-package.sh
./scripts/ada-install.sh
```

On macOS, pass `--target macos` to the package and install scripts; on Windows 11 x64 (Git Bash), pass `--target windows`.

`./scripts/ada-cargo.sh` uses one shared target directory under `$HOME/.cache` (overridable with `ADA_TARGET_DIR`), checks free disk space, and runs offline by default. On a machine with an empty crates cache, resolve dependencies once with `CARGO_NET_OFFLINE=false`.

## Updates

ADA ships a single **Beta** channel and updates itself from public GitHub Releases of [`darkplace/ADA`](https://github.com/darkplace/ADA/releases). It checks for a newer release when it starts and every six hours; when one is available, an update icon appears next to **Settings** in the sidebar. If the installed app can replace itself, ADA downloads the update, verifies its SHA-256 against the release manifest and installs it when you quit; **Install and restart** and **Open release** are also available in **Settings → About → Updates**, and **Check now** runs the same check on demand. System-owned installs, such as a package under `/usr`, are not modified: ADA shows the release page instead. See [Updates](docs/updates.md).

## Documentation

| Document | Contents |
| --- | --- |
| [Architecture](docs/architecture.md) | Rust/NSH host, crates, platform matrix, bridge, storage, sandbox, builder, detection, security and data |
| [Development](docs/development.md) | Requirements, build and check commands, packaging, update manifest, signing and installation per OS |
| [Updates](docs/updates.md) | Beta channel, release feed, automatic updates and system-owned installs |
| [Release notes 0.1.3](docs/releases/0.1.3.md) | Highlights, install notes and known limitations for version 0.1.3 |
| [Sculta](docs/sculta.md) | Optional external 3D engine (GPL-3.0-or-later, not included): manual install, panel, plugin, limits |
| [End User Responsibility Notice](docs/EULA.md) | Lawful use, user responsibility and derived works |

## Support and links

- Repository: <https://github.com/darkplace/ADA>
- Report an issue: <https://github.com/darkplace/ADA/issues/new>
- Support development: <https://ko-fi.com/lukemotion>

## Credits

- **Harness for REA** (MIT): the original project ADA builds on — <https://github.com/protonspy/harness-for-rea>.
- **ada-render** uses system WebKitGTK or the platform WebView and optionally FFmpeg; third-party notices are in [crates/ada-render/README.md](crates/ada-render/README.md).
- **ada-game** uses Bevy (MIT or Apache-2.0) and the Fira Mono font (SIL OFL 1.1); notices are in [crates/ada-game/README.md](crates/ada-game/README.md).
- **Sculta** is an external engine under GPL-3.0-or-later; ADA does not bundle or download it. See [Sculta](docs/sculta.md).

## License

ADA is available under the [MIT License](LICENSE). Renderer and game engine third-party notices are listed in their crate documentation.
