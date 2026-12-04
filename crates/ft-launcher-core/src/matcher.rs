//! The forms through which a query matches a name (REQ-42 to REQ-49), each tried on its own, with the
//! characters to highlight (REQ-51). A name matches only through one of these forms:
//!
//! - literal: Q is a contiguous part of N, both folded and with white space removed (REQ-41, REQ-42,
//!   REQ-48, REQ-49); it may start anywhere;
//! - word initials: N starts with an English word and Q is a prefix of the initials of N's English words
//!   (REQ-43);
//! - readings: N starts with a Han character and Q is a prefix of the full readings of N's Han characters
//!   written together (REQ-44), one reading per character, any of its readings (REQ-47); a `ü` in a reading
//!   may be typed as `ü`, `v` or `u` (the code owner's answer of 2026-12-04);
//! - reading initials: the same with the first letter of each reading (REQ-45);
//! - mixed: N has Han text and English letters or digits, and Q is the whole of N with each Han run given as
//!   its full readings or as its reading initials and the other text as written (REQ-46).
//!
//! Character classes are those of [`crate::name::Class`]: initials and readings pass over punctuation,
//! symbols and white space only, and stop at anything that is neither those nor a word or Han character.
//!
//! Nothing else matches: no mixing of full readings and initials inside one Han run, no literal text after
//! word initials, no prefix of a mixed form, no symbol as a word initial, no start after the beginning of
//! N except for literal text. The work for one name is linear in its length and the query's, apart from
//! the readings, whose work is bounded by the reachable query positions per character.

use crate::name::{Ch, Class, IndexedName};
use crate::reading::HanReadings;
use crate::text::Query;

/// REQ-55 levels, best first. `InitialsFromStart` sits between the spec's prefix and inner levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Exact,
    Prefix,
    InitialsFromStart,
    Inner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Form {
    Literal,
    WordInitials,
    Readings,
    ReadingInitials,
    Mixed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub tier: Tier,
    pub form: Form,
    /// Steps through a reading that is not the character's common reading (REQ-47).
    pub alt: u16,
    /// Word-initial steps after the first.
    pub jumps: u16,
    /// Displayed-character index where the match starts.
    pub start: u32,
    /// Displayed-character indices that the match consumed, ascending, no duplicates.
    pub highlights: Vec<u32>,
}

/// Reachable query positions, each with the fewest uncommon readings that reach it; reset in time
/// proportional to what was touched.
#[derive(Default)]
struct Sparse {
    slot: Vec<Option<u16>>,
    keys: Vec<usize>,
}

impl Sparse {
    fn reset(&mut self, size: usize) {
        for &k in &self.keys {
            if let Some(s) = self.slot.get_mut(k) {
                *s = None;
            }
        }
        self.keys.clear();
        if self.slot.len() < size {
            self.slot.resize(size, None);
        }
    }
    fn relax(&mut self, k: usize, st: u16) {
        match &mut self.slot[k] {
            Some(old) => *old = (*old).min(st),
            s @ None => {
                *s = Some(st);
                self.keys.push(k);
            }
        }
    }
}

/// Reusable scratch space for matching many names.
#[derive(Default)]
pub struct Matcher {
    a: Sparse,
    b: Sparse,
}

/// A query character against a reading's character: `ü` may be typed as `ü`, `v` or `u`. Readings the
/// standard spelling writes with `u` (ju, qu, xu, yu) hold `u` in the data and are not touched.
fn eq(q: char, s: char) -> bool {
    q == s || (s == 'ü' && (q == 'v' || q == 'u'))
}

/// The cost of reading `r` with its `k`-th syllable: one for a reading other than the common one (REQ-47).
fn reading_cost(r: &HanReadings, k: usize) -> u16 {
    u16::from(r.common != k)
}

/// How many leading characters of `q` the syllable matches.
fn common_len(q: &[char], syl: &str) -> usize {
    q.iter().zip(syl.chars()).take_while(|(a, b)| eq(**a, *b)).count()
}

impl Matcher {
    pub fn new() -> Matcher {
        Matcher::default()
    }

    /// The best match of `q` on `name`: the lowest tier, then the fewest uncommon readings.
    pub fn match_name(&mut self, q: &Query, name: &IndexedName) -> Option<Match> {
        if q.chars.is_empty() || name.chars.is_empty() {
            return None;
        }
        let candidates = [
            literal(q, name),
            word_initials(q, name),
            self.readings(q, name),
            reading_initials(q, name),
            self.mixed(q, name),
        ];
        candidates.into_iter().flatten().min_by_key(|m| (m.tier, m.alt, m.jumps, m.start))
    }

