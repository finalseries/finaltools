//! A name analysed once for the matcher: its folded text and its characters with their classes.

use crate::reading::{analyse, HanReadings};
use crate::text::fold_into;
use unicode_general_category::get_general_category;

/// The class of a displayed character after REQ-41 folding. The classes are the lead's ruling on the third
/// review, applying the code owner's answers and the principle that what no requirement states does not match;
/// the code owner confirmed them on 2026-12-04.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Class {
    /// A Han character; `readings` is `None` when the reading data has none for it.
    Han(Option<HanReadings>),
    /// An English letter: `A` to `Z`, `a` to `z` or one of their full-width forms, judged on the character as
    /// written in N (REQ-81, REQ-91). A letter of another
    /// script, a Latin letter with a diacritic, or a character that only folds to `a` to `z`, such as the Kelvin
    /// sign (U+212A), is not one; nor is the long s (U+017F).
    English,
    /// `0` to `9` once folded. Other numeric characters (fractions, circled numbers, other scripts' numerals)
    /// are not digits.
    Digit,
    /// Unicode punctuation or a Unicode symbol: passed over by initials and readings. (White space is passed
    /// over too, and is not kept as a character.)
    Skip,
    /// Anything else: other letters and numbers, combining marks, format and control characters, unassigned
    /// code points. Neither a word character nor passed over: initials and readings stop at it.
    Other,
}

/// One displayed character that is not white space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ch {
    /// Index of the displayed character (Unicode scalar value).
    pub src: u32,
    /// The folded form (REQ-41); several characters for some letters.
    pub folded: Box<[char]>,
    pub class: Class,
    /// An English letter or a digit that starts a word: its previous displayed character is not an English
    /// letter or a digit, or, inside one run of them, it is an upper-case letter after a lower-case one, or a
    /// letter after a digit or a digit after a letter (the code owner's answer of 2026-12-04). Upper case after
    /// upper case is not.
    pub word_start: bool,
}

impl Ch {
    pub fn is_han(&self) -> bool {
        matches!(self.class, Class::Han(_))
    }
    /// An English letter or a digit.
    pub fn is_word(&self) -> bool {
        matches!(self.class, Class::English | Class::Digit)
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
    /// Han text and an English letter or digit both present: a name the mixed form (REQ-46) can match. Kept
    /// in the struct's padding, so it adds no bytes.
    pub mixed: bool,
}

fn is_han_char(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3134F)
}

/// `A` to `Z`, `a` to `z`, or their full-width forms (U+FF21..U+FF3A, U+FF41..U+FF5A), as written.
fn is_english_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, '\u{FF21}'..='\u{FF3A}' | '\u{FF41}'..='\u{FF5A}')
}

/// The class of `c`, whose folded form is `folded` and whose reading is `han`.
fn class_of(c: char, folded: &[char], han: Option<HanReadings>) -> Class {
    if han.is_some() || is_han_char(c) {
        return Class::Han(han);
    }
    match folded {
        _ if is_english_letter(c) => Class::English,
        [f] if f.is_ascii_digit() => Class::Digit,
        _ => match get_general_category(c).abbreviation().as_bytes()[0] {
            b'P' | b'S' => Class::Skip,
            _ => Class::Other,
        },
    }
}

/// The folded text of `display` with every white space removed: [`IndexedName::flat`] built alone, with the
/// same steps as [`IndexedName::new`] (REQ-41 folding, white space judged on the character as written). The
/// literal form (REQ-42, REQ-48) searches this text, so a name too long to index whole can still be searched
/// literally.
pub fn flat(display: &str) -> String {
    let mut flat = String::with_capacity(display.len());
    let mut buf = Vec::new();
    for c in display.chars() {
        if c.is_whitespace() {
            continue;
        }
        buf.clear();
        fold_into(c, &mut buf);
        flat.extend(buf.iter());
    }
    flat
}

impl IndexedName {
    pub fn new(display: &str) -> IndexedName {
        let chars: Vec<char> = display.chars().collect();
        let mut han = analyse(&chars);
        let mut folded = Vec::with_capacity(chars.len());
        let mut flat = String::with_capacity(display.len());
        let mut flat_src = Vec::with_capacity(chars.len());
        let mut out: Vec<Ch> = Vec::with_capacity(chars.len());
        let mut buf = Vec::new();
        // The previous displayed character, when it was an English letter or a digit.
        let mut prev_word: Option<(char, bool)> = None;
        for (i, &c) in chars.iter().enumerate() {
            buf.clear();
            fold_into(c, &mut buf);
            folded.extend_from_slice(&buf);
            if c.is_whitespace() {
                prev_word = None;
                continue;
            }
            let src = i as u32;
            for &f in &buf {
                flat.push(f);
                flat_src.push(src);
            }
            let class = class_of(c, &buf, han[i].take());
            let digit = class == Class::Digit;
            let word = matches!(class, Class::English | Class::Digit);
            let word_start = word
                && match prev_word {
                    None => true,
                    Some((p, p_digit)) => (p.is_lowercase() && c.is_uppercase()) || p_digit != digit,
                };
            prev_word = word.then_some((c, digit));
            out.push(Ch { src, folded: buf.as_slice().into(), class, word_start });
        }
        IndexedName {
            display: display.into(),
            char_count: chars.len() as u32,
            folded: folded.into(),
            flat: flat.into(),
            flat_src: flat_src.into(),
            mixed: out.iter().any(Ch::is_han) && out.iter().any(Ch::is_word),
            chars: out.into(),
        }
    }
}
