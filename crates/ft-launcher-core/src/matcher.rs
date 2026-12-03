//! The forms through which a query matches a name (REQ-42 to REQ-49), each tried on its own, with the
//! characters to highlight (REQ-51). A name matches only through one of these forms:
//!
//! - literal: Q is a contiguous part of N, both folded and with white space removed (REQ-41, REQ-42,
//!   REQ-48, REQ-49); it may start anywhere;
//! - word initials: N starts with an English word and Q is a prefix of the initials of N's English words
//!   (REQ-43);
//! - readings: N starts with a Han character and Q is a prefix of the full readings of N's Han characters
//!   written together (REQ-44), one reading per character, any of its readings (REQ-47);
//! - reading initials: the same with the first letter of each reading (REQ-45);
//! - mixed: N has Han and English text and Q is the whole of N with each Han run given as its full
//!   readings or as its reading initials and the other text as written (REQ-46).
//!
//! Nothing else matches: no mixing of full readings and initials inside one Han run, no literal text after
//! word initials, no prefix of a mixed form, no symbol as a word initial, no start after the beginning of
//! N except for literal text. The work for one name is linear in its length and the query's, apart from
//! the readings, whose work is bounded by the reachable query positions per character.

use crate::name::{Ch, Class, IndexedName};
use crate::reading::{Basis, HanReadings};
use crate::text::Query;

/// Answers to open questions. The determined rules have every field `false`; the search tries the other
/// answer of each question that could matter for a name and stops when the visible result would change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rules {
    /// `v` and `u` in the query also stand for `ü` in a reading.
    pub umlaut_ascii: bool,
    /// A lower-to-upper or letter-digit change inside a run of letters and digits starts an English word.
    pub case_word_starts: bool,
    /// A run of digits counts as English text: a word whose initial is its first digit, and text a mixed
    /// form gives as written.
    pub digit_words: bool,
    /// A match through initials or readings passes over text between the words or Han characters it uses.
    pub pass_over: bool,
}

pub const DETERMINED: Rules = Rules { umlaut_ascii: false, case_word_starts: false, digit_words: false, pass_over: false };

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
    /// Q stands for the whole of N, but only after removing spaces or through readings. Its tier is reported
    /// as `Prefix`; which REQ-55 level it belongs to is an open question.
    pub whole_non_literal: bool,
    /// Steps through a reading that is not the character's common reading, counting a character whose
    /// common reading is not known as read commonly.
    pub alt: u16,
    /// The same, counting such a character as read uncommonly: the most `alt` can be under any answer.
    pub alt_hi: u16,
    /// Word-initial steps after the first.
    pub jumps: u16,
    /// Displayed-character index where the match starts.
    pub start: u32,
    /// Displayed-character indices that the match consumed, ascending, no duplicates.
    pub highlights: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Cost {
    lo: u16,
    hi: u16,
}

impl Cost {
    const ZERO: Cost = Cost { lo: 0, hi: 0 };
    fn add(self, o: Cost) -> Cost {
        Cost { lo: self.lo.saturating_add(o.lo), hi: self.hi.saturating_add(o.hi) }
    }
}

/// The best path's cost and the least `hi` of any path reaching the same state.
#[derive(Clone, Copy, Debug)]
struct St {
    cost: Cost,
    hi_min: u16,
}

impl St {
    fn then(self, c: Cost) -> St {
        St { cost: self.cost.add(c), hi_min: self.hi_min.saturating_add(c.hi) }
    }
    fn join(self, o: St) -> St {
        St { cost: self.cost.add(o.cost), hi_min: self.hi_min.saturating_add(o.hi_min) }
    }
}

