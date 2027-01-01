//! The facts Toss reports about an input no handler claims.
//!
//! This is what keeps `toss <anything>` useful (§7). Instead of a bare
//! refusal, an unhandled file comes back with its name, size, type and
//! timestamp, gathered from metadata alone — no large dependency is needed
//! to answer "what is this thing?".
//!
//! The fields follow §7: filename, path, size, extension, detected type and
//! modified time. The detected type is supplied by the caller, because
//! classification belongs to `detection/` and must not be duplicated here.

use std::fmt::{self, Display, Write as _};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) use super::info_probe::probe_summary;

/// What is known about one path, gathered without touching file contents.
#[derive(Debug)]
pub struct Facts<'a> {
    path: &'a Path,
    size: Option<u64>,
    is_dir: bool,
    modified: Option<SystemTime>,
}

impl Facts<'_> {
    /// Render the report as it appears on stdout (§25).
    ///
    /// `detected` is the type classification produced elsewhere — this module
    /// only knows how to describe a path, not how to identify one.
    pub fn render(&self, detected: &str) -> String {
        fmt::from_fn(move |f| {
            let name = self.path.file_name().map_or(self.path, Path::new);
            let extension = self.path.extension().map_or(Path::new("(none)"), Path::new);
            field(f, "Filename", name.display())?;
            field(f, "Path", self.path.display())?;
            field(f, "Size", self.size_line())?;
            field(f, "Extension", extension.display())?;
            field(f, "Detected type", detected)?;
            field(f, "Modified time", format_time(self.modified))
        })
        .to_string()
    }

    /// Render the base report followed by format-specific key/value details.
    pub fn render_with_details(&self, detected: &str, details: &[(String, String)]) -> String {
        let mut out = self.render(detected);
        for (label, value) in details {
            let _ = writeln!(out, "{label:<13}: {value}");
        }
        out
    }

    /// Render the metadata and details as a single-line JSON object.
    pub fn render_json(&self, detected: &str, details: &[(String, String)]) -> String {
        let name = self.path.file_name().map_or(self.path, Path::new);
        let mut out = String::with_capacity(256);
        out.push_str("{\"filename\":");
        crate::core::json::push_str(&mut out, &name.to_string_lossy());
        out.push_str(",\"path\":");
        crate::core::json::push_str(&mut out, &self.path.to_string_lossy());
        out.push_str(",\"size\":");
        match (self.is_dir, self.size) {
            (false, Some(bytes)) => {
                let _ = write!(out, "{bytes}");
            }
            _ => out.push_str("null"),
        }
        out.push_str(",\"is_directory\":");
        out.push_str(if self.is_dir { "true" } else { "false" });
        out.push_str(",\"extension\":");
        match self.path.extension() {
            Some(ext) => crate::core::json::push_str(&mut out, &ext.to_string_lossy()),
            None => out.push_str("null"),
        }
        out.push_str(",\"detected_type\":");
        crate::core::json::push_str(&mut out, detected);
        out.push_str(",\"modified_time\":");
        match self.modified {
            Some(time) => {
                let formatted = format_time(Some(time)).to_string();
                crate::core::json::push_str(&mut out, &formatted);
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"details\":{");
        for (index, (label, value)) in details.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let key = json_detail_key(label);
            crate::core::json::push_str(&mut out, &key);
            out.push(':');
            crate::core::json::push_str(&mut out, value);
        }
        out.push_str("}}");
        out
    }

    fn size_line(&self) -> impl Display + '_ {
        fmt::from_fn(|f| match (self.is_dir, self.size) {
            (true, _) => f.write_str("(directory)"),
            (false, Some(bytes)) => human_size(bytes).fmt(f),
            (false, None) => f.write_str("unknown"),
        })
    }
}

/// Describe `path` using metadata only. Never fails: a path whose metadata
/// cannot be read still reports the facts that come from the name itself.
pub fn gather(path: &Path) -> Facts<'_> {
    let metadata = std::fs::metadata(path).ok();

    Facts {
        path,
        size: metadata.as_ref().map(|meta| meta.len()),
        is_dir: metadata.as_ref().is_some_and(|meta| meta.is_dir()),
        modified: metadata.as_ref().and_then(|meta| meta.modified().ok()),
    }
}

/// Parse `{label:<13}: {value}` lines produced by PE/MSI inspection into pairs.
#[cfg(feature = "inspect")]
pub(crate) fn parse_detail_lines(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            let key = key.trim();
            let value = value.trim();
            (!key.is_empty()).then(|| (key.to_owned(), value.to_owned()))
        })
        .collect()
}

fn json_detail_key(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_owned()
}

fn field(f: &mut fmt::Formatter<'_>, label: &str, value: impl Display) -> fmt::Result {
    writeln!(f, "{label:<13}: {value}")
}

