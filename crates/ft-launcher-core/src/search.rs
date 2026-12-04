//! One search entry point for the session: every name of every entry is matched, the stops for open
//! questions always run, and the hits are ranked (REQ-40 to REQ-58).
//!
//! Every stop fires only when the open answer would change what the user sees: which entries are listed,
//! their order, or the name and the characters a row shows. For the questions about matching and about the
//! level of a whole-name match, the search is run under every combination of answers that could matter for
//! this query; when two combinations differ, it stops at the first question (in the order of the gap list)
//! whose answer alone changes the result.

use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::catalog::{user_entry, CatalogSnapshot, Entry, EntryKey};
use crate::matcher::{Match, Matcher, Tier};
use crate::name::IndexedName;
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

/// One combination of answers: bit 2 whole matches at the exact level. Gap-list order.
type Combo = u8;
const WHOLE_EXACT: Combo = 4;

fn class(m: &Match, c: Combo) -> u8 {
    match m.tier {
        Tier::Exact => 0,
        Tier::Prefix if m.whole_non_literal && c & WHOLE_EXACT != 0 => 0,
        Tier::Prefix => 1,
        Tier::InitialsFromStart => 2,
        Tier::Inner => 3,
    }
}

/// The match of each of one item's names: the display name first, then its aliases.
fn find(q: &Query, item: &SearchItem, matcher: &mut Matcher) -> Vec<Option<Match>> {
    item.names().map(|n| matcher.match_name(q, n)).collect()
}

/// The entry's winning name under one combination: lowest level, then fewest word jumps, earliest start,
/// fewest uncommon readings, display name before aliases.
fn winner(found: &[Option<Match>], c: Combo) -> Option<(usize, Match, u8)> {
    let (w, wm) = found
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.as_ref().map(|m| (i, m)))
        .min_by_key(|(i, m)| (class(m, c), m.jumps, m.start, m.alt, *i))?;
    Some((w, wm.clone(), class(wm, c)))
}

/// Ranks the entries that match `q`. `include_apps` is the "search local apps" setting (REQ-29). A result
/// that would depend on an open question panics at that question's marker; the session contains it.
pub fn search(q: &Query, set: &SearchSet, history: &History, include_apps: bool, matcher: &mut Matcher) -> Vec<Hit> {
    let items: Vec<&SearchItem> = set.items.iter().filter(|i| include_apps || !i.entry.is_system()).collect();
    let found: Vec<Vec<Option<Match>>> = items.iter().map(|i| find(q, i, matcher)).collect();
    let whole = found.iter().flatten().flatten().any(|m| m.whole_non_literal);
    let ranked = |c: Combo| -> Vec<Hit> {
        let mut hits = Vec::new();
        for (item, f) in items.iter().zip(&found) {
            if let Some((w, m, class)) = winner(f, c) {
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
    let seen = |hits: Vec<Hit>| -> Vec<Seen> { hits.into_iter().map(|h| (h.entry.key.clone(), h.alias, h.m.highlights)).collect() };
    if whole && seen(ranked(0)) != seen(ranked(WHOLE_EXACT)) {
        stop_whole_name_level();
    }
    ranked(0)
}

/// What the user sees of one hit: the entry, the name shown and the marked characters.
type Seen = (EntryKey, Option<Box<str>>, Vec<u32>);

/// The order of hits: learned entries first (REQ-56), the REQ-55 level, word jumps, start, total opens and
/// name length; then common readings before others (REQ-47; R-09: same level, same name length); then name
/// and key, so the same inputs always give the same order (REQ-55).
pub fn compare(a: &Hit, b: &Hit) -> Ordering {
    let key = |h: &Hit| (Reverse(h.learned), h.class, h.m.jumps, h.m.start, Reverse(h.total), h.entry.name.char_count, h.m.alt);
    key(a).cmp(&key(b)).then_with(|| (&a.entry.name.folded, &a.entry.key).cmp(&(&b.entry.name.folded, &b.entry.key)))
}

/// Open question: the REQ-55 level of a whole-name match that needs space removal or readings.
fn stop_whole_name_level() {
    todo!("GAP-06")
}
