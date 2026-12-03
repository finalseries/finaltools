//! One search entry point for the session: every name of every entry is matched, the stops for open
//! questions always run, and the hits are ranked (REQ-40 to REQ-58).
//!
//! Every stop fires only when the open answer would change what the user sees: which entries are listed,
//! their order, or the name and the characters a row shows. For the questions about matching and about the
//! level of a whole-name match, the search is run under every combination of answers that could matter for
//! this query; when two combinations differ, it stops at the first question (in the order of the gap list)
//! whose answer alone changes the result. The common-reading question is checked on the final order.

use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::catalog::{user_entry, CatalogSnapshot, Entry, EntryKey};
use crate::matcher::{Match, Matcher, Rules, Tier};
use crate::name::{Class, IndexedName};
use crate::text::Query;
use crate::user::{History, UserData};

#[derive(Clone, Debug)]
pub struct Alias {
    pub text: Box<str>,
    pub name: IndexedName,
}

#[derive(Clone, Debug)]
pub struct SearchItem {
    pub entry: Arc<Entry>,
    pub aliases: Vec<Alias>,
}

impl SearchItem {
    fn names(&self) -> impl Iterator<Item = &IndexedName> {
        std::iter::once(&self.entry.name).chain(self.aliases.iter().map(|a| &a.name))
    }
}

/// Everything a query can find: the catalog snapshot's entries, then the user items, each with its aliases.
#[derive(Clone, Debug, Default)]
pub struct SearchSet {
    pub items: Vec<SearchItem>,
    by_key: HashMap<EntryKey, usize>,
}

impl SearchSet {
    /// `missing` holds the user items whose path was found gone (REQ-32).
    pub fn new(catalog: &CatalogSnapshot, user: &UserData, missing: &HashSet<EntryKey>) -> SearchSet {
        let mut entries: Vec<Arc<Entry>> = catalog.entries.clone();
        for u in &user.user_items {
            let key = EntryKey::for_user_item(&u.path);
            entries.push(Arc::new(user_entry(&u.path, u.is_dir, !missing.contains(&key))));
        }
        let mut items = Vec::with_capacity(entries.len());
        let mut by_key = HashMap::with_capacity(entries.len());
        for entry in entries {
            if by_key.contains_key(&entry.key) {
                continue;
            }
            let aliases = user
                .aliases
                .get(&entry.key)
                .map(|list| list.iter().map(|a| Alias { text: a.as_str().into(), name: IndexedName::new(a) }).collect())
                .unwrap_or_default();
            by_key.insert(entry.key.clone(), items.len());
            items.push(SearchItem { entry, aliases });
        }
        SearchSet { items, by_key }
    }

    pub fn get(&self, key: &EntryKey) -> Option<&SearchItem> {
        self.by_key.get(key).map(|&i| &self.items[i])
    }
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub entry: Arc<Entry>,
    /// The alias the best match went through (REQ-34); `None` when it was the display name.
    pub alias: Option<Box<str>>,
    /// Highlights index the characters of the alias when `alias` is set, else of the display name.
    pub m: Match,
    /// The REQ-55 level used for sorting: 0 exact, 1 prefix, 2 word initials, 3 inner.
    pub class: u8,
    pub learned: (u32, u64),
    pub total: u32,
}

impl Hit {
    fn shown_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.entry.name.display)
    }
}

/// One combination of answers: bit 0 the ü spelling, bit 1 case word starts, bit 2 whole matches at the
/// exact level, bit 3 digit runs as English text, bit 4 passing over other text. Gap-list order.
type Combo = u8;
const UMLAUT: Combo = 1;
const CASE: Combo = 2;
const WHOLE_EXACT: Combo = 4;
const DIGITS: Combo = 8;
const PASS_OVER: Combo = 16;
const RULE_BITS: Combo = UMLAUT | CASE | DIGITS | PASS_OVER;

fn rules_of(c: Combo) -> Rules {
    Rules {
        umlaut_ascii: c & UMLAUT != 0,
        case_word_starts: c & CASE != 0,
        digit_words: c & DIGITS != 0,
        pass_over: c & PASS_OVER != 0,
    }
}

fn class(m: &Match, c: Combo) -> u8 {
    match m.tier {
        Tier::Exact => 0,
        Tier::Prefix if m.whole_non_literal && c & WHOLE_EXACT != 0 => 0,
        Tier::Prefix => 1,
        Tier::InitialsFromStart => 2,
        Tier::Inner => 3,
    }
}

