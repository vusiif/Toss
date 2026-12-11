//! Build and cache the three archive libraries in dependency order.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fingerprint::{Fnv, c_toolchain_fingerprint, feed_build_sources, tree_hash};
use crate::{NATIVE_CACHE, run};

/// Configure flags that decide what zlib becomes. The install prefix is not
/// listed because it says *where* the result lands, not *what* it is.
const ZLIB_OPTIONS: &[&str] = &[
    "-DZLIB_BUILD_SHARED=OFF",
    "-DZLIB_BUILD_STATIC=ON",
    "-DZLIB_BUILD_TESTING=OFF",
];

/// Configure flags that decide what liblzma becomes.
const XZ_OPTIONS: &[&str] = &[
    "-DBUILD_SHARED_LIBS=OFF",
    "-DXZ_TOOL_XZ=OFF",
    "-DXZ_TOOL_XZDEC=OFF",
    "-DXZ_TOOL_LZMADEC=OFF",
    "-DXZ_TOOL_LZMAINFO=OFF",
];

/// Configure flags that decide what libarchive becomes.
///
/// `CMAKE_BUILD_TYPE` is fixed at Release so the debug and release profiles
/// share one native build. The codec paths are excluded because they live in
/// `OUT_DIR` and differ per invocation while meaning the same thing.
const LIBARCHIVE_OPTIONS: &[&str] = &[
    "-DBUILD_SHARED_LIBS=OFF",
    "-DCMAKE_BUILD_TYPE=Release",
    // Everything below is switched off on purpose (§3): a format Toss does
    // not use still has to be configured, compiled and audited. Enabling a
    // format because libarchive happens to offer it is precisely what the
    // feature-admission test forbids (§37).
    "-DENABLE_TEST=OFF",
    "-DENABLE_TAR=OFF",
    "-DENABLE_CPIO=OFF",
    "-DENABLE_CAT=OFF",
    "-DENABLE_UNZIP=OFF",
    "-DENABLE_EXPAT=OFF",
    "-DENABLE_LIBXML2=OFF",
    "-DENABLE_WIN32_XMLLITE=OFF",
    "-DENABLE_OPENSSL=OFF",
    "-DENABLE_MBEDTLS=OFF",
    "-DENABLE_Nettle=OFF",
    "-DENABLE_CNG=OFF",
    "-DENABLE_ACL=OFF",
    "-DENABLE_XATTR=OFF",
    "-DENABLE_ICONV=OFF",
    "-DENABLE_LZO=OFF",
    "-DENABLE_LIBB2=OFF",
    "-DENABLE_LZ4=OFF",
    "-DENABLE_PCREPOSIX=OFF",
    "-DENABLE_PCRE2POSIX=OFF",
    "-DENABLE_BZip2=OFF",
    "-DENABLE_ZSTD=OFF",
    // Left ON on purpose. libarchive's CMakeLists spells the disabled branch
    // as a FATAL_ERROR saying libgcc not found — twice, at lines 1334 and
    // 1396 — so turning it off fails the configure.
    "-DENABLE_LIBGCC=ON",
    // The two codecs this milestone needs (§18.1): Deflate for ZIP entries,
    // LZMA/LZMA2 for 7z entries.
    "-DENABLE_ZLIB=ON",
    "-DENABLE_LZMA=ON",
];

pub(super) fn build(manifest: &Path, out: &Path) {
    let cache = manifest
        .join(NATIVE_CACHE)
        .join(native_fingerprint(manifest));

    let (archive, zlib, lzma) = match restore(out, &cache) {
        Some(libraries) => libraries,
        None => {
            let cmake = find_cmake();

            // zlib first, then liblzma: neither depends on the other, but
            // libarchive depends on both, so both exist before its configure.
            let zlib = build_zlib(&cmake, manifest, out);
            let lzma = build_lzma(&cmake, manifest, out);
            let archive = build_libarchive(&cmake, manifest, out, &zlib, &lzma);

            store(out, &cache, [&archive, &zlib, &lzma]);
            (archive, zlib, lzma)
        }
    };

    // Order is deliberate: archive references the codecs, so it comes first.
    for library in [&archive, &zlib, &lzma] {
        println!(
            "cargo:rustc-link-search=native={}",
            library
                .parent()
                .expect("a library file has a parent")
                .display()
        );
    }
    for library in [&archive, &zlib, &lzma] {
        println!("cargo:rustc-link-lib=static={}", link_name(library));
    }

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // libarchive reaches for BCryptGenRandom on Windows even with CNG
        // off in some configurations, and crypt32 covers the certificate and
        // CAB paths. Naming them is free: msvc's linker only pulls what is
        // actually referenced.
        for system in ["bcrypt", "crypt32"] {
            println!("cargo:rustc-link-lib={system}");
        }
    }
}

