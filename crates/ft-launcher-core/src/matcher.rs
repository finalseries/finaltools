//! One left-to-right matcher for every rule of REQ-42 to REQ-50, with the highlighted characters (REQ-51).
//!
//! A match is a path over the units of a name that consumes the whole query. Steps:
//! - a white-space unit may be skipped;
//! - a literal unit consumes its own character;
//! - a Han unit consumes the character itself, a whole reading, or the first letter of a reading; at the
//!   last unit the query reaches, it may consume any proper prefix of a reading;
//! - right after the first letter of an English word, the path may jump to the next word start.
//!
//! A path that uses a reading or a jump starts at the first unit; a purely literal path may start anywhere.
//! Nothing goes backwards, so reordered input does not match (REQ-50). There is no length limit.

use crate::name::{IndexedName, Kind, Unit};
use crate::reading::Basis;
use crate::text::Query;

/// Which rules apply. The determined rules have every field `false`. Each `true` field adds one rule the
/// spec does not determine; the search uses them only to find out whether an answer would change a result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// `v` and `u` in the query also stand for `ü` in a reading.
    pub umlaut_ascii: bool,
    /// A lower-to-upper or letter-digit change inside a run of letters also starts an English word.
    pub case_word_starts: bool,
    /// A path through readings or word initials may also start at a later English word or Han character.
    pub later_starts: bool,
}

pub const DETERMINED: Rules = Rules { umlaut_ascii: false, case_word_starts: false, later_starts: false };

/// REQ-55 levels, best first. `InitialsFromStart` sits between the spec's prefix and inner levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Exact,
    Prefix,
    InitialsFromStart,
    Inner,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub tier: Tier,
    /// The query covers the whole name, but only after removing spaces or through readings. Its tier is
    /// reported as `Prefix`; which REQ-55 level it belongs to is an open question.
    pub whole_non_literal: bool,
    /// Reading steps on a character whose common reading is known, through a reading that is not it.
    pub alt: u16,
    /// Reading steps on a character with several readings and no word entry: common or not is unknown.
    pub open: u16,
    pub jumps: u16,
    /// Displayed-character index where the match starts.
    pub start: u32,
    /// Displayed-character indices that the match consumed, ascending, no duplicates.
    pub highlights: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Cost {
    /// 0: whole name without jumps; 1: from the start without jumps; 2: with jumps.
    cat: u8,
    alt: u16,
    open: u16,
    jumps: u16,
}

#[derive(Clone, Copy)]
enum Step {
    Done,
    Sep,
    Jump(u32),
    Lit,
    HanChar,
    Whole { len: u16 },
    Initial,
    PartialEnd,
}

#[derive(Clone, Copy)]
struct Cell {
    cost: Cost,
    step: Step,
}

const CJ: usize = 1; // the last consumed unit was the first letter of an English word
const JUMPED: usize = 2;
const COMPLETE: usize = 4; // every unit so far was consumed in full or was white space

/// Reusable scratch space for matching many names.
#[derive(Default)]
pub struct Matcher {
    cells: Vec<Option<Cell>>,
}

fn eq(q: char, s: char, rules: Rules) -> bool {
    q == s || (rules.umlaut_ascii && s == 'ü' && (q == 'v' || q == 'u'))
}

fn is_word_letter(u: &Unit, rules: Rules) -> bool {
    matches!(u.kind, Kind::Lit(_)) && (u.word_start || (rules.case_word_starts && u.case_start))
}

fn is_target(u: &Unit, rules: Rules) -> bool {
    matches!(u.kind, Kind::Han { .. }) || is_word_letter(u, rules)
}

impl Matcher {
    pub fn new() -> Matcher {
        Matcher::default()
    }

    pub fn match_name(&mut self, q: &Query, name: &IndexedName, rules: Rules) -> Option<Match> {
        if q.chars.is_empty() {
            return None;
        }
        if let Some(m) = self.run(q, name, rules, name.first, true) {
            return Some(m);
        }
        for s in name.first + 1..name.units.len() {
            let u = &name.units[s];
            if u.kind == Kind::Sep {
                continue;
            }
            let nonliteral = rules.later_starts && is_target(u, rules);
            if let Some(m) = self.run(q, name, rules, s, nonliteral) {
                return Some(m);
            }
        }
        None
    }

