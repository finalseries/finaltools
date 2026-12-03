//! Text folding for REQ-41 and the parsed query.

/// Full-width forms U+FF01..U+FF5E become U+0021..U+007E and the ideographic space becomes a space. This is
/// the compatibility mapping of the full-width block only; nothing else is normalized.
pub fn full_width_to_ascii(c: char) -> char {
    match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        '\u{3000}' => ' ',
        _ => c,
    }
}

/// Appends the folded form of `c`: the full-width mapping, then lower case (which can yield several chars).
pub fn fold_into(c: char, out: &mut Vec<char>) {
    out.extend(full_width_to_ascii(c).to_lowercase());
}

/// The folded form of a whole string.
pub fn fold_str(s: &str) -> String {
    let mut v = Vec::with_capacity(s.len());
    for c in s.chars() {
        fold_into(c, &mut v);
    }
    v.into_iter().collect()
}

/// A query after REQ-41 folding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    /// Folded, with every white space removed (REQ-48 "or the other way round"). What the matcher consumes.
    pub chars: Box<[char]>,
    /// Folded, with leading and trailing white space removed. Compared with a folded name for an exact match.
    pub trimmed: Box<[char]>,
    /// The history key: `chars` as a string.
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
