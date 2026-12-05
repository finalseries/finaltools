//! What the search and the list see of an item: its search names (REQ-267), the name of a path (REQ-262),
//! the text a row shows with its marks (REQ-260, REQ-270), and the character count of a text (REQ-263).
//!
//! Text arrives as UTF-16 code units exactly as kept (REQ-220). Everything shown or searched decodes them with
//! each unpaired surrogate as one U+FFFD; nothing here changes what is kept or taken.

use std::ops::Range;

use ft_common::text::Query;

use crate::content::{Content, FilePath};

/// Units of a row's summary: the window draws at most this much of a text and cuts the rest with an ellipsis
/// mark when the line is narrower (REQ-260).
pub const SUMMARY_UNITS: usize = 96;

/// Characters a fragment keeps before the first mark when it starts inside the text (REQ-270).
pub const FRAGMENT_LEAD: usize = 8;

/// The text as it is shown and searched: each unpaired surrogate is one U+FFFD (REQ-220).
pub fn shown(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// REQ-263: characters by code point; each unpaired surrogate counts one.
pub fn char_count(units: &[u16]) -> u64 {
    char::decode_utf16(units.iter().copied()).count() as u64
}

/// The query of a search box that holds these units: unpaired surrogates become U+FFFD before matching
/// (REQ-220), then 01's REQ-41 folding and trimming. `None` is the empty query (REQ-265).
pub fn query_of_units(units: &[u16]) -> Option<Query> {
    Query::parse(&shown(units))
}

/// A carriage return, a line feed or a tab: the characters REQ-267 joins into one space in the search name.
fn is_name_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\t')
}

