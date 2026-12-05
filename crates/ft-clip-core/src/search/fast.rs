//! The fast path of plan 1.5. Per search name it keeps the folded text without white space (`flat`), a head
//! indexed for the matcher, and the characters Q may start with to match from the start.
//!
//! Why a head gives the whole name's answer. Call a *unit* an indexed character that is a Han character or an
//! English letter or digit that starts a word. Every form other than the literal one starts at the first
//! character of N (01's REQ-82) and uses at least one character of Q for each unit it passes (REQ-43 to REQ-46),
//! and decides from N's characters up to its (m + 1)-th unit at the latest, m being Q's length in characters:
//! word initials stop after m word starts or at the first Han or other character; the readings stop after m Han
//! characters; the mixed form must use every unit, which it cannot do when N holds more than m. So on a prefix of
//! N that holds more than m units those forms answer as on N, and with the same characters to mark: a character's
//! class depends on itself and the character before it, and its readings' common one only on the characters
//! after it, which a prefix ending after the (m + 1)-th unit keeps for every character the decision reads.
//! The literal form is searched in the whole `flat`; a literal hit on a prefix is a literal hit on N.

use std::collections::VecDeque;

use ft_common::matcher::{Match, Matcher};
use ft_common::name::{flat, Class, IndexedName};
use ft_common::text::{fold_into, Query};

use super::{Filter, Item};
use crate::model::{ItemId, Kind};

/// The bounds of plan 1.5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    /// `flat` texts kept, in bytes, the first items first; a name beyond it is read from its source in pieces
    /// for each search.
    pub flat_bytes: usize,
    /// Heads kept, at 88 bytes plus 56 per character (01 design, section 3).
    pub head_bytes: usize,
    /// A kept head is the shortest prefix that holds this many units ...
    pub head_units: usize,
    /// ... and at most this many characters.
    pub head_chars: usize,
    /// A head sized to the query starts with this many characters and doubles until it holds more units than Q
    /// has characters.
    pub grow_from: usize,
}

impl Caps {
    pub const PLAN: Caps = Caps { flat_bytes: 16 << 20, head_bytes: 8 << 20, head_units: 24, head_chars: 64, grow_from: 128 };
}

/// Where the fast path reads a search name it does not keep: the worker reads the text from the store.
pub trait NameSource {
    /// Calls `piece` with search name `name` of item `id` in consecutive pieces from its first character, until
    /// `piece` returns false or the name ends. False when the name cannot be read.
    fn read(&mut self, id: ItemId, name: usize, piece: &mut dyn FnMut(&str) -> bool) -> bool;
}

/// The work a search did, counted rather than timed (the cost test asserts on it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    /// Bytes of kept `flat` text searched.
    pub flat_bytes: u64,
    /// Characters of names read from the source (names whose `flat` is not kept, and heads sized to a query).
    pub read_chars: u64,
    /// Characters indexed for heads sized to a query.
    pub indexed_chars: u64,
    /// Names given to the matcher.
    pub matched: u64,
    /// Names the first-unit filter settled without the matcher.
    pub filtered: u64,
}

struct Head {
    name: IndexedName,
    units: usize,
    /// The head is the whole name.
    whole: bool,
}

struct FastName {
    flat: Option<Box<str>>,
    head: Option<Head>,
    /// The characters Q may start with to match from the start of N; empty when no form but the literal one can
    /// match (N does not start with a unit, or starts with a Han character that has no reading).
    first: Box<[char]>,
}

struct FastItem {
    id: ItemId,
    kind: Kind,
    names: Vec<FastName>,
}

/// What one search works with.
struct Cx<'a> {
    src: &'a mut dyn NameSource,
    m: &'a mut Matcher,
    cost: &'a mut Cost,
}

/// An item the fast search returned: its position in the index, and the first search name that hit (`None`
/// for the empty query).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub item: usize,
    pub id: ItemId,
    pub name: Option<usize>,
}

/// The fast index of one summon: built when the history window is shown, dropped at hide (plan 1.5).
pub struct FastIndex {
    items: Vec<FastItem>,
    caps: Caps,
    flat_bytes: usize,
    head_bytes: usize,
}

fn is_unit(c: &ft_common::name::Ch) -> bool {
    c.is_han() || (c.is_word() && c.word_start)
}

fn units(name: &IndexedName) -> usize {
    name.chars.iter().filter(|c| is_unit(c)).count()
}

/// What a head of `chars` characters costs in memory (01 design, section 3).
fn head_cost(chars: u32) -> usize {
    88 + 56 * chars as usize
}

