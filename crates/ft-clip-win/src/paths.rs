//! What the paths of a file list are, read on the engine thread, never on the clipboard thread.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use ft_clip_core::content::PathKind;

/// The declared time within which a copied path's kind must be read (REQ-216; plan 3: 500 ms off the clipboard
/// thread).
pub const KIND_DEADLINE: Duration = Duration::from_millis(500);

/// REQ-216: the kind of each path at copy time. A path that does not exist, or whose kind is not read within
/// `deadline` (a network location that does not answer, say), is `Unknown`. The reads run on a helper thread
/// that is left behind if it does not finish in time.
pub(crate) fn kinds(paths: &[String], deadline: Duration) -> Vec<PathKind> {
    let mut out = vec![PathKind::Unknown; paths.len()];
    if paths.is_empty() {
        return out;
    }
    let (tx, rx) = mpsc::channel();
    let list = paths.to_vec();
    let spawned = std::thread::Builder::new().name("clip-paths".into()).spawn(move || {
        for (i, p) in list.iter().enumerate() {
            if tx.send((i, kind_of(p))).is_err() {
                return;
            }
        }
    });
    if spawned.is_err() {
        return out;
    }
    let end = Instant::now() + deadline;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok((i, k)) => out[i] = k,
            Err(_) => break,
        }
    }
    out
}

fn kind_of(path: &str) -> PathKind {
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => PathKind::Folder,
        Ok(_) => PathKind::File,
        Err(_) => PathKind::Unknown,
    }
}

/// REQ-245: whether each path exists at the moment of a take.
pub(crate) fn exist(paths: &[String]) -> Vec<bool> {
    paths.iter().map(|p| std::fs::metadata(p).is_ok()).collect()
}
