# ADA desktop

The `ada` binary is the desktop application. Its native shell and startup boundary live in
`../../crates/ada-app`; the UI uses NSH 0.9.0 and the TSX views in `../../views`.

From the repository root:

```sh
./nsh.sh check views
./nsh.sh build views -o views/.nsh/out --release
./scripts/ada-cargo.sh check -p ada-app --all-targets
./scripts/ada-cargo.sh build --release -p ada -p ada-render -p ada-game
./scripts/ada-package.sh
./scripts/ada-install.sh
```

Use `--target macos` or `--target windows` on the package and install scripts for those hosts.
The release binary embeds `views/.nsh/out/bundle.js`, `capabilities.json` and `app.json`, so it
does not need that directory at runtime. Rerun the views build and commit those generated files
when the TSX views change.

Prerequisites, per-OS commands, signing and installer details are in
[docs/development.md](../../docs/development.md). The data directory resolves from
`ADA_DATA_DIR`, then the per-OS user configuration directory (`$XDG_CONFIG_HOME/ADA` or
`$HOME/.config/ADA` on Linux/macOS, `%APPDATA%/ADA` on Windows). Provider keys live in the OS
keychain.
