# Sculta (external engine)

Sculta is an optional, external 3D modeling and rendering engine from
[`wrong-nebula/sculta`](https://github.com/wrong-nebula/sculta). It is licensed under
**GPL-3.0-or-later**. ADA is licensed under **MIT** and does **not** include, bundle or download
Sculta or any of its binaries, source code or WebAssembly build.

You install `sculta-mcp` yourself from upstream and keep it outside ADA's source tree. ADA can use
that external binary in two ways:

- **Native Sculta panel**: configure the absolute path in **Settings → Assets** and run
  Sculta-Pipe jobs from the built-in **Sculta** panel. You do **not** need to install the plugin to
  use this panel.
- **Optional MCP plugin pilot**: install the MIT plugin manifest from this repository and call the
  `sculta-mcp` tools from the orchestrator (`plugin__sculta-mcp__*`).

ADA never installs, downloads or auto-updates Sculta. See the
[Sculta license](https://github.com/wrong-nebula/sculta/blob/v0.4.7/LICENSE) and
[releases](https://github.com/wrong-nebula/sculta/releases/tag/v0.4.7) at upstream.

## Requirements

- Sculta `v0.4.7` of `sculta-mcp`, installed manually from upstream (steps below). ADA requires
  exactly version `0.4.7` and MCP protocol `2024-11-05`; another version is reported as
  `version-mismatch`.
- The native backend runs on Linux, macOS and Windows, but the only release validated so far for
  the pinned flow is the upstream Linux x86_64 `musl` binary. On macOS and Windows, install a
  matching `sculta-mcp` binary yourself if upstream provides one for your platform.
- **Linux:** `bwrap` (bubblewrap) must be available. Without it the backend refuses to run and
  reports `sandbox-unavailable`.
- For the native panel: the absolute path to `sculta-mcp` saved in **Settings → Assets**
  (`scultaMcpPath`). The field accepts an empty value or an absolute path of at most 4096
  characters; on Windows the path must end in `.exe`.
- For the optional plugin: the `sculta-mcp` binary on the `PATH` inherited by ADA (or an edited
  plugin `command` pointing to its absolute path) and ADA's Plugins page
  (`Settings → Plugins`).

Sculta is pre-1.0 software: pin `v0.4.7` and check upstream release notes before upgrading. ADA does
not verify or install updates for an external Sculta binary.

## Install the binary manually

1. Download the Linux x86_64 archive for release `v0.4.7` from upstream, for example
   `sculta-linux-x86_64-musl.tar.gz`.
2. Verify the archive SHA-256 before extracting it. The pinned digest of
   `sculta-linux-x86_64-musl.tar.gz` is:

   `6372c368ff2fd2c5525d400ef1746ea8765617c0c0f701809933027d6d107f29`

3. Extract the archive. It contains `sculta` and `sculta-mcp`. Verify the `sculta-mcp` binary
   SHA-256:

   `0948cd89532d1438359feefe25cc04260ceb75d9358ffd6e44b44d898c3d8285`

4. Install `sculta-mcp` into a directory on your `PATH` (for example `~/.local/bin`):

   ```sh
   sha256sum sculta-linux-x86_64-musl.tar.gz
   # expected: 6372c368ff2fd2c5525d400ef1746ea8765617c0c0f701809933027d6d107f29
   tar -xzf sculta-linux-x86_64-musl.tar.gz
   sha256sum sculta-mcp
   # expected: 0948cd89532d1438359feefe25cc04260ceb75d9358ffd6e44b44d898c3d8285
   install -Dm755 sculta-mcp ~/.local/bin/sculta-mcp
   ```

If the digests do not match, do not use the binary. Do not use a `curl | sh` installer or let ADA
download Sculta for you; install it yourself from upstream and keep it outside ADA's source tree.

## Native Sculta panel

The built-in **Sculta** panel is in the dock's tools group (boxes icon). It does not require the
plugin; it only needs the external `sculta-mcp` binary and its path in **Settings → Assets**.

### Configure the path

1. Open **Settings → Assets**.
2. Enter the absolute path to your `sculta-mcp` binary in the `scultaMcpPath` field (for example
   `/home/you/.local/bin/sculta-mcp` or `C:\Tools\sculta\sculta-mcp.exe`). Leave it empty to
   disable the integration.
3. Save. The panel queries `sculta.status` and shows whether Sculta is available (`bwrap` isolation
   on Linux, `direct` on macOS/Windows). If it is not available, the panel shows the backend's
   reason, for example `not-configured`, `not-executable`, `version-mismatch` or
   `sandbox-unavailable`; it does not invent results.

### Run a job

1. Open a project and open the **Sculta** panel. Without a selected project the panel shows an
   empty state.
2. Edit the **Sculta-Pipe** script in the panel editor (at most 64 KiB).
3. Choose the render view (`quad`, `front`, `back`, `right`, `left`, `top` or `iso`), the output
   size in pixels (`128` to `2048`, default `512`) and the formats to export: **GLB**, **PNG**,
   **SVG** (GLB and PNG by default).
4. Press **Start**. Only one job runs at a time; a second start is refused with `busy`.
   The panel shows `queued`, the progress stages (`evaluating`, `exporting`, `importing`) and the
   final state: `done`, `error` with error code and message, or `cancelled`.
5. Press **Cancel** to kill the job's process group and remove its job folder. The
   backend emits `sculta.cancelled` once.
6. On `done`, the panel refreshes the project library, shows a preview of the imported PNG and lets
   you open the imported PNG, SVG or GLB in **Viewer/Assets**.

The backend exposes `sculta.status`, `sculta.start` and `sculta.cancel`, and emits
`sculta.status`, `sculta.queued`, `sculta.progress`, `sculta.done`, `sculta.error` and
`sculta.cancelled`. A job timeout is 120 seconds and each output is limited to 64 MiB.

### Where outputs go

Imported files are copied and deduplicated by SHA-256 into `<project>/media/generated/` with safe
per-job names. Each new asset gets a sidecar at `<project>/.ada/media/<assetId>.json` with:

- `origin: "generated"` and `source: "external:sculta-mcp:0.4.7"`;
- `sha256`, `createdAt`;
- `licence: "GPL-3.0-or-later"` and `credit: "Sculta (wrong-nebula/sculta)"`;
- a `recipe` with the Sculta-Pipe script, its hash, formats, size and view.

A deduplicated asset keeps its existing sidecar. The job's private directory
`<project>/.ada/sculta/jobs/<jobId>/` (with the `sculta-mcp.jsonl` log) is removed when the job
ends. Results appear in Viewer/Assets as ordinary project media.

### Isolation and warnings

- **Linux (`bwrap`)**: the backend runs `sculta-mcp --root <jobDir> --log <jobDir>/sculta-mcp.jsonl`
  without a shell inside `bwrap` with `--unshare-user`, `--unshare-pid`, `--unshare-ipc`,
  `--unshare-net`, `--die-with-parent`, a read-only runtime (`/usr`, `/bin`, `/sbin`, `/lib`,
  `/lib64`, `/etc/ld.so.cache`, `/etc/alternatives`), the binary mounted read-only at
  `/opt/ada-sculta/sculta-mcp`, the job folder read-write, `/tmp` as tmpfs and a cleared
  environment (`PATH`, `HOME`, `TMPDIR`, `LANG`). Network is disabled inside the sandbox.
- **macOS and Windows (`direct`)**: the backend launches `sculta-mcp` directly with a new process
  group (killed as a tree on Windows), the same minimal cleared environment and the job folder as
  working directory. **There is no OS sandbox in this mode**: the process runs with your user's
  permissions and can access files and the network available to that user. Only run Sculta scripts
  and inputs you trust, and treat `direct` isolation as a warning shown by the status probe.
- **Other platforms**: unsupported (`isolation: "unsupported"`); the backend reports
  `sandbox-unavailable`.
- The `.sculta` script is input data, not ADA code. Do not pass credentials or secrets to Sculta
  scripts, arguments or files.

## Optional plugin (pilot)

The MIT plugin manifest in `docs/plugins/sculta-mcp` remains available as an alternative
for orchestrator tool use. The native Sculta panel does not require this plugin. The plugin runtime
does not run plugins under `bwrap`.

### Install the plugin

1. Open **Settings → Plugins** in ADA.
2. Use **Install from folder** and select `docs/plugins/sculta-mcp` from this repository
   (an absolute path to that folder).
3. Enable the installed **Sculta** plugin (`id: sculta-mcp`).
4. Set `grants.secrets` to `false` in the plugin configuration (`plugin.config.sculta-mcp`). The
   host allows the secrets grant unless `false` is explicitly stored; this plugin does not declare
   secret settings and does not need access to ADA's keyring secrets. If the Plugins page does not
   show a secrets switch, verify the stored configuration for `sculta-mcp` contains
   `"grants": {"secrets": false}`.
5. Make sure the orchestrator can start `sculta-mcp`. ADA launches it over stdio with the plugin's
   working directory and these arguments: `--root data --log data/sculta-mcp.jsonl`. The plugin
   runtime creates the private plugin data directory `<dataDir>/plugins/sculta-mcp/data`, and
   `--root data` resolves to that directory.

If you do not want to put `sculta-mcp` on `PATH`, edit `transport.command` in the plugin manifest
(`docs/plugins/sculta-mcp/plugin.json`) to the absolute path of your `sculta-mcp` binary
before installing the plugin folder. Use only the bundled arguments (`--root data --log
data/sculta-mcp.jsonl`); `sculta-mcp` ignores unknown flags, so a typo in a confinement flag does
not fail closed.

The plugin manifest is MIT-licensed and contains no Sculta code or binaries.

### Use the plugin tools

Once enabled, the plugin exposes four tools to ADA's orchestrator with the prefix
`plugin__sculta-mcp__`:

- `plugin__sculta-mcp__eval` runs a `Sculta-Pipe` script in the session scene and can write output
  files listed in `out`.
- `plugin__sculta-mcp__inspect` inspects the scene, invariants, lint and specification topics.
- `plugin__sculta-mcp__tx` manages checkpoints (`checkpoint`, `rollback`, `undo`, `reset`).
- `plugin__sculta-mcp__export` exports parts or the scene to the supported formats.

Each plugin tool call goes through ADA's plugin approval flow (`Category::Plugin`). Specialist
runs do not inherit these tools; only the orchestrator sees them.

All files written by `eval.out` and `export` stay inside the `--root` directory:
`<dataDir>/plugins/sculta-mcp/data` (where `<dataDir>` is ADA's data directory). The MCP log is
`<dataDir>/plugins/sculta-mcp/data/sculta-mcp.jsonl`. The plugin does not write assets directly into
the project.

To bring an output into your project, open the **Viewer** panel and use its upload action (host
command `media.upload`) to choose the PNG, SVG or GLB file from the plugin data directory. ADA
copies it into the project's media library; it then appears in Viewer/Assets.

### Plugin security and limits

- **No sandbox**: ADA's plugin runtime does not run plugins under `bwrap`. `sculta-mcp` runs as a
  child process with your user's operating-system permissions and can access the files and network
  available to that user. The manifest's `capabilities` are declarative, not an OS sandbox. Only
  run Sculta scripts and inputs you trust.
- **No secrets**: keep `grants.secrets` set to `false` and do not pass credentials or secrets to
  Sculta scripts, arguments or files. Sculta's modeling language has no network or shell
  primitives, but the process itself is not sandboxed by ADA.
- **Output confinement**: the manifest's `--root data` and `--log data/sculta-mcp.jsonl` keep
  writes inside the plugin's private data directory. Do not change these arguments to absolute or
  arbitrary paths, and do not rely on `sculta-mcp` to reject unknown or mistyped flags.

## Shared Sculta limits

These limits come from Sculta `v0.4.7` and ADA's integration:

- **No `.blend` export**: do not call `export` with a `.blend` path. Sculta implements `.blend`
  export by launching a local Blender (`BLENDER_BIN` or `blender` on `PATH`) as an external process;
  use GLB, PNG, SVG, STL, OBJ, 3MF or STEP instead. The native panel only offers GLB, PNG and SVG.
- **Output limits**: Sculta allows at most 200,000 faces per part. Studio PNG previews from MCP and
  the CLI have no transparent-background (alpha) option. ADA's built-in 3D viewer previews GLB files
  up to 16 MiB; keep exported GLBs at or below 16 MiB if you want an in-app preview.
- **Format limits**: no rigging, skinning, animation, morph targets, normal/metallic-roughness/AO
  map baking or FBX. The PNG preview is a stylized studio render, not a PBR/offline render. The
  project is pre-1.0, so versions and formats can change between releases.
- **Native job limits**: one job at a time; script up to 64 KiB; output files up to 64 MiB each;
  job timeout 120 seconds; PNG size 128–2048 px; views `quad|front|back|right|left|top|iso`.

## License boundary

Sculta is an independent external program under GPL-3.0-or-later. ADA stays under MIT and interacts
with Sculta only as a separate process over stdio, arguments and files. ADA does not copy, link,
vendor or ship Sculta code, crates, binaries, WebAssembly or npm packages, and does not download or
package them automatically. Any extension that would bundle, embed or redistribute Sculta is outside
this integration and requires a separate licensing decision.

Files generated by running Sculta (PNG, SVG, GLB and other exports) can be stored in your project's
library as ordinary project assets; the native panel records their Sculta provenance, licence and
credit in the asset sidecar. Keep the installed Sculta binary and its license notices outside ADA's
source tree.
