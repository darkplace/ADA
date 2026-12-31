# Local game assets with Sculta and Blender

Guidance for creating or reimplementing games with local assets. The Sculta MCP plugin, Sculta and
Blender are optional tools installed separately by the user; ADA does not install, download or
bundle them.

## Use only detected facts

- Read the runtime environment for the detected Sculta and Blender paths and versions, the OS and
  the shell.
- Use only those detected paths, versions, OS and shell syntax in commands and instructions.
- Do not assume install directories (for example `/usr/bin` or `Program Files`), vendors, hardware
  or architecture that the environment does not report.
- Report a tool as missing when its field is unavailable; never invent a path or version.

## Condition of this guidance

This guidance applies only when the environment reports both Sculta and Blender as available for
local asset work.

- If the environment does not expose a valid detection result, or either tool is unavailable, do
  not promise local asset generation and do not mention Sculta, Blender or `.blend`. Use the honest
  fallback for unavailable tooling instead.
- When a required tool is missing, state the real limitation without placeholders or guessed
  capabilities.

## Local asset flow

- Sculta runs through its sandboxed native commands and panel. Keep all Sculta work inside that
  sandboxed path and use the detected shell syntax.
- Sculta writes generated GLB, PNG and SVG assets to `<project>/media/generated/`.
- Provenance sidecars are written under `<project>/.ada/media/`. Keep them with the assets they
  describe and do not edit them by hand.
- Export or convert `.blend` files only through Sculta's Blender invocation, which uses the detected
  Blender path. Do not invoke Blender directly or assume a Blender install location.
- Craft `generateAssets` is a paid/cloud path, not a local generation path. Never present it as a
  local alternative to Sculta.

## Working rules

- Keep generated assets and their sidecars inside the project; do not write assets to user
  directories or paths outside the workspace.
- Reference assets in game code by project-relative paths under `media/generated/`.
- Re-run the sandboxed Sculta command when an asset or its inputs change, and verify the produced
  file exists before referencing it.
