//! Which scanned shortcuts enter the catalog (REQ-21, REQ-22). The rules are this implementation's own and
//! are tested against the 4.2 vectors. A display name alone never drops an item (SRC-14).

use crate::pathkey::{extension, stem};

/// Schemes of web links. Internet shortcuts with these are not apps (REQ-21, SRC-06, SRC-08).
const WEB_SCHEMES: &[&str] = &["http", "https", "ftp"];

/// Targets that are help or documentation files, not programs (SRC-05).
const DOCUMENT_EXTENSIONS: &[&str] = &["chm", "hlp", "txt", "pdf", "htm", "html", "rtf", "md", "doc", "docx", "url"];

/// The scheme of a URL, lower case, or `None` when it has none.
pub fn scheme(url: &str) -> Option<String> {
    let colon = url.find(':')?;
    let s = &url[..colon];
    let ok = !s.is_empty()
        && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    ok.then(|| s.to_ascii_lowercase())
}

/// An Internet shortcut is kept when its link uses a scheme that some local app handles and that is not a
/// web scheme.
pub fn keep_url(url: &str, scheme_has_handler: bool) -> bool {
    match scheme(url) {
        Some(s) => scheme_has_handler && !WEB_SCHEMES.contains(&s.as_str()),
        None => false,
    }
}

/// A shortcut to a file is kept unless its target is an uninstaller, a document, or a web address.
pub fn keep_shortcut(target: &str, arguments: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    if let Some(s) = scheme(target) {
        if s.len() > 1 && WEB_SCHEMES.contains(&s.as_str()) {
            return false;
        }
    }
    let stem = stem(target);
    if stem.starts_with("unins") {
        return false;
    }
    let args: Vec<String> = arguments
        .split_whitespace()
        .map(|a| a.trim_start_matches(['-', '/']).to_ascii_lowercase())
        .collect();
    if args.iter().any(|a| a == "uninstall") {
        return false;
    }
    if stem == "msiexec" && args.iter().any(|a| a == "x" || a.starts_with("x{")) {
        return false;
    }
    if let Some(ext) = extension(target) {
        if DOCUMENT_EXTENSIONS.contains(&ext.as_str()) {
            return false;
        }
    }
    true
}
