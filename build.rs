//! Builds the vendored native libraries: zlib + liblzma + libarchive and
//! unrarun when the archive feature is on, and FFmpeg when the media feature
//! is on.
//!
//! Deliberately uses only `std::process` rather than a helper crate: the
//! project chose to vendor its native code so that release builds never
//! depend on network access or on whatever happens to be installed, and
//! pulling a crates.io build-dependency back in would undo that (§25).
//!
//! Without those features this script does nothing at all, so a default
//! `cargo build` neither compiles them nor pays for them (§14).
//!
//! Order matters: libarchive's own configuration asks where zlib and liblzma
//! are, so both must be built first. unrarun and FFmpeg are independent.

use std::env;
use std::path::PathBuf;
use std::process::Command;

#[path = "build_support/archive.rs"]
mod archive;
#[path = "build_support/ffmpeg/mod.rs"]
mod ffmpeg;
#[path = "build_support/fingerprint.rs"]
mod fingerprint;
#[path = "build_support/rar.rs"]
mod rar;

/// Where native artifacts are kept, relative to the workspace root.
///
/// Outside `target/` on purpose: `cargo clean` must not throw them away, and
/// no other cache needs to know they exist.
const NATIVE_CACHE: &str = ".native-cache";

fn main() {
    // Only these inputs may retrigger a rebuild. libarchive alone takes ~350s
    // to configure, so it must not rerun because an unrelated Rust file moved.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_support");
    println!("cargo:rerun-if-changed=third_party/libarchive");
    println!("cargo:rerun-if-changed=third_party/zlib");
    println!("cargo:rerun-if-changed=third_party/xz");
    println!("cargo:rerun-if-changed=third_party/unrarun");
    println!("cargo:rerun-if-changed=third_party/ffmpeg");
    println!("cargo:rerun-if-changed=src/backend/archive/libarchive/encrypted_rar/shim.cpp");
    println!("cargo:rerun-if-changed=src/platform/windows/media/hevc_shim.c");
    println!("cargo:rerun-if-changed=src/platform/portable/media/media_shim.c");
    println!("cargo:rerun-if-env-changed=TOSS_FFMPEG_NO_ASM");
    println!("cargo:rerun-if-env-changed=TOSS_BASH");
    println!("cargo:rerun-if-env-changed=TOSS_NASM");
    println!("cargo:rerun-if-env-changed=CMAKE");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=CFLAGS");
    println!("cargo:rerun-if-env-changed=CXX");
    println!("cargo:rerun-if-env-changed=CXXFLAGS");

    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets this"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets this"));

    if env::var_os("CARGO_FEATURE_ARCHIVE").is_some() {
        archive::build(&manifest, &out);
        // The module that uses it exists on 64-bit targets only.
        if env::var("CARGO_CFG_TARGET_POINTER_WIDTH").as_deref() == Ok("64") {
            rar::build(&manifest, &out);
        }
    }

    if env::var_os("CARGO_FEATURE_MEDIA").is_some() {
        ffmpeg::build(&manifest, &out);
    }
}

fn static_crt() -> bool {
    env::var("CARGO_CFG_TARGET_FEATURE")
        .unwrap_or_default()
        .split(',')
        .any(|feature| feature == "crt-static")
}

fn run(command: &mut Command, stage: &str) {
    let status = command
        .status()
        .unwrap_or_else(|err| panic!("failed to launch {command:?}: {err}"));

    if !status.success() {
        panic!("vendored build step '{stage}' failed with {status}");
    }
}