/// What the native libraries would have been built from.
///
/// `OUT_DIR` is deliberately absent: cargo hands every profile and every
/// invocation a different one, and keying on it would mean paying for a full
/// CMake build each time — the exact cost this exists to avoid.
fn native_fingerprint(manifest: &Path) -> String {
    let mut state = Fnv::new();

    state.feed(env::consts::OS.as_bytes());
    // /MT and /MD libraries must never share a cache: Rust's CRT choice
    // controls the CMake runtime below, even when sources are identical.
    state.feed(msvc_runtime().as_bytes());
    for name in [
        "CARGO_CFG_TARGET",
        "CARGO_CFG_TARGET_ARCH",
        "CARGO_CFG_TARGET_ENV",
    ] {
        state.feed(name.as_bytes());
        state.feed(env::var(name).unwrap_or_default().as_bytes());
    }

    for option in ZLIB_OPTIONS
        .iter()
        .chain(XZ_OPTIONS)
        .chain(LIBARCHIVE_OPTIONS)
    {
        state.feed(option.as_bytes());
    }

    // The native-build logic itself: changing how these are built must not
    // reuse artifacts built the old way.
    feed_build_sources(&mut state, manifest);

    for library in ["zlib", "xz", "libarchive"] {
        state.feed(tree_hash(&manifest.join("third_party").join(library)).as_bytes());
    }

    state.feed(c_toolchain_fingerprint().as_bytes());

    format!("{:016x}", state.finish())
}

/// Copy a cached build into `out`, returning the three libraries.
///
/// Any shortfall yields `None` and the caller performs an ordinary build: a
/// damaged or foreign cache must never be able to break compilation.
fn restore(out: &Path, cache: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let manifest = fs::read_to_string(cache.join("manifest.txt")).ok()?;

    let mut libraries = Vec::new();
    for line in manifest.lines() {
        let relative = line.trim();
        if relative.is_empty() {
            continue;
        }

        let from = cache.join(relative);
        let to = out.join(relative);
        if !from.is_file() {
            return None;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).ok()?;
        }
        fs::copy(&from, &to).ok()?;
        libraries.push(to);
    }

    if libraries.len() == 3 {
        Some((
            libraries[0].clone(),
            libraries[1].clone(),
            libraries[2].clone(),
        ))
    } else {
        None
    }
}

/// Copy the three libraries into the cache. Best effort: failing to cache a
/// build that already succeeded must not fail the build.
fn store(out: &Path, cache: &Path, libraries: [&Path; 3]) {
    let _ = fs::remove_dir_all(cache);
    let mut manifest = String::new();

    for library in libraries {
        let Ok(relative) = library.strip_prefix(out) else {
            // Not produced under OUT_DIR: nothing we can attribute to a key.
            return;
        };

        let destination = cache.join(relative);
        if let Some(parent) = destination.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return;
        }
        if fs::copy(library, &destination).is_err() {
            return;
        }

        manifest.push_str(&relative.to_string_lossy().replace('\\', "/"));
        manifest.push('\n');
    }

    // Written last: a directory without a manifest is never restored, so a
    // partial copy above leaves no cache rather than a broken one.
    if fs::write(cache.join("manifest.txt"), &manifest).is_err() {
        let _ = fs::remove_dir_all(cache);
    }
}