/// The matches of one item's names under each combination of the rule answers that can matter for it.
struct Found {
    /// Rule bits whose answers change some match of this item.
    bits: Combo,
    /// One row per combination of `bits`, the determined answers first.
    rows: Vec<(Combo, Vec<Option<Match>>)>,
}

impl Found {
    fn row(&self, c: Combo) -> &[Option<Match>] {
        let c = c & self.bits;
        self.rows.iter().find(|(k, _)| *k == c).map_or(&self.rows[0].1[..], |(_, r)| &r[..])
    }
}

/// A digit word followed by a letter word: the digits answer moves the letter word's initial.
fn digit_word_between(n: &IndexedName) -> bool {
    let starts = |c: &&crate::name::Ch| c.word_start || c.case_start;
    let mut digit_seen = false;
    for c in n.chars.iter().filter(starts) {
        match c.class {
            Class::Digit => digit_seen = true,
            Class::Letter if digit_seen => return true,
            _ => {}
        }
    }
    false
}

fn find(q: &Query, item: &SearchItem, matcher: &mut Matcher) -> Found {
    let mut may = 0;
    let has_v = q.chars.iter().any(|&c| c == 'v' || c == 'u');
    let has_digit = q.chars.iter().any(|c| c.is_numeric());
    for n in item.names() {
        if has_v && n.has_umlaut() {
            may |= UMLAUT;
        }
        if n.has_case_start() {
            may |= CASE;
        }
        // Without a digit in Q, digits matter only by moving a later word's initial.
        if n.has_digit() && (has_digit || digit_word_between(n)) {
            may |= DIGITS;
        }
        if n.has_mixed_scripts() {
            may |= PASS_OVER;
        }
    }
    let run = |c: Combo, matcher: &mut Matcher| -> Vec<Option<Match>> {
        item.names().map(|n| matcher.match_name(q, n, rules_of(c))).collect()
    };
    let mut rows = vec![(0, run(0, matcher))];
    let mut bits = 0;
    let mut sub = may;
    while sub != 0 {
        let got = run(sub, matcher);
        if got != rows[0].1 {
            bits |= sub;
        }
        rows.push((sub, got));
        sub = (sub - 1) & may;
    }
    // Keep exactly the combinations of the bits that matter.
    rows.retain(|(k, _)| k & !bits == 0);
    Found { bits, rows }
}

/// The entry's winning name under one combination: lowest level, then fewest word jumps, earliest start,
/// fewest uncommon readings, display name before aliases. Checks the common-reading question between names
/// of the same entry.
fn winner(item: &SearchItem, found: &[Option<Match>], c: Combo, check: bool) -> Option<(usize, Match, u8)> {
    let (w, wm) = found
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.as_ref().map(|m| (i, m)))
        .min_by_key(|(i, m)| (class(m, c), m.jumps, m.start, m.alt, *i))?;
    let cw = class(wm, c);
    if check {
        let names: Vec<&IndexedName> = item.names().collect();
        for (i, m) in found.iter().enumerate().filter_map(|(i, m)| m.as_ref().map(|m| (i, m))) {
            if i == w || class(m, c) != cw || m.jumps != wm.jumps || m.start != wm.start {
                continue;
            }
            if names[i].display == names[w].display {
                continue;
            }
            if m.alt < wm.alt_hi || (m.alt == wm.alt_hi && i < w) {
                stop_unknown_common_reading();
            }
        }
    }
    Some((w, wm.clone(), cw))
}

