//! Build script: records the target triple the binary is compiled for.
//!
//! The updater needs it to pick the matching release asset. The standard
//! library alone cannot tell, for example, a Pi Zero (armv6) build from a
//! Pi 3 (armv7) one: `std::env::consts::ARCH` is `arm` for both.

fn main() {
    let target = std::env::var("TARGET").expect("cargo always sets TARGET for build scripts");
    println!("cargo:rustc-env=NANOCLOUD_TARGET={target}");
    // Nothing else influences the output, so never re-run for source edits.
    println!("cargo:rerun-if-changed=build.rs");
}
