//! One search entry point for the session: every name of every entry is matched, the stops for open
//! questions run, and the hits are ranked (REQ-40 to REQ-58).

use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::catalog::{user_entry, CatalogSnapshot, Entry, EntryKey};
use crate::matcher::{Match, Matcher, Rules, Tier, DETERMINED};
use crate::name::{IndexedName, Kind};
use crate::text::Query;
use crate::user::{History, UserData};

/// Whether the search checks if a result depends on an open question. Production runs `Active`; a result
/// that would depend on one stops at that question's marker instead of guessing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Probes {
    #[default]
    Active,
    Off,
}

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
    /// Reading steps through an uncommon reading if every reading whose commonness is unknown is uncommon.
    pub alt_hi: u16,
    /// Some name of the entry matched as a whole only after removing spaces or through readings.
    pub whole_non_literal: bool,
    pub learned: (u32, u64),
    pub total: u32,
}

/// REQ-55 level used for sorting: exact, prefix (whole-non-literal included), initials from the start, inner.
fn class(t: Tier) -> u8 {
    match t {
        Tier::Exact => 0,
        Tier::Prefix => 1,
        Tier::InitialsFromStart => 2,
        Tier::Inner => 3,
    }
}

fn names(item: &SearchItem) -> impl Iterator<Item = (Option<&Alias>, &IndexedName)> {
    std::iter::once((None, &item.entry.name)).chain(item.aliases.iter().map(|a| (Some(a), &a.name)))
}

/// Ranks the entries that match `q`. `include_apps` is the "search local apps" setting (REQ-29).
pub fn search(
    q: &Query,
    set: &SearchSet,
    history: &History,
    include_apps: bool,
    probes: Probes,
    matcher: &mut Matcher,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut found: Vec<Option<Match>> = Vec::new();
    for item in &set.items {
        if item.entry.is_system() && !include_apps {
            continue;
        }
        found.clear();
        found.extend(names(item).map(|(_, n)| matcher.match_name(q, n, DETERMINED)));
        if probes == Probes::Active {
            stop_if_umlaut_spelling_matters(q, item, &found, matcher);
            stop_if_case_word_starts_matter(q, item, &found, matcher);
            stop_if_later_starts_matter(q, item, &found, matcher);
        }
        if let Some(hit) = best_hit(q, item, &found, history) {
            hits.push(hit);
        }
    }
    if probes == Probes::Active {
        stop_if_whole_non_literal_tier_matters(&hits);
        stop_if_unknown_common_reading_matters(&hits);
    }
    hits.sort_by(compare);
    hits
}

fn best_hit(q: &Query, item: &SearchItem, found: &[Option<Match>], history: &History) -> Option<Hit> {
    let alias_of = |i: usize| if i == 0 { None } else { Some(item.aliases[i - 1].text.clone()) };
    let (best_i, best) = found
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.as_ref().map(|m| (i, m)))
        .min_by_key(|(i, m)| (class(m.tier), m.alt, m.jumps, m.start, *i))?;
    let c = class(best.tier);
    let same_class = found.iter().flatten().filter(|m| class(m.tier) == c);
    let alt_hi = same_class.clone().map(|m| m.alt + m.open).min().unwrap_or(best.alt);
    let whole_non_literal = same_class.into_iter().any(|m| m.whole_non_literal);
    Some(Hit {
        entry: item.entry.clone(),
        alias: alias_of(best_i),
        m: best.clone(),
        alt_hi,
        whole_non_literal,
        learned: history.learned(&q.key, &item.entry.key),
        total: history.total(&item.entry.key),
    })
}

/// Everything after the reading-priority key, ending in the entry key so no two hits tie.
fn rest(h: &Hit) -> (u16, u32, Reverse<u32>, u32, &[char], &EntryKey) {
    (h.m.jumps, h.m.start, Reverse(h.total), h.entry.name.char_count, &h.entry.name.folded, &h.entry.key)
}

