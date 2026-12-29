#[cfg(target_os = "linux")]
fn probe(package: &str, minimum: &str, link: bool) -> pkg_config::Library {
    pkg_config::Config::new()
        .atleast_version(minimum)
        .cargo_metadata(link)
        .probe(package)
        .unwrap_or_else(|error| {
            println!("cargo:warning=ada-render requires {package} >= {minimum}: {error}");
            std::process::exit(1);
        })
}

fn main() {
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => build_linux(),
        Ok("macos") => build_macos(),
        Ok("windows") => build_windows(),
        other => {
            println!(
                "cargo:warning=ada-render does not support this target OS: {other:?}"
            );
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "linux")]
fn build_linux() {
    println!("cargo:rerun-if-changed=src/webkit.c");
    let gtk = probe("gtk+-3.0", "3.24", false);
    let webkit = probe("webkit2gtk-4.1", "2.40", false);
    cc::Build::new()
        .includes(gtk.include_paths)
        .includes(webkit.include_paths)
        .file("src/webkit.c")
        .compile("ada_render_webkit");
    // Emit shared library flags after the C archive that refers to them.
    probe("webkit2gtk-4.1", "2.40", true);
}

#[cfg(not(target_os = "linux"))]
fn build_linux() {
    println!(
        "cargo:warning=ada-render's Linux backend requires a Linux host with pkg-config"
    );
    std::process::exit(1);
}

fn build_macos() {
    println!("cargo:rerun-if-changed=src/webkit_macos.m");
    cc::Build::new()
        .file("src/webkit_macos.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("ada_render_macos");
    // System frameworks linked by the Objective-C backend; no pkg-config and no GTK.
    for framework in ["AppKit", "WebKit", "Foundation"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    println!("cargo:rustc-link-lib=objc");
}

fn build_windows() {
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env != "msvc" {
        println!(
            "cargo:warning=ada-render's Windows backend requires the MSVC toolchain (WebView2LoaderStatic.lib); target_env={target_env} is unsupported"
        );
        std::process::exit(1);
    }
    println!("cargo:rerun-if-changed=src/windows_backend.rs");
}