    /// REQ-44: a prefix of the full readings of the Han characters from the start of N.
    fn readings(&mut self, q: &Query, name: &IndexedName) -> Option<Match> {
        let seq = han_sequence(name);
        let qc = &q.chars;
        let m = qc.len();
        let (cur, next) = (&mut self.a, &mut self.b);
        cur.reset(m + 1);
        next.reset(m + 1);
        cur.relax(0, 0);
        // (uncommon readings, last character index)
        let mut best: Option<(u16, usize)> = None;
        let offer = |st: u16, end: usize, best: &mut Option<(u16, usize)>| match best {
            Some((b, e)) => {
                if st < *b {
                    *b = st;
                    *e = end;
                }
            }
            None => *best = Some((st, end)),
        };
        for (ci, ch) in seq.iter().enumerate() {
            let Some(r) = ch.readings() else { break };
            next.reset(m + 1);
            for &i in &cur.keys {
                let Some(st) = cur.slot[i] else { continue };
                for (k, syl) in r.syllables.iter().enumerate() {
                    let sl = syl.chars().count();
                    let common = common_len(&qc[i..], syl);
                    let st2 = st.saturating_add(reading_cost(r, k));
                    if common == sl {
                        if i + sl == m {
                            offer(st2, ci, &mut best);
                        } else {
                            next.relax(i + sl, st2);
                        }
                    } else if common >= 1 && i + common == m {
                        offer(st2, ci, &mut best);
                    }
                }
            }
            std::mem::swap(cur, next);
            if cur.keys.is_empty() {
                break;
            }
        }
        let (st, end) = best?;
        Some(Match {
            tier: Tier::Prefix,
            form: Form::Readings,
            alt: st,
            jumps: 0,
            start: seq[0].src,
            highlights: seq[..=end].iter().map(|c| c.src).collect(),
        })
    }

    /// REQ-46: the whole of a mixed name, each Han run as full readings or as reading initials, the other
    /// text as written.
    fn mixed(&mut self, q: &Query, name: &IndexedName) -> Option<Match> {
        let parts = mixed_parts(name)?;
        let qc = &q.chars;
        let m = qc.len();
        // State index: the query position reached.
        let size = m + 1;
        let (cur, next) = (&mut self.a, &mut self.b);
        cur.reset(size);
        next.reset(size);
        cur.relax(0, 0);
        let mut inner = Sparse::default();
        let mut inner2 = Sparse::default();
        for part in &parts {
            next.reset(size);
            match part {
                Part::Text(text) => {
                    for &i in &cur.keys {
                        let Some(st) = cur.slot[i] else { continue };
                        if qc.len() - i >= text.len() && qc[i..i + text.len()] == text[..] {
                            next.relax(i + text.len(), st);
                        }
                    }
                }
                Part::Han(run) => {
                    for &i in &cur.keys {
                        let Some(st) = cur.slot[i] else { continue };
                        // Initials: one letter per character.
                        if let Some(c) = initials_cost(&qc[i..], run) {
                            next.relax(i + run.len(), st.saturating_add(c));
                        }
                        // Full readings: every character in full.
                        inner.reset(m + 1);
                        inner.relax(i, st);
                        for ch in run.iter() {
                            let r = ch.readings()?;
                            inner2.reset(m + 1);
                            for &p in &inner.keys {
                                let Some(s) = inner.slot[p] else { continue };
                                for (kk, syl) in r.syllables.iter().enumerate() {
                                    let sl = syl.chars().count();
                                    if common_len(&qc[p..], syl) == sl {
                                        inner2.relax(p + sl, s.saturating_add(reading_cost(r, kk)));
                                    }
                                }
                            }
                            std::mem::swap(&mut inner, &mut inner2);
                        }
                        for &p in &inner.keys {
                            if let Some(s) = inner.slot[p] {
                                next.relax(p, s);
                            }
                        }
                    }
                }
            }
            std::mem::swap(cur, next);
            if cur.keys.is_empty() {
                return None;
            }
        }
        let st = cur.slot.get(m).copied().flatten()?;
        Some(Match {
            tier: Tier::Prefix,
            form: Form::Mixed,
            alt: st,
            jumps: 0,
            start: name.chars[0].src,
            highlights: name.chars.iter().map(|c| c.src).collect(),
        })
    }
}

/// REQ-42 with REQ-48: the first place where Q occurs in N, white space removed from both.
fn literal(q: &Query, name: &IndexedName) -> Option<Match> {
    let at = name.flat.find(&*q.key)?;
    let first = name.flat[..at].chars().count();
    let len = q.chars.len();
    let mut highlights = name.flat_src[first..first + len].to_vec();
    highlights.dedup();
    // A query equal to the whole name only once white space is removed is at the prefix level, as the code
    // owner answered on 2026-12-04; so is one that stands for the whole name through readings.
    let tier = if first > 0 {
        Tier::Inner
    } else if name.folded == q.trimmed {
        Tier::Exact
    } else {
        Tier::Prefix
    };
    Some(Match {
        tier,
        form: Form::Literal,
        alt: 0,
        jumps: 0,
        start: name.flat_src[first],
        highlights,
    })
}

