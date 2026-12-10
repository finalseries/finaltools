//! The chip's label (03's REQ-329): a short summary of what is attached, on one line.

use crate::session::Attachment;

/// How many characters of text the chip shows.
pub const TEXT_CHARS: usize = 16;
/// How many characters of the first file's name the chip shows.
pub const NAME_CHARS: usize = 24;

/// Text: its first line that is not blank, cut at [`TEXT_CHARS`]. Files: the first one's name, cut at
/// [`NAME_CHARS`], and how many there are when more than one. A cut ends in `…`.
pub fn label(a: &Attachment) -> String {
    match a {
        Attachment::Text(_) => {
            let text = a.as_text().unwrap_or_default();
            let line = text.lines().map(one_line).find(|l| !l.is_empty()).unwrap_or_default();
            cut(&line, TEXT_CHARS)
        }
        Attachment::Files(paths) => {
            let first = paths.first().map(|p| cut(&one_line(name_of(p)), NAME_CHARS)).unwrap_or_default();
            match paths.len() {
                0 | 1 => first,
                n => format!("{first} 等 {n} 项"),
            }
        }
    }
}

/// White space and control characters become single spaces; the ends are trimmed.
pub fn one_line(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The last part of a path; a drive root or a path of separators only is shown whole.
fn name_of(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(i) => &trimmed[i + 1..],
        None if trimmed.ends_with(':') || trimmed.is_empty() => path,
        None => trimmed,
    }
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n).collect();
    out.push('…');
    out
}