/// The name `cargo:rustc-link-lib` needs for a library we just located.
///
/// MSVC and Unix builds give zlib different names. Derive the link name
/// from the installed static library.
fn link_name(library: &Path) -> String {
    let name = library
        .file_name()
        .expect("a library file has a name")
        .to_string_lossy();

    if let Some(stem) = name.strip_suffix(".lib") {
        return stem.to_owned();
    }

    let stem = name.strip_prefix("lib").unwrap_or(&name);
    stem.strip_suffix(".a").unwrap_or(stem).to_owned()
}

/// Resolve the CMake executable: `CMAKE` wins, then `PATH`.
///
/// Presence is decided by actually running it rather than by guessing at
/// file names: the first attempt checked only for `cmake.exe` and therefore
/// declared CMake missing on Linux, where the binary is plain `cmake`.
fn find_cmake() -> String {
    if let Some(path) = env::var_os("CMAKE") {
        return path.to_string_lossy().into_owned();
    }

    let runs = Command::new("cmake")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);

    if runs {
        return "cmake".to_owned();
    }

    panic!(
        "\n\nCMake was not found, and libarchive needs it to build.\n\
         Install CMake and put it on PATH, or point at it directly:\n\n  \
         CMAKE=/path/to/cmake cargo build --features archive\n"
    );
}

fn build_zlib(cmake: &str, manifest: &Path, out: &Path) -> PathBuf {
    let source = manifest.join("third_party").join("zlib");
    let build = out.join("zlib-build");
    let native = out.join("native");

    discard_stale_prefix(&build, &native);
    let prefix = prefix_flag(&native);
    let mut options = ZLIB_OPTIONS.to_vec();
    options.push(&prefix);
    configure(cmake, &source, &build, &options);
    // Built and installed as a pair rather than compiled straight from the
    // tree: `zconf.h` is *generated* during the build, so only installing
    // puts zlib.h and zconf.h side by side where libarchive can see them.
    // Pointing libarchive at the source tree alone is what failed first.
    build_all(cmake, &build, "zlib");
    install(cmake, &build, "zlib");

    locate_in(&native, &["libzs.lib", "libz.a", "libzs.a"])
}

fn build_lzma(cmake: &str, manifest: &Path, out: &Path) -> PathBuf {
    let source = manifest.join("third_party").join("xz");
    let build = out.join("xz-build");
    let native = out.join("native");

    discard_stale_prefix(&build, &native);
    let prefix = prefix_flag(&native);
    let mut options = XZ_OPTIONS.to_vec();
    options.push(&prefix);
    configure(cmake, &source, &build, &options);
    build_all(cmake, &build, "xz");
    install(cmake, &build, "xz");

    locate_in(&native, &["lzma.lib", "liblzma.a"])
}

/// Throw away a build directory whose cached install destinations are not ours.
///
/// CMake caches `INSTALL_LIB_DIR` and friends as absolute paths computed from
/// the prefix the *first* configure saw. Change the prefix later and those
/// keep pointing at the old destination even though `CMAKE_INSTALL_PREFIX`
/// itself already reads correctly — so `cmake --install` tries to write under
/// `C:/Program Files (x86)` and fails without administrator rights.
/// Reconfiguring does not recompute them, so the directory has to go.
///
/// Only absolute destinations are treated as evidence: relative ones such as
/// `lib` are correct wherever the prefix points.
///
/// A build directory configured with the right prefix from the start never
/// triggers this; it exists for trees that predate a prefix change.
fn discard_stale_prefix(build: &Path, native: &Path) {
    let cache = build.join("CMakeCache.txt");
    let Ok(text) = std::fs::read_to_string(&cache) else {
        return;
    };

    let wanted = native.display().to_string().replace('\\', "/");
    let stale = text.lines().any(|line| {
        let Some(rest) = line.strip_prefix("INSTALL_") else {
            return false;
        };
        let Some(value) = rest.split_once(":PATH=").map(|(_, value)| value.trim()) else {
            return false;
        };

        let absolute = value.starts_with('/') || value.chars().nth(1) == Some(':');
        absolute && !value.starts_with(&wanted)
    });

    if stale {
        let _ = std::fs::remove_dir_all(build);
    }
}

