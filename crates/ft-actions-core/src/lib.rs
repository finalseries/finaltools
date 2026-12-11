//! Built-in actions and content awareness that need no operating-system call (`specs/03-actions.md`).
//!
//! The caller gathers what the user has in front of them into a [`content::Context`]; [`offer::offer`] turns
//! it into the content actions to show, each carrying everything its execution needs. Named actions live in
//! [`registry::NAMED`]; only [`registry::Named`] can be pinned, recent or learned (REQ-305).
#![forbid(unsafe_code)]

pub mod action;
pub mod content;
pub mod offer;
pub mod recognize;
pub mod registry;
pub mod search;
pub mod settings;
pub mod terminal;
pub mod tools;

/// Whether `text` is one line (REQ-316, REQ-318, REQ-333): it holds none of LF, VT, FF, CR, NEL, LINE
/// SEPARATOR and PARAGRAPH SEPARATOR.
pub(crate) fn is_one_line(text: &str) -> bool {
    !text.contains(['\n', '\u{b}', '\u{c}', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
}
