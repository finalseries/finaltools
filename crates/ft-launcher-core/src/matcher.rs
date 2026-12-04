//! The forms through which a query matches a name (REQ-42 to REQ-49), each tried on its own, with the
//! characters to highlight (REQ-51). A name matches only through one of these forms:
//!
//! - literal: Q is a contiguous part of N, both folded and with white space removed (REQ-41, REQ-42,
//!   REQ-48, REQ-49); it may start anywhere, and any character matches itself;
//! - word initials: N starts with an English word and Q is a prefix of the initials of N's English words
//!   (REQ-43);
//! - readings: N starts with a Han character and Q is a prefix of the full readings of N's Han characters
//!   written together (REQ-44), one reading per character, any of its readings (REQ-47); a `ü` in a reading
//!   may be typed as `ü`, `v` or `u` (the code owner's answer of 2026-12-04);
//! - reading initials: the same with the first letter of each reading (REQ-45);
//! - mixed: N has Han text and English letters or digits, and Q is the whole of N with each Han run given as
//!   its full readings or as its reading initials and the English letters and digits as written (REQ-46).
//!   A run of punctuation and symbols between two units is passed over or typed whole as written (REQ-83,
//!   the fifteenth entry); the characters after the last unit, whatever they are, are left out whole or
//!   typed whole as written (the sixteenth entry); a part of a run is neither.
//!
//! Character classes are those of [`crate::name::Class`]: initials and readings, the mixed form included,
//! pass over punctuation, symbols and white space between the units they use, and stop at anything that is
//! neither those nor a word or Han character (REQ-83). They start at the first character of N only: a name
//! that begins with white space, punctuation, a symbol or any other character has none of them (REQ-82).
//!
//! Nothing else matches: no mixing of full readings and initials inside one Han run, no literal text after
//! word initials, no prefix of a mixed form, no symbol as a word initial, no start after the beginning of
//! N except for literal text.
//!
//! Cost. Nothing that depends only on the name is rebuilt for a query: every form walks the indexed
//! characters in place and allocates only the highlights of a match it returns. The readings and the mixed
//! form keep one set of reachable query positions, shared by every way of getting there, so their work is
//! bounded by the name's length times the query's length times the longest syllable, times the most
//! readings one character has. Each form stops at the first character it cannot use. [`Matcher::steps`]
//! counts that work for tests.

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

/// Reachable query positions, each with the fewest uncommon readings that reach it and, for the mixed form,
/// the last mark run typed on the way there (a node of [`Matcher::typed`], 0 for none); reset in time
/// proportional to what was touched.
#[derive(Default)]
struct Sparse {
    slot: Vec<Option<(u16, u32)>>,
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
    fn relax(&mut self, k: usize, st: u16, node: u32) {
        match &mut self.slot[k] {
            Some(old) => {
                if st < old.0 {
                    *old = (st, node);
                }
            }
            s @ None => {
                *s = Some((st, node));
                self.keys.push(k);
            }
        }
    }
    /// Every position of `other` with its cost, merged into this set.
    fn merge(&mut self, other: &Sparse) {
        for &k in &other.keys {
            if let Some((st, node)) = other.slot[k] {
                self.relax(k, st, node);
            }
        }
    }
}

/// Reusable scratch space for matching many names.
#[derive(Default)]
pub struct Matcher {
    a: Sparse,
    b: Sparse,
    full: Sparse,
    full_next: Sparse,
    init: Sparse,
    init_next: Sparse,
    /// The mixed form's typed mark runs: (first character, end character, previous node), linked from the
    /// reachable positions; node `n` is `typed[n - 1]`.
    typed: Vec<(u32, u32, u32)>,
    steps: u64,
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

/// How many leading characters of `q` the syllable matches, and the syllable's length; stops at the first
/// difference.
fn common_len(q: &[char], syl: &str, steps: &mut u64) -> (usize, usize) {
    let mut common = 0;
    let mut len = 0;
    let mut differs = false;
    for c in syl.chars() {
        len += 1;
        if !differs {
            *steps += 1;
            if q.get(common).is_some_and(|&a| eq(a, c)) {
                common += 1;
            } else {
                differs = true;
            }
        }
    }
    (common, len)
}

/// The Han characters a reading match uses, when N starts with one (REQ-44, REQ-45): punctuation and symbols
/// between them are passed over; anything else ends the sequence (the code owner's answers of 2026-12-04, and
/// the lead's ruling on the third review for which characters are passed over, confirmed by the code owner on
/// 2026-12-04).
fn han_sequence(name: &IndexedName) -> impl Iterator<Item = &Ch> {
    let starts = first_unit(name).is_some_and(Ch::is_han);
    name.chars.iter().take(if starts { usize::MAX } else { 0 }).filter(|c| c.class != Class::Skip).take_while(|c| c.is_han())
}

/// The first character of N when it is a unit, an English letter, a digit or a Han character, and the first
/// displayed character: initials and readings start there or nowhere (REQ-82). A name that begins with white
/// space has a first indexed character that is not its first displayed one.
fn first_unit(name: &IndexedName) -> Option<&Ch> {
    name.chars.first().filter(|c| c.src == 0 && (c.is_han() || c.is_word()))
}

impl Matcher {
    pub fn new() -> Matcher {
        Matcher::default()
    }

