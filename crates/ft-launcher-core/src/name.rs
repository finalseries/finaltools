//! A name analysed once into match units.

use crate::reading::{analyse, Basis};
use crate::text::fold_into;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A folded non-Han character.
    Lit(char),
    /// A Han character with its readings.
    Han { ch: char, syllables: Box<[&'static str]>, common: Option<usize>, basis: Basis },
    /// White space; a match may skip it (REQ-48).
    Sep,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub kind: Kind,
    /// Index of the displayed character (Unicode scalar value) this unit came from.
    pub src: u32,
    /// Starts an English word under the determined rules: first unit, after white space or punctuation, or
    /// at a change between Han and non-Han text. Every Han unit is also a word start for the initials jump.
    pub word_start: bool,
    /// A lower-to-upper or letter-digit change inside a run of letters. Not a word start; used only by the
    /// probe for that open question.
    pub case_start: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedName {
    pub display: Box<str>,
    pub units: Box<[Unit]>,
    /// The folded display text, inner white space kept. Equal to a query's `trimmed` means an exact match.
    pub folded: Box<[char]>,
    /// Index of the first unit that is not white space (`units.len()` when there is none).
    pub first: usize,
    pub char_count: u32,
}

impl IndexedName {
    pub fn new(display: &str) -> IndexedName {
        let chars: Vec<char> = display.chars().collect();
        let han = analyse(&chars);
        let mut units = Vec::with_capacity(chars.len());
        let mut folded = Vec::with_capacity(chars.len());
        let mut buf = Vec::new();
        for (i, &c) in chars.iter().enumerate() {
            fold_into(c, &mut folded);
            let src = i as u32;
            if let Some(h) = &han[i] {
                units.push(Unit {
                    kind: Kind::Han { ch: c, syllables: h.syllables.clone(), common: h.common, basis: h.basis },
                    src,
                    word_start: true,
                    case_start: false,
                });
                continue;
            }
            buf.clear();
            fold_into(c, &mut buf);
            if buf.iter().all(|f| f.is_whitespace()) {
                units.push(Unit { kind: Kind::Sep, src, word_start: false, case_start: false });
                continue;
            }
            let prev = if i == 0 { None } else { Some((chars[i - 1], han[i - 1].is_some())) };
            let word_start = match prev {
                None => true,
                Some((_, true)) => true,
                Some((p, false)) => p.is_whitespace() || p == '\u{3000}' || !p.is_alphanumeric(),
            };
            let case_start = match prev {
                Some((p, false)) if p.is_alphanumeric() && !word_start => {
                    (p.is_lowercase() && c.is_uppercase())
                        || (p.is_alphabetic() && c.is_numeric())
                        || (p.is_numeric() && c.is_alphabetic())
                }
                _ => false,
            };
            for (k, &f) in buf.iter().enumerate() {
                units.push(Unit { kind: Kind::Lit(f), src, word_start: word_start && k == 0, case_start: case_start && k == 0 });
            }
        }
        let first = units.iter().position(|u| u.kind != Kind::Sep).unwrap_or(units.len());
        IndexedName {
            display: display.into(),
            units: units.into(),
            folded: folded.into(),
            first,
            char_count: chars.len() as u32,
        }
    }
}
