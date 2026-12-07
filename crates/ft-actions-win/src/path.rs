//! A go-to-path text made into the path the system is asked about (REQ-318, REQ-319), by text alone: `/` becomes
//! `\`, then `.`, `..` and doubled separators are resolved. The shell refuses all of those, while the file system
//! accepts them, so a path is normalized before anything sees it. Only an absolute path comes out: a drive and its
//! separator, or `\\host\share`. Nothing here resolves against the working directory.

/// Where an expanded path points.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// `X:\…`. A mapped drive letter counts as local.
    Local(String),
    /// `\\host\share\…`: never read by this process (SAFE-304).
    Network(String),
}

/// The normal form of an expanded path, or `None` when it is not absolute or cannot name anything.
pub(crate) fn place(expanded: &str) -> Option<Place> {
    let path = expanded.replace('/', "\\");
    if let Some(rest) = path.strip_prefix(r"\\") {
        // No path holds a quote or a control character; a quote could also end the argument Explorer gets.
        if rest.chars().any(|c| c == '"' || c.is_control()) {
            return None;
        }
        let mut parts = rest.split('\\').filter(|p| !p.is_empty());
        let (host, share) = (parts.next()?, parts.next()?);
        if [host, share].iter().any(|p| matches!(*p, "." | "..")) {
            return None;
        }
        return Some(Place::Network(joined(format!(r"\\{host}\{share}"), &resolved(parts))));
    }
    let b = path.as_bytes();
    if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
        return None;
    }
    let rest = &path[2..];
    // A bare `X:` is the drive's root; `X:name` is relative to that drive's working directory.
    if !rest.is_empty() && !rest.starts_with('\\') {
        return None;
    }
    let drive = &path[..2];
    let parts = resolved(rest.split('\\').filter(|p| !p.is_empty()));
    Some(Place::Local(if parts.is_empty() { format!("{drive}\\") } else { joined(drive.to_owned(), &parts) }))
}

/// The parts after the root with `.` dropped and `..` taking the part before it away; at the root it stays there.
fn resolved<'a>(parts: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out = Vec::new();
    for p in parts {
        match p {
            "." => {}
            ".." => {
                out.pop();
            }
            _ => out.push(p),
        }
    }
    out
}

fn joined(root: String, parts: &[&str]) -> String {
    parts.iter().fold(root, |acc, p| acc + "\\" + p)
}