    /// The matching work done since this matcher was made: one step per character, reachable position and
    /// reading compared. For tests of the cost bounds; the literal form's substring search is not counted.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// The best match of `q` on `name`: the lowest tier, then the fewest uncommon readings.
    pub fn match_name(&mut self, q: &Query, name: &IndexedName) -> Option<Match> {
        if q.chars.is_empty() || name.chars.is_empty() {
            return None;
        }
        let candidates = [
            literal(q, name),
            self.word_initials(q, name),
            self.readings(q, name),
            self.reading_initials(q, name),
            self.mixed(q, name),
        ];
        candidates.into_iter().flatten().min_by_key(|m| (m.tier, m.alt, m.jumps, m.start))
    }

    /// REQ-43: the initials of N's English words, when N starts with one. A run of digits is a word whose
    /// initial is its first digit (the code owner's answer of 2026-12-04). Punctuation and symbols between
    /// the words are passed over; a Han character or any other character ends the initials.
    fn word_initials(&mut self, q: &Query, name: &IndexedName) -> Option<Match> {
        let first = first_unit(name)?;
        if !(first.is_word() && first.word_start) {
            return None;
        }
        let m = q.chars.len();
        let mut matched = 0;
        for c in name.chars.iter() {
            self.steps += 1;
            match c.class {
                Class::Han(_) | Class::Other => break,
                Class::Skip => {}
                Class::English | Class::Digit => {
                    if c.word_start {
                        if c.folded[0] != q.chars[matched] {
                            return None;
                        }
                        matched += 1;
                        if matched == m {
                            break;
                        }
                    }
                }
            }
        }
        if matched < m {
            return None;
        }
        let highlights: Vec<u32> = name.chars.iter().filter(|c| c.is_word() && c.word_start).take(m).map(|c| c.src).collect();
        Some(Match {
            tier: Tier::InitialsFromStart,
            form: Form::WordInitials,
            alt: 0,
            jumps: (m - 1) as u16,
            start: first.src,
            highlights,
        })
    }

