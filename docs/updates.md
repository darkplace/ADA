# Updates

ADA updates itself from public GitHub Releases of [`darkplace/ADA`](https://github.com/darkplace/ADA/releases) through the NSH updater. No GitHub account or token is involved.

## Release feed

Releases are published as GitHub Releases tagged `v<version>` (for example `v0.1.3`) with:

- `latest.json` — the update manifest (id `dev.ada.views`, version and, per platform, asset URL, SHA-256 and size). The NSH updater reads `https://github.com/darkplace/ADA/releases/latest/download/latest.json`, so the newest release must be a published, non-draft, non-prerelease release.
- `ADA-<version>-linux-<x86_64|aarch64>.tar.gz` — Linux app tree (`ADA/`).
- `ADA-<version>-windows-<x86_64|aarch64>.zip` — Windows app tree (`ADA/`).
- `ADA-<version>-macos-<x86_64|aarch64>.zip` — macOS `ADA.app` bundle.
- The native installers listed in [Development](development.md).

Automatic updates use the platform archives above; the installers are manual downloads for a fresh installation. The repository must be public for the anonymous check to work.

## Automatic updates

- The app checks the feed when it starts and every six hours; automatic failures are silent. **Settings → About → Updates → Check now** runs the same check and reports its result.
- When a newer version exists, the update icon (Download) appears next to Settings in the sidebar; pressing it opens **About → Updates**.
- If the installed app is writable (Linux directory install, Windows `%LOCALAPPDATA%\Programs\ADA`, macOS `~/Applications/ADA.app`), ADA downloads the platform archive automatically, verifies its SHA-256 against `latest.json`, and stages it to install when the app quits. The next launch runs the new version. About also offers **Install and restart** and **Open release**.
- If the installed app cannot replace itself (system package under `/usr`, or another read-only location), nothing is downloaded; About shows the update and **Open release** opens the release page.
- Channels: only **Beta** exists. Prerelease flags are not used for update selection in this feed.

## Release version

The installed version comes from `views/nsh.json` (`version`); bump it for every release and tag the commit `v<version>`. Packaging stamps the build tag from git.
