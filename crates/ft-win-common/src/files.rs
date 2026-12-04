//! File helpers: a write that replaces a file whole, and setting aside a file that could not be used.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Writes `text` to a temporary file beside `path` (its extension replaced by `json.tmp`), then renames it
/// over `path`.
pub fn write_replace(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Renames `path` to `<name>.unreadable-<seconds>[-n]` and returns the new path; returns `path` itself when
/// it could not be renamed.
pub fn set_aside(path: &Path) -> PathBuf {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut n = 0;
    loop {
        let suffix = if n == 0 { format!("{name}.unreadable-{secs}") } else { format!("{name}.unreadable-{secs}-{n}") };
        let target = path.with_file_name(suffix);
        if !target.exists() {
            return match std::fs::rename(path, &target) {
                Ok(()) => target,
                Err(_) => path.to_path_buf(),
            };
        }
        n += 1;
    }
}