/// The characters a query may start with to match `name` from its first character.
fn first_of(name: &IndexedName) -> Box<[char]> {
    let Some(c) = name.chars.first().filter(|c| c.src == 0) else { return Box::new([]) };
    match &c.class {
        Class::English | Class::Digit => c.folded[..1].into(),
        Class::Han(Some(r)) => {
            let mut out: Vec<char> = Vec::new();
            for s in r.syllables.iter() {
                if let Some(f) = s.chars().next() {
                    out.push(f);
                    // `ü` may be typed as `v` or `u` (01's REQ-85).
                    if f == 'ü' {
                        out.extend(['v', 'u']);
                    }
                }
            }
            out.sort_unstable();
            out.dedup();
            out.into()
        }
        _ => Box::new([]),
    }
}

/// The kept head of `name`: its shortest prefix that holds `head_units` units, at most `head_chars` characters.
fn head_of(name: &str, caps: &Caps) -> Head {
    let prefix: String = name.chars().take(caps.head_chars).collect();
    let mut ix = IndexedName::new(&prefix);
    let mut seen = 0;
    let cut = ix.chars.iter().find_map(|c| {
        seen += usize::from(is_unit(c));
        (seen == caps.head_units).then_some(c.src as usize + 1)
    });
    let mut whole = name.chars().nth(caps.head_chars).is_none();
    if let Some(cut) = cut.filter(|&cut| cut < ix.char_count as usize) {
        ix = IndexedName::new(&prefix.chars().take(cut).collect::<String>());
        whole = false;
    }
    Head { units: units(&ix), name: ix, whole }
}

/// Knuth-Morris-Pratt over folded characters, fed one at a time.
struct Kmp<'a> {
    pat: &'a [char],
    fail: Vec<usize>,
    at: usize,
}

impl<'a> Kmp<'a> {
    fn new(pat: &'a [char]) -> Kmp<'a> {
        let mut fail = vec![0; pat.len()];
        let mut k = 0;
        for i in 1..pat.len() {
            while k > 0 && pat[i] != pat[k] {
                k = fail[k - 1];
            }
            if pat[i] == pat[k] {
                k += 1;
            }
            fail[i] = k;
        }
        Kmp { pat, fail, at: 0 }
    }

    /// True when the characters fed so far end with the pattern.
    fn feed(&mut self, c: char) -> bool {
        while self.at > 0 && self.pat[self.at] != c {
            self.at = self.fail[self.at - 1];
        }
        if self.pat[self.at] == c {
            self.at += 1;
        }
        if self.at == self.pat.len() {
            self.at = self.fail[self.at - 1];
            return true;
        }
        false
    }
}

/// The literal form on a name read in pieces: the displayed characters of the first occurrence of Q in the
/// name's `flat`, the same characters the reference path marks. `None` when Q does not occur or the name
/// cannot be read.
fn literal_in_pieces(src: &mut dyn NameSource, (id, k): (ItemId, usize), q: &Query, cost: &mut Cost) -> Option<Vec<u32>> {
    let mut kmp = Kmp::new(&q.chars);
    let mut window: VecDeque<u32> = VecDeque::with_capacity(q.chars.len());
    let mut buf = Vec::new();
    let mut i = 0u32;
    let mut found = None;
    let mut read = 0u64;
    let ok = src.read(id, k, &mut |piece: &str| {
        for c in piece.chars() {
            read += 1;
            let src_index = i;
            i += 1;
            if c.is_whitespace() {
                continue;
            }
            buf.clear();
            fold_into(c, &mut buf);
            for &f in &buf {
                if window.len() == q.chars.len() {
                    window.pop_front();
                }
                window.push_back(src_index);
                if kmp.feed(f) {
                    let mut marks: Vec<u32> = window.iter().copied().collect();
                    marks.dedup();
                    found = Some(marks);
                    return false;
                }
            }
        }
        true
    });
    cost.read_chars += read;
    found.filter(|_| ok)
}

impl FastIndex {
    /// The index of `items`, given in zone order: `flat` texts and heads are kept for the first items until
    /// their caps are reached (plan 1.5: most recent first).
    pub fn build(items: &[Item], caps: Caps) -> FastIndex {
        let mut ix = FastIndex { items: Vec::with_capacity(items.len()), caps, flat_bytes: 0, head_bytes: 0 };
        for it in items {
            let names = it
                .names
                .iter()
                .map(|n| {
                    let f = flat(n);
                    let flat = (ix.flat_bytes + f.len() <= caps.flat_bytes).then(|| {
                        ix.flat_bytes += f.len();
                        f.into_boxed_str()
                    });
                    let head = head_of(n, &caps);
                    let first = first_of(&head.name);
                    let bytes = head_cost(head.name.char_count);
                    let head = (ix.head_bytes + bytes <= caps.head_bytes).then(|| {
                        ix.head_bytes += bytes;
                        head
                    });
                    FastName { flat, head, first }
                })
                .collect();
            ix.items.push(FastItem { id: it.id, kind: it.kind, names });
        }
        ix
    }