    /// REQ-44: a prefix of the full readings of the Han characters from the start of N.
    fn readings(&mut self, q: &Query, name: &IndexedName) -> Option<Match> {
        let qc = &q.chars;
        let m = qc.len();
        let mut steps = 0u64;
        let (cur, next) = (&mut self.a, &mut self.b);
        cur.reset(m + 1);
        next.reset(m + 1);
        cur.relax(0, 0, 0);
        // (uncommon readings, last character's position in the sequence)
        let mut best: Option<(u16, usize)> = None;
        let offer = |st: u16, end: usize, best: &mut Option<(u16, usize)>| match best {
            Some((b, _)) if st >= *b => {}
            _ => *best = Some((st, end)),
        };
        for (ci, ch) in han_sequence(name).enumerate() {
            let Some(r) = ch.readings() else { break };
            next.reset(m + 1);
            for &i in &cur.keys {
                let Some((st, _)) = cur.slot[i] else { continue };
                for (k, syl) in r.syllables.iter().enumerate() {
                    let (common, sl) = common_len(&qc[i..], syl, &mut steps);
                    let st2 = st.saturating_add(reading_cost(r, k));
                    if common == sl {
                        if i + sl == m {
                            offer(st2, ci, &mut best);
                        } else {
                            next.relax(i + sl, st2, 0);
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
        self.steps += steps;
        let (st, end) = best?;
        let highlights: Vec<u32> = han_sequence(name).take(end + 1).map(|c| c.src).collect();
        Some(Match { tier: Tier::Prefix, form: Form::Readings, alt: st, jumps: 0, start: highlights[0], highlights })
    }

    /// REQ-45: a prefix of the reading initials of the Han characters from the start of N.
    fn reading_initials(&mut self, q: &Query, name: &IndexedName) -> Option<Match> {
        let m = q.chars.len();
        let mut st = 0u16;
        let mut n = 0;
        for ch in han_sequence(name) {
            if n == m {
                break;
            }
            let r = ch.readings()?;
            self.steps += r.syllables.len() as u64;
            let best = initial_cost(q.chars[n], r)?;
            st = st.saturating_add(best);
            n += 1;
        }
        if n < m {
            return None;
        }
        let highlights: Vec<u32> = han_sequence(name).take(m).map(|c| c.src).collect();
        Some(Match { tier: Tier::Prefix, form: Form::ReadingInitials, alt: st, jumps: 0, start: highlights[0], highlights })
    }

    /// REQ-46: the whole of a mixed name, each Han run as full readings or as reading initials, the other
    /// text as written. One set of reachable query positions is carried through the name; inside a Han run
    /// two sets, one for full readings and one for initials, so a run is never read half one way and half
    /// the other.
    fn mixed(&mut self, q: &Query, name: &IndexedName) -> Option<Match> {
        if !name.mixed || first_unit(name).is_none() {
            return None;
        }
        let qc = &q.chars;
        let m = qc.len();
        let size = m + 1;
        let mut steps = 0u64;
        let Matcher { a: cur, b: next, full, full_next, init, init_next, typed, .. } = self;
        typed.clear();
        cur.reset(size);
        cur.relax(0, 0, 0);
        let chars = &name.chars;
        let mut i = 0;
        let result = loop {
            let Some(c) = chars.get(i) else { break cur.slot.get(m).copied().flatten() };
            if c.is_han() {
                full.reset(size);
                init.reset(size);
                full.merge(cur);
                init.merge(cur);
                while let Some(ch) = chars.get(i).filter(|c| c.is_han()) {
                    let Some(r) = ch.readings() else {
                        self.steps += steps;
                        return None;
                    };
                    full_next.reset(size);
                    init_next.reset(size);
                    for &p in &full.keys {
                        let Some((s, node)) = full.slot[p] else { continue };
                        for (k, syl) in r.syllables.iter().enumerate() {
                            let (common, sl) = common_len(&qc[p..], syl, &mut steps);
                            if common == sl {
                                full_next.relax(p + sl, s.saturating_add(reading_cost(r, k)), node);
                            }
                        }
                    }
                    for &p in &init.keys {
                        let Some((s, node)) = init.slot[p] else { continue };
                        steps += r.syllables.len() as u64;
                        if let Some(c) = qc.get(p).and_then(|&qch| initial_cost(qch, r)) {
                            init_next.relax(p + 1, s.saturating_add(c), node);
                        }
                    }
                    std::mem::swap(full, full_next);
                    std::mem::swap(init, init_next);
                    i += 1;
                }
                next.reset(size);
                next.merge(full);
                next.merge(init);
            } else if c.is_word() {
                next.reset(size);
                for &p in &cur.keys {
                    let Some((st, node)) = cur.slot[p] else { continue };
                    steps += 1;
                    let end = p + c.folded.len();
                    if end <= m && qc[p..end] == c.folded[..] {
                        next.relax(end, st, node);
                    }
                }
                i += 1;
            } else {
                // A run of characters that are neither units nor white space, up to the next unit.
                let mut j = i;
                let mut other = false;
                while let Some(c) = chars.get(j).filter(|c| !c.is_han() && !c.is_word()) {
                    steps += 1;
                    other |= c.class == Class::Other;
                    j += 1;
                }
                // Between two units, any character other than punctuation, a symbol or white space stops the
                // match (REQ-83), and the mixed form needs the units after it.
                if j < chars.len() && other {
                    self.steps += steps;
                    return None;
                }
                // The run is left out of Q whole or typed whole as written, never in part (the present behaviour,
                // which the code owner's answer of 2026-12-04 to the fifteenth entry keeps). Between two units it
                // holds only punctuation, symbols and white space, which are passed over (REQ-83); after the last
                // unit it may hold anything, and may be left out (the code owner's answer of 2026-12-04 to the
                // sixteenth entry).
                next.reset(size);
                for &p in &cur.keys {
                    let Some((st, node)) = cur.slot[p] else { continue };
                    next.relax(p, st, node);
                    let mut end = p;
                    let ok_typed = chars[i..j].iter().all(|c| {
                        steps += 1;
                        let e = end + c.folded.len();
                        let ok = e <= m && qc[end..e] == c.folded[..];
                        end = e;
                        ok
                    });
                    if ok_typed {
                        // Recorded only when it is kept: a position already reached as cheaply keeps its way.
                        if next.slot[end].is_none_or(|(old, _)| st < old) {
                            typed.push((i as u32, j as u32, node));
                            next.relax(end, st, typed.len() as u32);
                        }
                    }
                }
                i = j;
            }
            std::mem::swap(cur, next);
            if cur.keys.is_empty() {
                break None;
            }
        };
        self.steps += steps;
        let (st, mut node) = result?;
        // REQ-51: the characters Q used, that is every unit and the mark runs typed as written; a mark that was
        // passed over is not marked.
        let mut runs = Vec::new();
        while node != 0 {
            let (from, to, prev) = self.typed[node as usize - 1];
            runs.push(from..to);
            node = prev;
        }
        let mut runs = runs.into_iter().rev().peekable();
        let mut highlights = Vec::with_capacity(name.chars.len());
        for (k, c) in name.chars.iter().enumerate() {
            while runs.next_if(|r| r.end as usize <= k).is_some() {}
            if c.is_han() || c.is_word() || runs.peek().is_some_and(|r| r.start as usize <= k) {
                highlights.push(c.src);
            }
        }
        Some(Match { tier: Tier::Prefix, form: Form::Mixed, alt: st, jumps: 0, start: name.chars[0].src, highlights })
    }
}

/// The fewest uncommon readings with which `r` has a reading starting with `q`, `None` when none does.
fn initial_cost(q: char, r: &HanReadings) -> Option<u16> {
    r.syllables
        .iter()
        .enumerate()
        .filter(|(_, s)| s.chars().next().is_some_and(|c| eq(q, c)))
        .map(|(k, _)| reading_cost(r, k))
        .min()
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