/// The initials of N's English words, when N starts with one (REQ-43). A symbol is never an initial. A run
/// of digits is a word whose initial is its first digit. Punctuation, symbols and white space between the
/// words are passed over; a Han character or any other character ends the sequence (the code owner's
/// answers of 2026-12-04 and the ruling on the third review).
pub fn word_initials_of(name: &IndexedName) -> Vec<(char, u32)> {
    let starts = |c: &Ch| c.word_start;
    let has_initial = |c: &Ch| c.is_word();
    let mut out = Vec::new();
    if !name.chars.first().is_some_and(|c| starts(c) && has_initial(c)) {
        return out;
    }
    for c in name.chars.iter() {
        if matches!(c.class, Class::Han(_) | Class::Other) {
            break;
        }
        if starts(c) && has_initial(c) {
            out.push((c.folded[0], c.src));
        }
    }
    out
}

fn word_initials(q: &Query, name: &IndexedName) -> Option<Match> {
    let seq = word_initials_of(name);
    let m = q.chars.len();
    if m > seq.len() || q.chars.iter().zip(&seq).any(|(a, (b, _))| a != b) {
        return None;
    }
    Some(Match {
        tier: Tier::InitialsFromStart,
        form: Form::WordInitials,
        alt: 0,
        jumps: (m - 1) as u16,
        start: seq[0].1,
        highlights: seq[..m].iter().map(|(_, s)| *s).collect(),
    })
}

/// The Han characters a reading match uses, when N starts with one (REQ-44, REQ-45). Punctuation, symbols and
/// white space between them are passed over; anything else ends the sequence (the code owner's answer of
/// 2026-12-04 and the ruling on the third review).
fn han_sequence(name: &IndexedName) -> Vec<&Ch> {
    let mut out = Vec::new();
    if !name.chars.first().is_some_and(Ch::is_han) {
        return out;
    }
    for c in name.chars.iter() {
        match c.class {
            Class::Han(_) => out.push(c),
            Class::Skip => {}
            Class::English | Class::Digit | Class::Other => break,
        }
    }
    out
}

/// The cost of `q` starting with one reading initial for each character of `run`, `None` when it does not.
fn initials_cost(q: &[char], run: &[&Ch]) -> Option<u16> {
    if q.len() < run.len() {
        return None;
    }
    let mut st = 0u16;
    for (qc, ch) in q.iter().zip(run) {
        let r = ch.readings()?;
        let best = r
            .syllables
            .iter()
            .enumerate()
            .filter(|(_, s)| s.chars().next().is_some_and(|c| eq(*qc, c)))
            .map(|(k, _)| reading_cost(r, k))
            .min()?;
        st = st.saturating_add(best);
    }
    Some(st)
}

/// REQ-45: a prefix of the reading initials of the Han characters from the start of N.
fn reading_initials(q: &Query, name: &IndexedName) -> Option<Match> {
    let seq = han_sequence(name);
    let m = q.chars.len();
    let st = initials_cost(&q.chars, &seq[..m.min(seq.len())]).filter(|_| m <= seq.len())?;
    Some(Match {
        tier: Tier::Prefix,
        form: Form::ReadingInitials,
        alt: st,
        jumps: 0,
        start: seq[0].src,
        highlights: seq[..m].iter().map(|c| c.src).collect(),
    })
}

enum Part<'a> {
    Text(Vec<char>),
    Han(Vec<&'a Ch>),
}

/// The runs of a mixed name (REQ-46): Han text and English letters or digits both present. Digits are
/// English text, given as written (the code owner's answer of 2026-12-04); a letter of another script is not
/// (the ruling on the third review).
fn mixed_parts(name: &IndexedName) -> Option<Vec<Part<'_>>> {
    if !name.has_han() || !name.chars.iter().any(Ch::is_word) {
        return None;
    }
    let mut parts: Vec<Part> = Vec::new();
    for c in name.chars.iter() {
        match (c.is_han(), parts.last_mut()) {
            (true, Some(Part::Han(run))) => run.push(c),
            (true, _) => parts.push(Part::Han(vec![c])),
            (false, Some(Part::Text(t))) => t.extend_from_slice(&c.folded),
            (false, _) => parts.push(Part::Text(c.folded.to_vec())),
        }
    }
    Some(parts)
}

/// Merges sorted character indices into half-open ranges.
pub fn ranges(indices: &[u32]) -> Vec<std::ops::Range<u32>> {
    let mut out: Vec<std::ops::Range<u32>> = Vec::new();
    for &i in indices {
        match out.last_mut() {
            Some(r) if r.end == i => r.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}
