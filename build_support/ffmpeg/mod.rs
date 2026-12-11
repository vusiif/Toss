//! Select the target-specific FFmpeg build and check its configuration.

use std::env;
use std::fs;
use std::path::Path;

mod unix;
mod windows;

pub(super) fn build(manifest: &Path, out: &Path) {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows::build(manifest, out);
    } else {
        unix::build(manifest, out);
    }
}

/// A usable cache has every expected library and the manifest written last.
fn ffmpeg_cache_usable(cache: &Path, names: &[&str]) -> bool {
    cache.join("manifest.txt").is_file() && names.iter().all(|name| cache.join(name).is_file())
}

/// The license invariant, read from configure's own output
/// (`THIRD_PARTY_NOTICES.md` §2): GPL components off, nonfree forbidden.
fn assert_ffmpeg_license(config_h: &Path) {
    let text = fs::read_to_string(config_h).unwrap_or_else(|err| {
        panic!(
            "FFmpeg configured but {} is unreadable: {err}",
            config_h.display()
        );
    });

    let gpl_on = text.contains("#define CONFIG_GPL 1");
    let nonfree_on = text.contains("#define CONFIG_NONFREE 1");
    let both_declared =
        text.contains("#define CONFIG_GPL 0") && text.contains("#define CONFIG_NONFREE 0");

    if gpl_on || nonfree_on || !both_declared {
        panic!(
            "\n\nFFmpeg's build-time license invariant failed — see\n\
             THIRD_PARTY_NOTICES.md §2:\n\n  \
             GPL components: {}  (must be off)\n  \
             nonfree:        {}  (forbidden)\n\n\
             config.h: {}\n",
            if gpl_on { "ENABLED" } else { "off" },
            if nonfree_on { "ENABLED" } else { "off" },
            config_h.display(),
        );
    }
}
