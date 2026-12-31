//! Content and toolchain fingerprints for the native build cache.

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

pub(super) fn feed_build_sources(state: &mut Fnv, manifest: &Path) {
    if let Ok(source) = fs::read(manifest.join("build.rs")) {
        state.feed(&source);
    }
    state.feed(tree_hash(&manifest.join("build_support")).as_bytes());
}

/// FNV-1a. std's `DefaultHasher` is explicitly unspecified across releases,
/// and a cache key that silently changes with the compiler is not a key.
pub(super) struct Fnv(u64);

impl Fnv {
    pub(super) fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub(super) fn finish(&self) -> u64 {
        self.0
    }
}

/// Content hash of a directory: each relative name and its bytes, in a
/// stable order.
///
/// Content rather than mtime, because a fresh checkout rewrites timestamps
/// while leaving the bytes identical — keying on mtime would miss every clone.
pub(super) fn tree_hash(root: &Path) -> String {
    let mut names = Vec::new();
    collect_names(root, root, &mut names);
    names.sort();

    let mut state = Fnv::new();
    for name in &names {
        state.feed(&(name.len() as u64).to_le_bytes());
        state.feed(name.as_bytes());

        let bytes = fs::read(root.join(name)).unwrap_or_default();
        state.feed(&(bytes.len() as u64).to_le_bytes());
        state.feed(&bytes);
    }

    format!("{:016x}", state.finish())
}

fn collect_names(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };

        if path.is_dir() {
            collect_names(root, &path, out);
            continue;
        }

        // Separators normalised so the hash does not depend on the platform.
        out.push(
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/"),
        );
    }
}

/// A coarse identity for the C toolchain: enough to notice a different
/// compiler or ABI generation, coarse enough not to invalidate on a patch
/// release. The libraries are C, and their ABI does not move with patches.
pub(super) fn c_toolchain_fingerprint() -> String {
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let toolsets = msvc_toolsets();
        return if toolsets.is_empty() {
            "msvc:none".to_owned()
        } else {
            format!("msvc:{}", toolsets.join(","))
        };
    }

    let Some(machine) = cc_flag("-dumpmachine") else {
        return "cc:unknown".to_owned();
    };
    let Some(version) = cc_flag("-dumpversion") else {
        return format!("cc:{machine}:unknown");
    };

    let major = version.split('.').next().unwrap_or(&version);
    format!("cc:{machine}:{major}")
}

fn cc_flag(flag: &str) -> Option<String> {
    let compiler = env::var_os("CC").unwrap_or_else(|| "cc".into());
    let output = Command::new(&compiler).arg(flag).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!value.is_empty()).then_some(value)
}

/// MSVC toolsets visible in the usual install locations.
///
/// A targeted three-level walk rather than a general search: the layout is
/// `<root>/<edition>/<year>/VC/Tools/MSVC/<toolset>`, and a full search would
/// walk the whole Visual Studio tree for four directory names.
///
/// Only the major version is kept — `14.51.36231` and `14.50.33307` are the
/// same ABI generation, and keying on the patch number would drop the cache
/// every time Visual Studio updates.
fn msvc_toolsets() -> Vec<String> {
    let mut found = Vec::new();

    for root in [
        r"C:\Program Files\Microsoft Visual Studio",
        r"C:\Program Files (x86)\Microsoft Visual Studio",
        r"C:\BuildTools",
    ] {
        let Ok(editions) = fs::read_dir(root) else {
            continue;
        };

        for edition in editions.flatten() {
            let Ok(years) = fs::read_dir(edition.path()) else {
                continue;
            };

            for year in years.flatten() {
                let tools = year.path().join("VC").join("Tools").join("MSVC");
                let Ok(toolsets) = fs::read_dir(&tools) else {
                    continue;
                };

                for toolset in toolsets.flatten() {
                    let name = toolset.file_name().to_string_lossy().into_owned();
                    let major = name.split('.').next().unwrap_or(&name).to_owned();
                    found.push(major);
                }
            }
        }
    }

    found.sort();
    found.dedup();
    found
}