/// The characters a summary shows as spaces (REQ-260): its seven line breaks (CR, LF, U+000B, U+000C, U+0085,
/// U+2028, U+2029) and the tab. The five beyond CR and LF stay as they are in the search name (REQ-267).
fn is_shown_break(c: char) -> bool {
    is_name_break(c) || matches!(c, '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// REQ-267: the text with white space trimmed from both ends, each run of CRs, LFs and tabs one space.
pub fn text_name(units: &[u16]) -> String {
    let s = shown(units);
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.trim().chars() {
        if is_name_break(c) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

/// The root of a path in normal form, and the rest after it, when the path starts with one: a drive root is the
/// letter, a colon and one backslash; a share root is `\\server\share` with no backslash after it. Letter case is
/// kept as written (REQ-262). A `\\?\` prefix is not part of the root's normal form.
fn split_root(path: &str) -> Option<(String, &str)> {
    let is_sep = |c: char| c == '\\' || c == '/';
    let (p, unc_prefixed) = if let Some(rest) = strip_prefix_ci(path, r"\\?\UNC\") {
        (rest, true)
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        (rest, false)
    } else {
        (path, false)
    };
    let mut cs = p.chars();
    if !unc_prefixed {
        if let (Some(d), Some(':')) = (cs.next(), cs.next()) {
            if d.is_ascii_alphabetic() {
                let rest = &p[2..];
                return Some((format!("{d}:\\"), rest.trim_start_matches(is_sep)));
            }
        }
    }
    let body = if unc_prefixed {
        p
    } else {
        let two: String = p.chars().take(2).collect();
        if two.chars().count() == 2 && two.chars().all(is_sep) {
            &p[2..]
        } else {
            return None;
        }
    };
    let mut parts = body.splitn(3, is_sep);
    let server = parts.next().filter(|s| !s.is_empty())?;
    let share = parts.next().filter(|s| !s.is_empty())?;
    let rest = parts.next().unwrap_or("");
    Some((format!(r"\\{server}\{share}"), rest.trim_start_matches(is_sep)))
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &s[prefix.len()..])
}

/// REQ-262: the last segment of a path, its extension included; for a path with no last segment, its whole
/// root in normal form (`D:\`, `\\server\share`).
pub fn path_name(path: &str) -> String {
    let is_sep = |c: char| c == '\\' || c == '/';
    match split_root(path) {
        Some((root, rest)) => match rest.trim_end_matches(is_sep).rsplit(is_sep).next().filter(|s| !s.is_empty()) {
            Some(last) => last.to_string(),
            None => root,
        },
        None => path.trim_end_matches(is_sep).rsplit(is_sep).next().unwrap_or(path).to_string(),
    }
}

/// REQ-267: a text item has one search name, a file item one per path in path order, an image item none.
pub fn search_names(content: &Content) -> Vec<String> {
    match content {
        Content::Text(t) => vec![text_name(t.units())],
        Content::Files(f) => f.paths().iter().map(|p: &FilePath| path_name(&p.path)).collect(),
        Content::Image(_) => Vec::new(),
    }
}

/// What one row shows of an item: a piece of text with the characters to mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowText {
    pub text: String,
    /// Character ranges of `text` to mark, ascending, not touching.
    pub marks: Vec<Range<u32>>,
    /// The text continues before `text` (a fragment, REQ-270) or after it (REQ-260): draw an ellipsis mark there.
    pub cut_before: bool,
    pub cut_after: bool,
}

/// Merges ascending character indices into ranges.
fn ranges(indices: impl IntoIterator<Item = u32>) -> Vec<Range<u32>> {
    let mut out: Vec<Range<u32>> = Vec::new();
    for i in indices {
        match out.last_mut() {
            Some(r) if r.end == i => r.end = i + 1,
            Some(r) if r.end > i => {}
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// A text item's row: the summary of REQ-260, or, when the first mark lies outside it, a fragment that starts a
/// few characters before that mark (REQ-270). `marks` are character indices of the search name
/// ([`text_name`]), as the search returns them; the row's marks are the same characters.
pub fn text_row(units: &[u16], marks: &[u32]) -> RowText {
    let chars: Vec<char> = shown(units).chars().collect();
    let Some(start) = chars.iter().position(|c| !c.is_whitespace()) else {
        return RowText { text: String::new(), marks: Vec::new(), cut_before: false, cut_after: false };
    };
    let end = chars.iter().rposition(|c| !c.is_whitespace()).map_or(start, |e| e + 1);
    // The displayed character each search-name character comes from.
    let mut from = Vec::with_capacity(end - start);
    for i in start..end {
        if !(is_name_break(chars[i]) && i > start && is_name_break(chars[i - 1])) {
            from.push(i);
        }
    }
    let mut shown_marks: Vec<usize> = marks.iter().filter_map(|&m| from.get(m as usize).copied()).collect();
    shown_marks.sort_unstable();
    let first = shown_marks.first().copied();
    let summary = window(&chars, start);
    let at = match first {
        Some(f) if f >= summary.end => {
            // Back a few characters, never into the middle of a line break written as CR LF.
            let mut s = f.saturating_sub(FRAGMENT_LEAD).max(start);
            if s > start && chars[s] == '\n' && chars[s - 1] == '\r' {
                s -= 1;
            }
            window(&chars, s)
        }
        _ => summary,
    };
    let marks = ranges(shown_marks.iter().filter_map(|&d| at.index.get(d.checked_sub(at.start)?).copied().flatten()));
    RowText { text: at.text, marks, cut_before: at.start > start, cut_after: at.end < end }
}

/// A piece of the summary text from display index `start`: at most [`SUMMARY_UNITS`] UTF-16 units, the seven
/// line breaks and the tab shown as spaces, a CR LF pair as one space (REQ-260).
struct Window {
    start: usize,
    /// One past the last display index inside.
    end: usize,
    text: String,
    /// For each display index from `start`, its character index in `text`.
    index: Vec<Option<u32>>,
}

fn window(chars: &[char], start: usize) -> Window {
    let mut text = String::new();
    let mut index = Vec::new();
    let mut units = 0;
    let mut n = 0u32;
    let mut i = start;
    while i < chars.len() {
        let c = chars[i];
        let crlf = c == '\r' && chars.get(i + 1) == Some(&'\n');
        let shown = if is_shown_break(c) { ' ' } else { c };
        if units + shown.len_utf16() > SUMMARY_UNITS {
            break;
        }
        units += shown.len_utf16();
        text.push(shown);
        index.push(Some(n));
        if crlf {
            index.push(Some(n));
            i += 1;
        }
        n += 1;
        i += 1;
    }
    Window { start, end: i, text, index }
}

/// A file item's row (REQ-262, REQ-270): the name of the first path, or, when the search hit a later name, that
/// name with its marks. `hit` is the index of the name that hit and the characters of it to mark.
pub fn files_row(paths: &[FilePath], hit: Option<(usize, &[u32])>) -> RowText {
    let (k, marks) = hit.unwrap_or((0, &[]));
    let text = paths.get(k).map(|p| path_name(&p.path)).unwrap_or_default();
    let mut sorted = marks.to_vec();
    sorted.sort_unstable();
    RowText { text, marks: ranges(sorted), cut_before: false, cut_after: false }
}