    /// Bytes of kept `flat` texts and of kept heads.
    pub fn bytes(&self) -> (usize, usize) {
        (self.flat_bytes, self.head_bytes)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The items `filter` admits that hit `q`, in index order; every one of them for the empty query.
    pub fn search(&self, q: Option<&Query>, filter: Filter, src: &mut dyn NameSource, m: &mut Matcher, cost: &mut Cost) -> Vec<Found> {
        let mut cx = Cx { src, m, cost };
        let mut out = Vec::new();
        for (i, it) in self.items.iter().enumerate() {
            if !filter.admits(it.kind) {
                continue;
            }
            let Some(q) = q else {
                out.push(Found { item: i, id: it.id, name: None });
                continue;
            };
            if let Some(k) = self.first_hit(it, q, &mut cx) {
                out.push(Found { item: i, id: it.id, name: Some(k) });
            }
        }
        out
    }

    /// The first search name of the item at `item` that hits `q`, in path order (REQ-270). `None` when none does
    /// or there is no such item.
    pub fn hit(&self, q: &Query, item: usize, src: &mut dyn NameSource, m: &mut Matcher, cost: &mut Cost) -> Option<usize> {
        let it = self.items.get(item)?;
        self.first_hit(it, q, &mut Cx { src, m, cost })
    }

    fn first_hit(&self, it: &FastItem, q: &Query, cx: &mut Cx<'_>) -> Option<usize> {
        (0..it.names.len()).find(|&k| self.hits(&it.names[k], q, (it.id, k), cx))
    }

    /// The characters to mark in search name `name` of the item at `item`, as [`super::marks_ref`] gives them.
    /// Asked for the rows on screen only.
    pub fn marks(&self, q: &Query, item: usize, name: usize, src: &mut dyn NameSource, m: &mut Matcher) -> Option<Vec<u32>> {
        let it = self.items.get(item)?;
        let n = it.names.get(name)?;
        let mut cost = Cost::default();
        let mut cx = Cx { src, m, cost: &mut cost };
        let literal_possible = n.flat.as_ref().is_none_or(|f| f.contains(&*q.key));
        if literal_possible {
            if let Some(marks) = literal_in_pieces(cx.src, (it.id, name), q, cx.cost) {
                return Some(marks);
            }
        }
        if !n.first.contains(&q.chars[0]) {
            return None;
        }
        self.start_forms(n, q, (it.id, name), &mut cx).map(|found| found.highlights)
    }

    fn hits(&self, n: &FastName, q: &Query, at: (ItemId, usize), cx: &mut Cx<'_>) -> bool {
        let literal = match &n.flat {
            Some(f) => {
                cx.cost.flat_bytes += f.len() as u64;
                f.contains(&*q.key)
            }
            None => literal_in_pieces(cx.src, at, q, cx.cost).is_some(),
        };
        if literal {
            return true;
        }
        if !n.first.contains(&q.chars[0]) {
            cx.cost.filtered += 1;
            return false;
        }
        self.start_forms(n, q, at, cx).is_some()
    }

    /// The forms other than the literal one, on a head that holds more units than Q has characters, or on the
    /// whole name when it holds no more.
    fn start_forms(&self, n: &FastName, q: &Query, (id, k): (ItemId, usize), cx: &mut Cx<'_>) -> Option<Match> {
        let need = q.chars.len();
        if let Some(h) = n.head.as_ref().filter(|h| h.whole || h.units > need) {
            cx.cost.matched += 1;
            return cx.m.match_name(q, &h.name);
        }
        // A head sized to this query, read and indexed for this search only.
        let mut len = self.caps.grow_from.max(1);
        let mut text = String::new();
        let mut count = 0usize;
        let mut last: Option<IndexedName> = None;
        let mut decided: Option<IndexedName> = None;
        let mut indexed = 0u64;
        let ok = cx.src.read(id, k, &mut |piece: &str| {
            for c in piece.chars() {
                text.push(c);
                count += 1;
                if count == len {
                    let ix = IndexedName::new(&text);
                    indexed += count as u64;
                    if units(&ix) > need {
                        decided = Some(ix);
                        return false;
                    }
                    last = Some(ix);
                    len *= 2;
                }
            }
            true
        });
        cx.cost.read_chars += count as u64;
        if !ok {
            cx.cost.indexed_chars += indexed;
            return None;
        }
        let head = match decided {
            Some(ix) => ix,
            // The name ended first: the whole name, which is the reference path.
            None => match last.filter(|ix| ix.char_count as usize == count) {
                Some(ix) => ix,
                None => {
                    indexed += count as u64;
                    IndexedName::new(&text)
                }
            },
        };
        cx.cost.indexed_chars += indexed;
        cx.cost.matched += 1;
        cx.m.match_name(q, &head)
    }
}