    fn run(&mut self, q: &Query, name: &IndexedName, rules: Rules, s: usize, nonliteral: bool) -> Option<Match> {
        let units = &name.units;
        let n = units.len();
        let qc = &q.chars;
        let qn = qc.len();
        if s >= n || !can_open(&units[s], qc[0], rules, nonliteral) {
            return None;
        }
        // Suffix facts: all units from j on are white space; the next jump target at or after j; how many
        // non-white-space units come before j.
        let mut rest_sep = vec![true; n + 1];
        for j in (0..n).rev() {
            rest_sep[j] = rest_sep[j + 1] && units[j].kind == Kind::Sep;
        }
        let mut next_target = vec![n; n + 1];
        for j in (0..n).rev() {
            next_target[j] = if is_target(&units[j], rules) { j } else { next_target[j + 1] };
        }
        let mut nonsep_before = vec![0usize; n + 1];
        for j in 0..n {
            nonsep_before[j + 1] = nonsep_before[j] + usize::from(units[j].kind != Kind::Sep);
        }

        let width = (qn + 1) * 8;
        let rows = n - s + 1;
        self.cells.clear();
        self.cells.resize(rows * width, None);
        let idx = |j: usize, i: usize, f: usize| (j - s) * width + i * 8 + f;
        let end_cat = |f: usize, j: usize| -> u8 {
            if f & JUMPED != 0 {
                2
            } else if f & COMPLETE != 0 && rest_sep[j] {
                0
            } else {
                1
            }
        };

        for j in (s..=n).rev() {
            for i in 0..=qn {
                for f in 0..8 {
                    let cell = if i == qn {
                        Some(Cell { cost: Cost { cat: end_cat(f, j), alt: 0, open: 0, jumps: 0 }, step: Step::Done })
                    } else if j == n {
                        None
                    } else {
                        let mut best: Option<Cell> = None;
                        let offer =|c: Option<Cost>, step: Step, best: &mut Option<Cell>| {
                            if let Some(cost) = c {
                                if best.is_none_or(|b| cost < b.cost) {
                                    *best = Some(Cell { cost, step });
                                }
                            }
                        };
                        let get = |j2: usize, i2: usize, f2: usize, cells: &Vec<Option<Cell>>| cells[idx(j2, i2, f2)].map(|c| c.cost);
                        let keep = f & (JUMPED | COMPLETE);
                        let u = &units[j];
                        match &u.kind {
                            Kind::Sep => offer(get(j + 1, i, keep, &self.cells), Step::Sep, &mut best),
                            Kind::Lit(c) => {
                                if *c == qc[i] {
                                    let cj = if is_word_letter(u, rules) { CJ } else { 0 };
                                    offer(get(j + 1, i + 1, keep | cj, &self.cells), Step::Lit, &mut best);
                                }
                            }
                            Kind::Han { ch, syllables, common, basis } => {
                                if *ch == qc[i] {
                                    offer(get(j + 1, i + 1, keep, &self.cells), Step::HanChar, &mut best);
                                }
                                if nonliteral {
                                    for (k, syl) in syllables.iter().enumerate() {
                                        let alt = u16::from(*basis == Basis::Word && *common != Some(k));
                                        let open = u16::from(*basis == Basis::CharOnly);
                                        let add = |c: Cost| Cost { alt: c.alt + alt, open: c.open + open, ..c };
                                        let sc: Vec<char> = syl.chars().collect();
                                        let rest = &qc[i..];
                                        let common_len = rest.iter().zip(&sc).take_while(|(a, b)| eq(**a, **b, rules)).count();
                                        if common_len == sc.len() {
                                            offer(get(j + 1, i + sc.len(), keep, &self.cells).map(add), Step::Whole { len: sc.len() as u16 }, &mut best);
                                        }
                                        if common_len >= 1 && sc.len() > 1 {
                                            offer(get(j + 1, i + 1, keep & JUMPED, &self.cells).map(add), Step::Initial, &mut best);
                                        }
                                        if common_len >= 1 && common_len == rest.len() && rest.len() < sc.len() {
                                            let cat = if f & JUMPED != 0 { 2 } else { 1 };
                                            offer(Some(add(Cost { cat, alt: 0, open: 0, jumps: 0 })), Step::PartialEnd, &mut best);
                                        }
                                    }
                                }
                            }
                        }
                        if nonliteral && f & CJ != 0 {
                            let k = next_target[j];
                            if k < n && nonsep_before[k] > nonsep_before[j] {
                                let c = get(k, i, f & JUMPED | JUMPED, &self.cells).map(|c| Cost { jumps: c.jumps + 1, ..c });
                                offer(c, Step::Jump(k as u32), &mut best);
                            }
                        }
                        best
                    };
                    let at = idx(j, i, f);
                    self.cells[at] = cell;
                }
            }
        }

        let f0 = if s == name.first { COMPLETE } else { 0 };
        let top = self.cells[idx(s, 0, f0)]?;
        // Walk the chosen path for the highlights.
        let mut highlights = Vec::new();
        let (mut j, mut i, mut f) = (s, 0usize, f0);
        loop {
            let cell = self.cells[idx(j, i, f)].expect("path cell");
            let keep = f & (JUMPED | COMPLETE);
            match cell.step {
                Step::Done => break,
                Step::Sep => j += 1,
                Step::Jump(k) => {
                    j = k as usize;
                    f = f & JUMPED | JUMPED;
                    continue;
                }
                Step::Lit => {
                    highlights.push(units[j].src);
                    f = keep | if is_word_letter(&units[j], rules) { CJ } else { 0 };
                    j += 1;
                    i += 1;
                    continue;
                }
                Step::HanChar => {
                    highlights.push(units[j].src);
                    j += 1;
                    i += 1;
                }
                Step::Whole { len } => {
                    highlights.push(units[j].src);
                    j += 1;
                    i += len as usize;
                }
                Step::Initial => {
                    highlights.push(units[j].src);
                    f = keep & JUMPED;
                    j += 1;
                    i += 1;
                    continue;
                }
                Step::PartialEnd => {
                    highlights.push(units[j].src);
                    break;
                }
            }
            f = keep;
        }
        highlights.dedup();
        let cost = top.cost;
        let (tier, whole_non_literal) = if s != name.first {
            (Tier::Inner, false)
        } else {
            match cost.cat {
                0 if name.folded == q.trimmed => (Tier::Exact, false),
                0 => (Tier::Prefix, true),
                1 => (Tier::Prefix, false),
                _ => (Tier::InitialsFromStart, false),
            }
        };
        Some(Match {
            tier,
            whole_non_literal,
            alt: cost.alt,
            open: cost.open,
            jumps: cost.jumps,
            start: units[s].src,
            highlights,
        })
    }
}

/// Whether unit `u` can consume the first query character `q0` as the first step of a path.
fn can_open(u: &Unit, q0: char, rules: Rules, nonliteral: bool) -> bool {
    match &u.kind {
        Kind::Sep => false,
        Kind::Lit(c) => *c == q0,
        Kind::Han { ch, syllables, .. } => {
            *ch == q0 || (nonliteral && syllables.iter().any(|s| s.chars().next().is_some_and(|c| eq(q0, c, rules))))
        }
    }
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