/// Ranks the entries that match `q`. `include_apps` is the "search local apps" setting (REQ-29). A result
/// that would depend on an open question panics at that question's marker; the session contains it.
pub fn search(q: &Query, set: &SearchSet, history: &History, include_apps: bool, matcher: &mut Matcher) -> Vec<Hit> {
    let items: Vec<&SearchItem> = set.items.iter().filter(|i| include_apps || !i.entry.is_system()).collect();
    let found: Vec<Found> = items.iter().map(|i| find(q, i, matcher)).collect();
    let mut active = found.iter().fold(0, |a, f| a | f.bits);
    let whole = found.iter().any(|f| f.rows.iter().flat_map(|(_, r)| r.iter().flatten()).any(|m| m.whole_non_literal));
    if whole {
        active |= WHOLE_EXACT;
    }
    let ranked = |c: Combo, check: bool| -> Vec<Hit> {
        let mut hits = Vec::new();
        for (item, f) in items.iter().zip(&found) {
            if let Some((w, m, class)) = winner(item, f.row(c & RULE_BITS), c, check) {
                hits.push(Hit {
                    entry: item.entry.clone(),
                    alias: (w > 0).then(|| item.aliases[w - 1].text.clone()),
                    m,
                    class,
                    learned: history.learned(&q.key, &item.entry.key),
                    total: history.total(&item.entry.key),
                });
            }
        }
        hits.sort_by(compare);
        hits
    };
    if active != 0 {
        let mut outcomes: HashMap<Combo, Vec<Seen>> = HashMap::new();
        let mut sub = active;
        loop {
            let seen = ranked(sub, false).into_iter().map(|h| (h.entry.key.clone(), h.alias, h.m.highlights)).collect();
            outcomes.insert(sub, seen);
            if sub == 0 {
                break;
            }
            sub = (sub - 1) & active;
        }
        for bit in [UMLAUT, CASE, WHOLE_EXACT, DIGITS, PASS_OVER] {
            if active & bit != 0 && outcomes.iter().any(|(c, o)| c & bit == 0 && outcomes[&(c | bit)] != *o) {
                stop_for(bit);
            }
        }
    }
    let hits = ranked(0, true);
    stop_if_unknown_common_reading_matters(&hits);
    hits
}

/// What the user sees of one hit: the entry, the name shown and the marked characters.
type Seen = (EntryKey, Option<Box<str>>, Vec<u32>);

type BeforeReading = (Reverse<(u32, u64)>, u8, u16, u32, Reverse<u32>, u32);

/// Everything before the reading-priority key: learned entries first (REQ-56), the REQ-55 level, then word
/// jumps, start, total opens and name length. Two hits equal on all of these are "equal in other conditions"
/// for REQ-47 (R-09: same level, same name length).
fn before_reading(h: &Hit) -> BeforeReading {
    (Reverse(h.learned), h.class, h.m.jumps, h.m.start, Reverse(h.total), h.entry.name.char_count)
}

fn tie(h: &Hit) -> (&[char], &EntryKey) {
    (&h.entry.name.folded, &h.entry.key)
}

/// The order of hits: [`before_reading`], then common readings before others (REQ-47), then name and key so
/// the same inputs always give the same order (REQ-55).
pub fn compare(a: &Hit, b: &Hit) -> Ordering {
    before_reading(a).cmp(&before_reading(b)).then(a.m.alt.cmp(&b.m.alt)).then_with(|| tie(a).cmp(&tie(b)))
}

/// Open question: the common reading of a multi-reading character outside the word list. Stops when two hits
/// equal in every other condition could swap depending on which reading is the common one. Hits shown under
/// the same name read the same way under any answer and are skipped.
fn stop_if_unknown_common_reading_matters(hits: &[Hit]) {
    for (i, x) in hits.iter().enumerate() {
        if x.m.alt_hi == x.m.alt {
            continue;
        }
        for y in hits[i + 1..].iter().take_while(|y| before_reading(y) == before_reading(x)) {
            if y.m.alt > x.m.alt_hi {
                break;
            }
            if y.shown_name() == x.shown_name() {
                continue;
            }
            if x.m.alt_hi > y.m.alt || tie(x) > tie(y) {
                stop_unknown_common_reading();
            }
        }
    }
}

fn stop_for(bit: Combo) {
    match bit {
        UMLAUT => stop_umlaut_spelling(),
        CASE => stop_case_word_starts(),
        WHOLE_EXACT => stop_whole_name_level(),
        DIGITS => stop_digit_words(),
        _ => stop_pass_over(),
    }
}

/// Open question: which reading of a multi-reading character is common outside the word list.
fn stop_unknown_common_reading() {
    todo!("GAP-01")
}

/// Open question: whether `v` or `u` in a query stands for `ü`.
fn stop_umlaut_spelling() {
    todo!("GAP-02")
}

/// Open question: whether a case change or a letter-digit change starts an English word.
fn stop_case_word_starts() {
    todo!("GAP-03")
}

/// Open question: the REQ-55 level of a whole-name match that needs space removal or readings.
fn stop_whole_name_level() {
    todo!("GAP-06")
}

/// Open question: whether a run of digits counts as English text.
fn stop_digit_words() {
    todo!("GAP-13")
}

/// Open question: whether a match through initials or readings passes over other text.
fn stop_pass_over() {
    todo!("GAP-14")
}
