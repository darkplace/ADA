//! Bakes the versions this binary was built from.
//!
//! `scripts/ada-package.sh` runs `git describe --tags --always` and
//! `git describe --tags --abbrev=0` and exports them as `ADA_BUILD_TAG` and `ADA_BUILD_VERSION`;
//! the workspace version (`CARGO_PKG_VERSION`) is the fallback, so a plain developer build still
//! reports a version. The snapshot exposes both (`buildTag`, the full describe About shows, and
//! `buildVersion`, the base tag), and so do [`crate::build_tag`] and [`crate::build_version`].
fn main() {
    for name in ["ADA_BUILD_TAG", "ADA_BUILD_VERSION"] {
        println!("cargo:rerun-if-env-changed={name}");
        println!("cargo:rustc-env={name}={}", value(name));
    }
}

/// The variable the package set, or the crate version when it is unset or blank.
fn value(name: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}
