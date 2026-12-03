//! A name analysed once for the matcher: its folded text and its characters with their classes.

use crate::reading::{analyse, HanReadings};
use crate::text::fold_into;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Class {
    /// A Han character; `readings` is `None` when the reading data has none for it.
    Han(Option<HanReadings>),
    /// A letter that is not Han.
    Letter,
    Digit,
    /// Punctuation and symbols.
    Symbol,
}

/// One displayed character that is not white space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ch {
    /// Index of the displayed character (Unicode scalar value).
    pub src: u32,
    /// The folded form (REQ-41); several characters for some letters.
    pub folded: Box<[char]>,
    pub class: Class,
    /// A letter or digit whose previous displayed character is not a letter or digit outside Han text: white
    /// space, a symbol, a Han character or nothing.
    pub word_start: bool,
    /// A lower-to-upper or letter-digit change inside a run of letters and digits. A word start only under
    /// one answer of an open question.
    pub case_start: bool,
}

impl Ch {
    pub fn is_han(&self) -> bool {
        matches!(self.class, Class::Han(_))
    }
    pub fn readings(&self) -> Option<&HanReadings> {
        match &self.class {
            Class::Han(r) => r.as_ref(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedName {
    pub display: Box<str>,
    pub char_count: u32,
    /// The folded display text, inner white space kept. Equal to a query's `trimmed` means an exact match.
    pub folded: Box<[char]>,
    /// The folded text with every white space removed: what a literal query is searched in (REQ-42, REQ-48).
    pub flat: Box<str>,
    /// For each character of `flat`, the displayed character it came from.
    pub flat_src: Box<[u32]>,
    /// The characters that are not white space, in order.
    pub chars: Box<[Ch]>,
}

fn is_han_char(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3134F)
}

impl IndexedName {
    pub fn new(display: &str) -> IndexedName {
        let chars: Vec<char> = display.chars().collect();
        let han = analyse(&chars);
        let mut folded = Vec::with_capacity(chars.len());
        let mut flat = String::with_capacity(display.len());
        let mut flat_src = Vec::with_capacity(chars.len());
        let mut out = Vec::with_capacity(chars.len());
        let mut buf = Vec::new();
        let is_alnum = |i: usize| !is_han_char(chars[i]) && han[i].is_none() && chars[i].is_alphanumeric();
        for (i, &c) in chars.iter().enumerate() {
            buf.clear();
            fold_into(c, &mut buf);
            folded.extend_from_slice(&buf);
            if c.is_whitespace() {
                continue;
            }
            let src = i as u32;
            for &f in &buf {
                flat.push(f);
                flat_src.push(src);
            }
            let class = if han[i].is_some() || is_han_char(c) {
                Class::Han(han[i].clone())
            } else if c.is_alphabetic() {
                Class::Letter
            } else if c.is_numeric() {
                Class::Digit
            } else {
                Class::Symbol
            };
            let alnum = matches!(class, Class::Letter | Class::Digit);
            let prev_alnum = i > 0 && is_alnum(i - 1);
            let word_start = alnum && !prev_alnum;
            let case_start = alnum && prev_alnum && {
                let p = chars[i - 1];
                (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic())
            };
            out.push(Ch { src, folded: buf.as_slice().into(), class, word_start, case_start });
        }
        IndexedName {
            display: display.into(),
            char_count: chars.len() as u32,
            folded: folded.into(),
            flat: flat.into(),
            flat_src: flat_src.into(),
            chars: out.into(),
        }
    }

    pub fn has_han(&self) -> bool {
        self.chars.iter().any(Ch::is_han)
    }

    /// Some Han character has a reading spelled with ü.
    pub fn has_umlaut(&self) -> bool {
        self.chars.iter().any(|c| c.readings().is_some_and(|r| r.syllables.iter().any(|s| s.contains('ü'))))
    }

    pub fn has_case_start(&self) -> bool {
        self.chars.iter().any(|c| c.case_start)
    }

    pub fn has_digit(&self) -> bool {
        self.chars.iter().any(|c| c.class == Class::Digit)
    }

    /// Han text together with other text that is not white space.
    pub fn has_mixed_scripts(&self) -> bool {
        self.has_han() && self.chars.iter().any(|c| !c.is_han())
    }
}
