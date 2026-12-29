//! Build script of the `ADA` runner.
//!
//! On Windows, `ADA.exe` MUST request administrator elevation through its PE application
//! manifest and run as a GUI-subsystem executable. The MSVC linker that the Windows packaging
//! matrix uses (`x86_64-pc-windows-msvc` / `aarch64-pc-windows-msvc`) embeds the manifest
//! described by `ada.manifest` through `/MANIFEST:EMBED` + `/MANIFESTINPUT:<path>`; the flags
//! are passed by `cargo:rustc-link-arg-bins`, so they live in the compilation — a packaging or
//! install step can copy the executable but never drop the manifest as a manual post-process
//! would. `/MANIFESTUAC:NO` suppresses the default `asInvoker` UAC snippet that `link.exe` would
//! otherwise generate alongside the input manifest; without it `mt.exe` merges two snippets with
//! different execution levels and fails with `c1010001` / `LNK1327`
//! (`Values of attribute "level" not equal in different manifest snippets`). `ada.manifest`
//! remains the only source of `requireAdministrator` / `uiAccess=false`, and the flag order is
//! irrelevant to the linker/resource merge. The linker performs the resource merge itself; no
//! `rc.exe`, `mt.exe` or extra crate is assumed or needed.
//!
//! Other target environments are rejected loudly on Windows instead of silently producing a
//! runner without elevation. Linux and macOS get no manifest or linker flag: this build script
//! is a no-op there and `check -p ada --all-targets` keeps its existing behavior.

use std::path::PathBuf;

const MANIFEST: &str = "ada.manifest";

fn fail(message: &str) -> ! {
    eprintln!("ADA build: {message}");
    std::process::exit(1);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={MANIFEST}");
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("windows")) {
        return;
    }
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env != "msvc" {
        fail(&format!(
            "ADA Windows elevation manifest requires the MSVC linker (/MANIFESTINPUT); \
             target environment `{target_env}` is not supported"
        ));
    }
    let Some(manifest_dir) = std::env::var_os("CARGO_MANIFEST_DIR") else {
        fail("CARGO_MANIFEST_DIR is not set by Cargo");
    };
    // Keep the absolute path Cargo provided: `canonicalize()` on Windows returns a verbatim
    // `\\?\C:\...` path that `link.exe /MANIFESTINPUT:` can reject (LNK1104). The argument is
    // passed as one `cargo:rustc-link-arg-bins` value, so Rust quotes the path for the linker and
    // spaces inside it are preserved as a single argument.
    let manifest = PathBuf::from(manifest_dir).join(MANIFEST);
    if !manifest.is_absolute() || !manifest.is_file() {
        fail(&format!(
            "ADA elevation manifest is missing or not absolute: {}",
            manifest.display()
        ));
    }
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
}