/// Reachable query positions, each with its best state; reset in time proportional to what was touched.
#[derive(Default)]
struct Sparse {
    slot: Vec<Option<St>>,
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
    fn relax(&mut self, k: usize, st: St) {
        match &mut self.slot[k] {
            Some(old) => {
                if st.cost < old.cost {
                    old.cost = st.cost;
                }
                old.hi_min = old.hi_min.min(st.hi_min);
            }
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

fn eq(q: char, s: char, rules: Rules) -> bool {
    q == s || (rules.umlaut_ascii && s == 'ü' && (q == 'v' || q == 'u'))
}

/// The cost of reading `r` with its `k`-th syllable (REQ-47).
fn reading_cost(r: &HanReadings, k: usize) -> Cost {
    let lo = u16::from(r.basis == Basis::Word && r.common != Some(k));
    let hi = lo + u16::from(r.basis == Basis::CharOnly);
    Cost { lo, hi }
}

/// How many leading characters of `q` the syllable matches.
fn common_len(q: &[char], syl: &str, rules: Rules) -> usize {
    q.iter().zip(syl.chars()).take_while(|(a, b)| eq(**a, *b, rules)).count()
}

impl Matcher {
    pub fn new() -> Matcher {
        Matcher::default()
    }

    /// The best match of `q` on `name` under `rules`: the lowest tier, then the fewest uncommon readings.
    pub fn match_name(&mut self, q: &Query, name: &IndexedName, rules: Rules) -> Option<Match> {
        if q.chars.is_empty() || name.chars.is_empty() {
            return None;
        }
        let candidates = [
            literal(q, name),
            word_initials(q, name, rules),
            self.readings(q, name, rules),
            reading_initials(q, name, rules),
            self.mixed(q, name, rules),
        ];
        candidates.into_iter().flatten().min_by_key(|m| (m.tier, m.alt, m.alt_hi, m.jumps, m.start))
    }

    /// REQ-44: a prefix of the full readings of the Han characters from the start of N.
    fn readings(&mut self, q: &Query, name: &IndexedName, rules: Rules) -> Option<Match> {
        let seq = han_sequence(name, rules);
        let qc = &q.chars;
        let m = qc.len();
        let covers_name = seq.len() == name.chars.len();
        let (cur, next) = (&mut self.a, &mut self.b);
        cur.reset(m + 1);
        next.reset(m + 1);
        cur.relax(0, St { cost: Cost::ZERO, hi_min: 0 });
        // (state, last character index, consumed every reading in full up to the last character of N)
        let mut best: Option<(St, usize, bool)> = None;
        let offer = |st: St, end: usize, whole: bool, best: &mut Option<(St, usize, bool)>| match best {
            Some((b, e, w)) => {
                let hi_min = b.hi_min.min(st.hi_min);
                if (whole && !*w) || (whole == *w && st.cost < b.cost) {
                    *b = St { cost: st.cost, hi_min };
                    *e = end;
                    *w = whole;
                } else {
                    b.hi_min = hi_min;
                }
            }
            None => *best = Some((st, end, whole)),
        };
        for (ci, ch) in seq.iter().enumerate() {
            let Some(r) = ch.readings() else { break };
            next.reset(m + 1);
            for &i in &cur.keys {
                let Some(st) = cur.slot[i] else { continue };
                for (k, syl) in r.syllables.iter().enumerate() {
                    let sl = syl.chars().count();
                    let common = common_len(&qc[i..], syl, rules);
                    let st2 = st.then(reading_cost(r, k));
                    if common == sl {
                        if i + sl == m {
                            offer(st2, ci, covers_name && ci + 1 == seq.len(), &mut best);
                        } else {
                            next.relax(i + sl, st2);
                        }
                    } else if common >= 1 && i + common == m {
                        offer(st2, ci, false, &mut best);
                    }
                }
            }
            std::mem::swap(cur, next);
            if cur.keys.is_empty() {
                break;
            }
        }
        let (st, end, whole) = best?;
        Some(Match {
            tier: Tier::Prefix,
            form: Form::Readings,
            whole_non_literal: whole,
            alt: st.cost.lo,
            alt_hi: st.hi_min,
            jumps: 0,
            start: seq[0].src,
            highlights: seq[..=end].iter().map(|c| c.src).collect(),
        })
    }

    /// REQ-46: the whole of a mixed name, each Han run as full readings or as reading initials, the other
    /// text as written.
    fn mixed(&mut self, q: &Query, name: &IndexedName, rules: Rules) -> Option<Match> {
        let parts = mixed_parts(name, rules)?;
        let qc = &q.chars;
        let m = qc.len();
        // State index: query position * 2 + 1 when every Han run so far used full readings.
        let size = (m + 1) * 2;
        let (cur, next) = (&mut self.a, &mut self.b);
        cur.reset(size);
        next.reset(size);
        cur.relax(1, St { cost: Cost::ZERO, hi_min: 0 });
        let mut inner = Sparse::default();
        let mut inner2 = Sparse::default();
        for part in &parts {
            next.reset(size);
            match part {
                Part::Text(text) => {
                    for &k in &cur.keys {
                        let Some(st) = cur.slot[k] else { continue };
                        let i = k / 2;
                        if qc.len() - i >= text.len() && qc[i..i + text.len()] == text[..] {
                            next.relax((i + text.len()) * 2 + k % 2, st);
                        }
                    }
                }
                Part::Han(run) => {
                    for &k in &cur.keys {
                        let Some(st) = cur.slot[k] else { continue };
                        let i = k / 2;
                        // Initials: one letter per character.
                        if let Some(c) = initials_cost(&qc[i..], run, rules) {
                            next.relax((i + run.len()) * 2, st.join(c));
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
                                    if common_len(&qc[p..], syl, rules) == sl {
                                        inner2.relax(p + sl, s.then(reading_cost(r, kk)));
                                    }
                                }
                            }
                            std::mem::swap(&mut inner, &mut inner2);
                        }
                        for &p in &inner.keys {
                            if let Some(s) = inner.slot[p] {
                                next.relax(p * 2 + k % 2, s);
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
        let full = cur.slot.get(m * 2 + 1).copied().flatten();
        let some = cur.slot.get(m * 2).copied().flatten();
        let (st, whole) = match (full, some) {
            (Some(f), _) => (f, true),
            (None, Some(s)) => (s, false),
            (None, None) => return None,
        };
        Some(Match {
            tier: Tier::Prefix,
            form: Form::Mixed,
            whole_non_literal: whole,
            alt: st.cost.lo,
            alt_hi: st.hi_min,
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
    let (tier, whole_non_literal) = if first > 0 {
        (Tier::Inner, false)
    } else if name.folded == q.trimmed {
        (Tier::Exact, false)
    } else {
        (Tier::Prefix, len == name.flat_src.len())
    };
    Some(Match {
        tier,
        form: Form::Literal,
        whole_non_literal,
        alt: 0,
        alt_hi: 0,
        jumps: 0,
        start: name.flat_src[first],
        highlights,
    })
}

/// The initials of N's English words, when N starts with one (REQ-43). A symbol is never an initial.
pub fn word_initials_of(name: &IndexedName, rules: Rules) -> Vec<(char, u32)> {
    let starts = |c: &Ch| c.word_start || (rules.case_word_starts && c.case_start);
    let has_initial = |c: &Ch| c.class == Class::Letter || (rules.digit_words && c.class == Class::Digit);
    let mut out = Vec::new();
    if !name.chars.first().is_some_and(|c| starts(c) && has_initial(c)) {
        return out;
    }
    for c in name.chars.iter() {
        if c.is_han() {
            if rules.pass_over {
                continue;
            }
            break;
        }
        if starts(c) && has_initial(c) {
            out.push((c.folded[0], c.src));
        }
    }
    out
}

fn word_initials(q: &Query, name: &IndexedName, rules: Rules) -> Option<Match> {
    let seq = word_initials_of(name, rules);
    let m = q.chars.len();
    if m > seq.len() || q.chars.iter().zip(&seq).any(|(a, (b, _))| a != b) {
        return None;
    }
    Some(Match {
        tier: Tier::InitialsFromStart,
        form: Form::WordInitials,
        whole_non_literal: false,
        alt: 0,
        alt_hi: 0,
        jumps: (m - 1) as u16,
        start: seq[0].1,
        highlights: seq[..m].iter().map(|(_, s)| *s).collect(),
    })
}

/// The Han characters a reading match uses, when N starts with one (REQ-44, REQ-45).
fn han_sequence(name: &IndexedName, rules: Rules) -> Vec<&Ch> {
    let mut out = Vec::new();
    if !name.chars.first().is_some_and(Ch::is_han) {
        return out;
    }
    for c in name.chars.iter() {
        if c.is_han() {
            out.push(c);
        } else if !rules.pass_over {
            break;
        }
    }
    out
}

/// The cost of `q` starting with one reading initial for each character of `run`, `None` when it does not.
fn initials_cost(q: &[char], run: &[&Ch], rules: Rules) -> Option<St> {
    if q.len() < run.len() {
        return None;
    }
    let mut st = St { cost: Cost::ZERO, hi_min: 0 };
    for (qc, ch) in q.iter().zip(run) {
        let r = ch.readings()?;
        let costs = r
            .syllables
            .iter()
            .enumerate()
            .filter(|(_, s)| s.chars().next().is_some_and(|c| eq(*qc, c, rules)))
            .map(|(k, _)| reading_cost(r, k));
        let best = costs.clone().min()?;
        let hi_min = costs.map(|c| c.hi).min()?;
        st = St { cost: st.cost.add(best), hi_min: st.hi_min.saturating_add(hi_min) };
    }
    Some(st)
}

/// REQ-45: a prefix of the reading initials of the Han characters from the start of N.
fn reading_initials(q: &Query, name: &IndexedName, rules: Rules) -> Option<Match> {
    let seq = han_sequence(name, rules);
    let m = q.chars.len();
    let st = initials_cost(&q.chars, &seq[..m.min(seq.len())], rules).filter(|_| m <= seq.len())?;
    Some(Match {
        tier: Tier::Prefix,
        form: Form::ReadingInitials,
        whole_non_literal: false,
        alt: st.cost.lo,
        alt_hi: st.hi_min,
        jumps: 0,
        start: seq[0].src,
        highlights: seq[..m].iter().map(|c| c.src).collect(),
    })
}

enum Part<'a> {
    Text(Vec<char>),
    Han(Vec<&'a Ch>),
}

/// The runs of a mixed name (REQ-46): Han text and English text both present. Digits count as English text
/// only under one answer of an open question; a name with digits has no mixed form under the other.
fn mixed_parts(name: &IndexedName, rules: Rules) -> Option<Vec<Part<'_>>> {
    let english = |c: &Ch| c.class == Class::Letter || (rules.digit_words && c.class == Class::Digit);
    if !name.has_han() || !name.chars.iter().any(english) {
        return None;
    }
    if !rules.digit_words && name.has_digit() {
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