/// The install destination has to be fixed at configure time: passing
/// `--prefix` to `cmake --install` was silently ignored here and the install
/// fell back to `C:/Program Files (x86)`, which needs administrator rights.
fn prefix_flag(native: &Path) -> String {
    format!(
        "-DCMAKE_INSTALL_PREFIX={}",
        native.display().to_string().replace('\\', "/")
    )
}

fn build_libarchive(cmake: &str, manifest: &Path, out: &Path, zlib: &Path, lzma: &Path) -> PathBuf {
    let source = manifest.join("third_party").join("libarchive");
    let build = out.join("libarchive-build");

    // Both codecs install their headers into one shared native prefix, so a
    // single include directory serves them. Deriving this from a library's
    // own location instead would point at a build directory that never
    // contains them, which is exactly how the first attempt failed on a
    // clean configure.
    let native_include = out.join("native").join("include");

    configure(
        cmake,
        &source,
        &build,
        &[
            "-DBUILD_SHARED_LIBS=OFF",
            "-DCMAKE_BUILD_TYPE=Release",
            // Everything below is switched off on purpose (§3): a format Toss
            // does not use still has to be configured, compiled and audited.
            // Enabling a format because libarchive happens to offer it is
            // precisely what the feature-admission test forbids (§37).
            "-DENABLE_TEST=OFF",
            "-DENABLE_TAR=OFF",
            "-DENABLE_CPIO=OFF",
            "-DENABLE_CAT=OFF",
            "-DENABLE_UNZIP=OFF",
            "-DENABLE_EXPAT=OFF",
            "-DENABLE_LIBXML2=OFF",
            "-DENABLE_WIN32_XMLLITE=OFF",
            "-DENABLE_OPENSSL=OFF",
            "-DENABLE_MBEDTLS=OFF",
            "-DENABLE_Nettle=OFF",
            "-DENABLE_CNG=OFF",
            "-DENABLE_ACL=OFF",
            "-DENABLE_XATTR=OFF",
            "-DENABLE_ICONV=OFF",
            "-DENABLE_LZO=OFF",
            "-DENABLE_LIBB2=OFF",
            "-DENABLE_LZ4=OFF",
            "-DENABLE_PCREPOSIX=OFF",
            "-DENABLE_PCRE2POSIX=OFF",
            "-DENABLE_BZip2=OFF",
            "-DENABLE_ZSTD=OFF",
            // Left ON on purpose. libarchive's CMakeLists spells the disabled
            // branch as a FATAL_ERROR saying libgcc not found — twice, at lines
            // 1334 and 1396 — so turning it off fails the configure.
            "-DENABLE_LIBGCC=ON",
            // The two codecs this milestone actually needs (§18.1): Deflate
            // for ZIP entries, LZMA/LZMA2 for 7z entries. Pointed at the
            // vendored static libraries so no import library and no DLL is
            // ever pulled in (§44).
            "-DENABLE_ZLIB=ON",
            "-DENABLE_LZMA=ON",
            &flag("ZLIB_INCLUDE_DIR", &native_include),
            &flag("ZLIB_LIBRARY", zlib),
            &flag("LIBLZMA_INCLUDE_DIR", &native_include),
            &flag("LIBLZMA_LIBRARY", lzma),
        ],
    );
    target(cmake, &build, "archive_static");

    locate(
        &build,
        &[
            "libarchive/Release/archive.lib",
            "libarchive/archive.lib",
            "libarchive/libarchive.a",
            "archive.lib",
        ],
    )
}

fn configure(cmake: &str, source: &Path, build: &Path, options: &[&str]) {
    let mut command = Command::new(cmake);
    command.arg("-S").arg(source).arg("-B").arg(build);
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        command.arg("-DCMAKE_POLICY_DEFAULT_CMP0091=NEW");
        command.arg(format!("-DCMAKE_MSVC_RUNTIME_LIBRARY={}", msvc_runtime()));
        // libarchive also has an older runtime-selection helper; keep its
        // switch consistent with CMake's runtime property, without editing
        // the vendored source or imposing that option on other projects.
        if source.file_name().is_some_and(|name| name == "libarchive") {
            command.arg(if msvc_runtime() == "MultiThreaded" {
                "-DMSVC_USE_STATIC_CRT=ON"
            } else {
                "-DMSVC_USE_STATIC_CRT=OFF"
            });
        }
    } else {
        // Rust links a position-independent executable, so every static
        // archive linked into it must be PIC. Some distributions' compilers
        // (Ubuntu, Arch) default to it and others (EL8's gcc-toolset) do not;
        // the Linux release builder runs on the latter, so ask explicitly.
        command.arg("-DCMAKE_POSITION_INDEPENDENT_CODE=ON");
    }
    // CMake reads a bare backslash as an escape, so every path we hand it is
    // rewritten to forward slashes. On POSIX this is a no-op.
    for option in options {
        command.arg(option.replace('\\', "/"));
    }

    run(&mut command, "configure");
}

