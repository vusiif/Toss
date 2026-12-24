//! Build and cache unrarun, the decoder of encrypted RAR archives, together
//! with the C interface Toss puts on it.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::NATIVE_CACHE;
use crate::archive::{configure, find_cmake, locate, msvc_runtime, target};
use crate::fingerprint::{Fnv, c_toolchain_fingerprint, feed_build_sources, tree_hash};

const SHIM: &str = "src/backend/archive/libarchive/encrypted_rar/shim.cpp";

pub(super) fn build(manifest: &Path, out: &Path) {
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let name = if msvc {
        "toss_rar.lib"
    } else {
        "libtoss_rar.a"
    };
    let cache = manifest.join(NATIVE_CACHE).join(fingerprint(manifest));
    let cached = cache.join(name);

    if !cached.is_file() {
        let build = out.join("rar-build");
        let root = format!("-DTOSS_ROOT={}", manifest.display());
        let cmake = find_cmake();
        configure(
            &cmake,
            &manifest.join("build_support").join("rar"),
            &build,
            &["-DCMAKE_BUILD_TYPE=Release", &root],
        );
        target(&cmake, &build, "unrarun");
        let built = locate(&build, &["lib/toss_rar.lib", "lib/libtoss_rar.a"]);

        // Renamed into place, so that a partial copy is never used.
        let partial = cache.join(format!("{name}.{}", std::process::id()));
        fs::create_dir_all(&cache)
            .and_then(|()| fs::copy(&built, &partial))
            .and_then(|_| fs::rename(&partial, &cached))
            .unwrap_or_else(|err| panic!("cannot cache {}: {err}", built.display()));
    }

    println!("cargo:rustc-link-search=native={}", cache.display());
    println!("cargo:rustc-link-lib=static=toss_rar");
    if !msvc {
        link_cpp_runtime();
    }
}

fn fingerprint(manifest: &Path) -> String {
    let mut state = Fnv::new();
    state.feed(b"rar");
    state.feed(env::consts::OS.as_bytes());
    state.feed(msvc_runtime().as_bytes());
    for name in ["TARGET", "CXX", "CXXFLAGS"] {
        state.feed(name.as_bytes());
        state.feed(env::var(name).unwrap_or_default().as_bytes());
    }
    feed_build_sources(&mut state, manifest);
    state.feed(&fs::read(manifest.join(SHIM)).expect("the RAR shim is part of the source"));
    state.feed(tree_hash(&manifest.join("third_party").join("unrarun")).as_bytes());
    state.feed(c_toolchain_fingerprint().as_bytes());
    format!("rar-{:016x}", state.finish())
}

/// The Linux executable must start on systems without the C++ library, or
/// with an older one, so the library becomes part of it.
fn link_cpp_runtime() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        println!("cargo:rustc-link-lib=c++");
        return;
    }
    let compiler = env::var_os("CXX").unwrap_or_else(|| "c++".into());
    let library = Command::new(&compiler)
        .arg("-print-file-name=libstdc++.a")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|path| PathBuf::from(path.trim()))
        // A bare name means that the compiler did not find it.
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| {
            panic!(
                "\n\n{} has no static C++ library (libstdc++.a), which the archive\n\
                 feature needs. Install the package that provides it.\n",
                compiler.display()
            )
        });
    let directory = library.parent().expect("a file has a parent");
    println!("cargo:rustc-link-search=native={}", directory.display());
    println!("cargo:rustc-link-lib=static:-bundle=stdc++");
}
