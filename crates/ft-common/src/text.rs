//! Text folding for REQ-41 and the parsed query.

/// Full-width letters and digits (U+FF10..U+FF19, U+FF21..U+FF3A, U+FF41..U+FF5A) become their ASCII forms.
/// Nothing else is mapped: symbols keep their own width and match only as written (REQ-49).
pub fn full_width_to_ascii(c: char) -> char {
    match c {
        '\u{FF10}'..='\u{FF19}' | '\u{FF21}'..='\u{FF3A}' | '\u{FF41}'..='\u{FF5A}' => {
            char::from_u32(c as u32 - 0xFEE0).unwrap_or(c)
        }
        _ => c,
    }
}

/// Appends the folded form of `c`: the full-width mapping, then lower case (which can yield several chars).
pub fn fold_into(c: char, out: &mut Vec<char>) {
    out.extend(full_width_to_ascii(c).to_lowercase());
}

/// A query after REQ-41 folding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    /// Folded, with every white space removed (REQ-48 "or the other way round"). What the matcher consumes.
    pub chars: Box<[char]>,
    /// Folded, with leading and trailing white space removed. Compared with a folded name for an exact match.
    pub trimmed: Box<[char]>,
    /// `chars` as a string: the history key and the needle of the literal search.
    pub key: Box<str>,
}

impl Query {
    /// `None` when nothing is left after folding and trimming (REQ-41, REQ-61).
    pub fn parse(raw: &str) -> Option<Query> {
        let mut folded = Vec::with_capacity(raw.len());
        for c in raw.chars() {
            fold_into(c, &mut folded);
        }
        let start = folded.iter().position(|c| !c.is_whitespace())?;
        let end = folded.iter().rposition(|c| !c.is_whitespace()).map_or(start, |e| e + 1);
        let trimmed: Box<[char]> = folded[start..end].into();
        let chars: Box<[char]> = trimmed.iter().copied().filter(|c| !c.is_whitespace()).collect();
        let key = chars.iter().collect::<String>().into_boxed_str();
        Some(Query { chars, trimmed, key })
    }
}
