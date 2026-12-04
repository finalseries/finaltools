//! Lexical identity of a Windows path (REQ-24, SRC-12): the same file written with other letter case or
//! other separators gives the same key. Pure string work; nothing on disk is read.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PathKey(Box<str>);

impl PathKey {
    pub fn from_windows_path(path: &str) -> PathKey {
        let mut p = path.replace('/', "\\");
        if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
            p = format!(r"\\{rest}");
        } else if let Some(rest) = p.strip_prefix(r"\\?\") {
            p = rest.to_string();
        }
        let unc = p.starts_with("\\\\");
        let mut parts: Vec<&str> = Vec::new();
        for c in p.split('\\') {
            match c {
                "" | "." => {}
                ".." => {
                    // Never climb above the drive or the server and share.
                    let floor = if unc { 2 } else { 1 };
                    if parts.len() > floor {
                        parts.pop();
                    }
                }
                _ => parts.push(c),
            }
        }
        let joined = parts.join("\\");
        let mut out = String::with_capacity(joined.len() + 2);
        if unc {
            out.push_str("\\\\");
        }
        for ch in joined.chars() {
            let mut up = ch.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => out.push(u),
                _ => out.push(ch),
            }
        }
        PathKey(out.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The extension of the last component, lower case, without the dot.
pub fn extension(path: &str) -> Option<String> {
    let name = path.rsplit(['\\', '/']).next()?;
    let dot = name.rfind('.')?;
    (dot + 1 < name.len()).then(|| name[dot + 1..].to_lowercase())
}

/// The last component without its extension, lower case.
pub fn stem(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let base = match name.rfind('.') {
        Some(d) if d > 0 => &name[..d],
        _ => name,
    };
    base.to_lowercase()
}

/// The last component.
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Everything before the last component, without a trailing separator. `None` for a bare name.
pub fn parent(path: &str) -> Option<&str> {
    let t = path.trim_end_matches(['\\', '/']);
    let cut = t.rfind(['\\', '/'])?;
    let p = &t[..cut];
    // Keep the separator after a drive letter: the parent of C:\x is C:\.
    if p.len() == 2 && p.ends_with(':') {
        Some(&t[..cut + 1])
    } else {
        Some(p)
    }
}