/// Learned entries first (REQ-56), then the REQ-55 level, then common readings before others (REQ-47), then
/// fixed tie-breaks so the same inputs always give the same order.
pub fn compare(a: &Hit, b: &Hit) -> Ordering {
    Reverse(a.learned)
        .cmp(&Reverse(b.learned))
        .then(class(a.m.tier).cmp(&class(b.m.tier)))
        .then(a.m.alt.cmp(&b.m.alt))
        .then_with(|| rest(a).cmp(&rest(b)))
}

fn has_umlaut(name: &IndexedName) -> bool {
    name.units.iter().any(|u| matches!(&u.kind, Kind::Han { syllables, .. } if syllables.iter().any(|s| s.contains('ü'))))
}

fn differs(q: &Query, item: &SearchItem, found: &[Option<Match>], matcher: &mut Matcher, rules: Rules) -> bool {
    names(item).zip(found).any(|((_, n), m)| matcher.match_name(q, n, rules) != *m)
}

/// Open question: whether `v` or `u` in a query stands for `ü`. Stops when the answer would change a match.
fn stop_if_umlaut_spelling_matters(q: &Query, item: &SearchItem, found: &[Option<Match>], matcher: &mut Matcher) {
    if !q.chars.iter().any(|&c| c == 'v' || c == 'u') || !names(item).any(|(_, n)| has_umlaut(n)) {
        return;
    }
    if differs(q, item, found, matcher, Rules { umlaut_ascii: true, ..DETERMINED }) {
        todo!("GAP-02");
    }
}

/// Open question: whether a case change or a letter-digit change starts an English word.
fn stop_if_case_word_starts_matter(q: &Query, item: &SearchItem, found: &[Option<Match>], matcher: &mut Matcher) {
    if !names(item).any(|(_, n)| n.units.iter().any(|u| u.case_start)) {
        return;
    }
    if differs(q, item, found, matcher, Rules { case_word_starts: true, ..DETERMINED }) {
        todo!("GAP-03");
    }
}

/// Open question: whether a match through initials or readings may start after the first word.
fn stop_if_later_starts_matter(q: &Query, item: &SearchItem, found: &[Option<Match>], matcher: &mut Matcher) {
    // A match at the first unit is tried first and does not change, and it outranks any later start.
    if found.iter().flatten().any(|m| m.tier != Tier::Inner) {
        return;
    }
    if differs(q, item, found, matcher, Rules { later_starts: true, ..DETERMINED }) {
        todo!("GAP-04");
    }
}

/// Open question: the REQ-55 level of a whole-name match that needs space removal or readings. Stops when
/// placing such a hit at another level would change its order against another hit.
fn stop_if_whole_non_literal_tier_matters(hits: &[Hit]) {
    for w in hits.iter().filter(|h| h.whole_non_literal && class(h.m.tier) == 1) {
        for p in hits.iter().filter(|p| !std::ptr::eq(*p, w) && p.learned == w.learned && !p.whole_non_literal) {
            let order = |cw: u8| cw.cmp(&class(p.m.tier)).then(w.m.alt.cmp(&p.m.alt)).then_with(|| rest(w).cmp(&rest(p)));
            let now = order(1);
            if order(0) != now || order(3) != now {
                todo!("GAP-06");
            }
        }
    }
}

/// Open question: the common reading of a multi-reading character outside the word list. Stops when two hits
/// would change order depending on which of such a character's readings is the common one.
fn stop_if_unknown_common_reading_matters(hits: &[Hit]) {
    for a in hits.iter().filter(|h| h.alt_hi > h.m.alt) {
        for b in hits.iter().filter(|b| !std::ptr::eq(*b, a) && b.learned == a.learned && class(b.m.tier) == class(a.m.tier)) {
            let (alo, ahi, blo, bhi) = (a.m.alt, a.alt_hi, b.m.alt, b.alt_hi);
            let tie = rest(a).cmp(&rest(b));
            let overlap = alo <= bhi && blo <= ahi;
            let can_before = alo < bhi || (overlap && tie == Ordering::Less);
            let can_after = ahi > blo || (overlap && tie == Ordering::Greater);
            if can_before && can_after {
                todo!("GAP-01");
            }
        }
    }
}