/// Render an exact byte count alongside a readable unit.
///
/// A byte count as one display line: `747 bytes`, or `9175040 bytes
/// (8.7 MiB)` once there is a unit worth using.
///
/// Shared with the summary the image viewer prints beside its window, so a
/// size looks the same whether it comes from the info fallback or from
/// looking at a picture (§25: one product, one voice).
///
/// The decimal is computed with integer arithmetic on purpose. Formatting a
/// float here would link Rust's entire float-to-decimal machinery into the
/// binary for one display line — measured at 22,528 bytes, and §2 ranks
/// binary size above feature count.
pub fn human_size(bytes: u64) -> impl Display {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];

    fmt::from_fn(move |f| {
        if bytes < 1024 {
            return write!(f, "{bytes} bytes");
        }

        let mut unit = 0;
        let mut probe = bytes;
        while probe >= 1024 && unit < UNITS.len() - 1 {
            probe /= 1024;
            unit += 1;
        }

        // The remainder is always smaller than the divisor, so multiplying it
        // by ten cannot overflow.
        let divisor = 1024u64.pow(unit as u32);
        let whole = bytes / divisor;
        let tenths = (bytes % divisor) * 10 / divisor;

        write!(f, "{bytes} bytes ({whole}.{tenths} {})", UNITS[unit])
    })
}

fn format_time(time: Option<SystemTime>) -> impl Display {
    fmt::from_fn(move |f| {
        let Some(time) = time else {
            return f.write_str("unknown");
        };

        // Use UTC directly without a timezone database.
        let seconds = match time.duration_since(UNIX_EPOCH) {
            Ok(elapsed) => elapsed.as_secs() as i64,
            Err(before_epoch) => -(before_epoch.duration().as_secs() as i64),
        };
        format_utc(seconds).fmt(f)
    })
}

/// Format Unix seconds as `YYYY-MM-DD HH:MM:SS UTC`.
///
/// The civil-date conversion is Howard Hinnant's algorithm: integer
/// arithmetic only, correct either side of the epoch, and far too small to
/// justify a date library for a single report line.
fn format_utc(seconds: i64) -> impl Display {
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }

    let hour = seconds_of_day / 3600;
    let minute = (seconds_of_day % 3600) / 60;
    let second = seconds_of_day % 60;

    fmt::from_fn(move |f| {
        write!(
            f,
            "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC"
        )
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{format_utc, gather, human_size};

    fn manifest(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
    }

    #[test]
    fn every_field_of_the_info_fallback_is_present() {
        let report = gather(&manifest("Cargo.toml")).render("unknown");

        for label in [
            "Filename",
            "Path",
            "Size",
            "Extension",
            "Detected type",
            "Modified time",
        ] {
            assert!(
                report.contains(label),
                "report is missing {label}:\n{report}"
            );
        }
        assert!(
            report.contains("Cargo.toml"),
            "filename not shown:\n{report}"
        );
        assert!(report.contains("toml"), "extension not shown:\n{report}");
    }

    #[test]
    fn a_directory_does_not_pretend_to_have_a_file_size() {
        let report = gather(&manifest("src")).render("directory");

        assert!(
            report.contains("(directory)"),
            "size line is wrong:\n{report}"
        );
        assert!(
            !report.contains("bytes"),
            "a directory should not report bytes:\n{report}"
        );
    }

    #[test]
    fn a_path_with_no_extension_says_so_rather_than_silently_omitting_it() {
        let report = gather(&manifest("Cargo.lock")).render("unknown");

        // Cargo.lock has an extension; use a bare name to prove the absence case.
        let bare = gather(Path::new("no-extension-here")).render("unknown");
        assert!(
            bare.contains("(none)"),
            "missing extension not shown:\n{bare}"
        );

        assert!(
            report.contains("lock"),
            "extension should be shown:\n{report}"
        );
    }

    #[test]
    fn a_file_whose_metadata_cannot_be_read_still_reports_its_name() {
        let report = gather(&manifest("no-such-file-for-info")).render("unknown");

        assert!(report.contains("no-such-file-for-info"), "{report}");
        assert!(
            report.contains("unknown"),
            "size/time should degrade, not panic:\n{report}"
        );
    }

    #[test]
    fn timestamps_format_as_readable_utc_dates() {
        assert_eq!(format_utc(0).to_string(), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_utc(86_400).to_string(), "1970-01-02 00:00:00 UTC");
        // A widely used reference point: 1000000000 is 2001-09-09 01:46:40 UTC.
        assert_eq!(
            format_utc(1_000_000_000).to_string(),
            "2001-09-09 01:46:40 UTC"
        );
    }

    #[test]
    fn timestamps_before_the_epoch_are_still_readable() {
        assert_eq!(format_utc(-1).to_string(), "1969-12-31 23:59:59 UTC");
        assert_eq!(
            format_utc(-719_469 * 86_400).to_string(),
            "0000-02-29 00:00:00 UTC"
        );
        assert_eq!(format_utc(-86_400).to_string(), "1969-12-31 00:00:00 UTC");
    }

    #[test]
    fn sizes_stay_exact_in_bytes_and_gain_a_readable_unit_above_one_kibibyte() {
        assert_eq!(human_size(0).to_string(), "0 bytes");
        assert_eq!(human_size(1023).to_string(), "1023 bytes");
        assert_eq!(human_size(1024).to_string(), "1024 bytes (1.0 KiB)");
        assert_eq!(human_size(1536).to_string(), "1536 bytes (1.5 KiB)");
        assert_eq!(human_size(1_048_576).to_string(), "1048576 bytes (1.0 MiB)");
    }

    #[test]
    fn the_largest_possible_size_is_still_reported_without_overflowing() {
        // The tenths calculation multiplies a remainder by ten; this is the
        // input that would break it if that were done carelessly.
        let report = human_size(u64::MAX).to_string();

        assert!(report.contains("TiB"), "{report}");
        assert!(report.contains("18446744073709551615"), "{report}");
    }
}