/// Native libraries are always built in Release, including for Rust tests.
/// Match Cargo's selected CRT so a static Rust EXE never imports a dynamic
/// C heap through libarchive, zlib or liblzma.
fn msvc_runtime() -> &'static str {
    if env::var("CARGO_CFG_TARGET_FEATURE")
        .unwrap_or_default()
        .split(',')
        .any(|feature| feature == "crt-static")
    {
        "MultiThreaded"
    } else {
        "MultiThreadedDLL"
    }
}

fn target(cmake: &str, build: &Path, name: &str) {
    let mut command = Command::new(cmake);
    command
        .arg("--build")
        .arg(build)
        .arg("--config")
        .arg("Release")
        .arg("--target")
        .arg(name);

    run(&mut command, name);
}

/// Build every target a project defines.
///
/// Used for the two codec libraries rather than naming one target, because
/// their install rules refer to more than what a single target produces.
fn build_all(cmake: &str, build: &Path, stage: &str) {
    let mut command = Command::new(cmake);
    command
        .arg("--build")
        .arg(build)
        .arg("--config")
        .arg("Release");

    run(&mut command, &format!("{stage} build"));
}

/// Copy headers and libraries into the shared prefix fixed at configure time.
///
/// This is what makes `zconf.h` and `lzma.h` reachable: they are generated
/// during the build, so they exist only after an install.
fn install(cmake: &str, build: &Path, stage: &str) {
    let mut command = Command::new(cmake);
    command
        .arg("--install")
        .arg(build)
        .arg("--config")
        .arg("Release");

    run(&mut command, &format!("{stage} install"));
}

/// Find a library inside the shared native prefix.
fn locate_in(native: &Path, names: &[&str]) -> PathBuf {
    for directory in ["lib", "lib64", ""] {
        for name in names {
            let path = if directory.is_empty() {
                native.join(name)
            } else {
                native.join(directory).join(name)
            };
            if path.is_file() {
                return path;
            }
        }
    }

    panic!(
        "\n\nA vendored library installed but no static library was found in {}.\n\
         Looked for: {}\n",
        native.display(),
        names.join(", ")
    );
}

/// Find a built library wherever the generator chose to put it.
///
/// Visual Studio writes `<build>/Release/foo.lib` while Ninja and Makefiles
/// write `<build>/foo.lib`, and hard-coding either would break the other CI
/// leg. Callers may pass nested paths for targets that live in a subdirectory.
fn locate(build: &Path, candidates: &[&str]) -> PathBuf {
    for candidate in candidates {
        for directory in [
            build.join("Release"),
            build.to_path_buf(),
            build.join("libarchive").join("Release"),
            build.join("libarchive"),
        ] {
            let path = directory.join(candidate);
            if path.is_file() {
                return path;
            }
            // POSIX static libraries carry a `lib` prefix and a `.a` suffix.
            let name = Path::new(candidate)
                .file_name()
                .expect("a candidate has a file name")
                .to_string_lossy();
            if let Some(stem) = name.strip_suffix(".lib") {
                let path = directory.join(format!("lib{stem}.a"));
                if path.is_file() {
                    return path;
                }
            }
        }
    }

    panic!(
        "\n\nA vendored library built but no static library was found. Looked for:\n{}\n",
        candidates
            .iter()
            .map(|name| format!("  {name}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn flag(name: &str, value: &Path) -> String {
    format!(
        "-D{name}={}",
        value.display().to_string().replace('\\', "/")
    )
}
