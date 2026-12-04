//! One search entry point for the session: every name of every entry is matched once and the hits are
//! ranked (REQ-40 to REQ-58).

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

/// The REQ-55 level used for sorting: 0 exact, 1 prefix, 2 word initials, 3 inner. A query that equals the
/// whole name only after removing spaces, or only through readings, is at the prefix level (the code owner's
/// answer of 2026-12-04).
fn class(m: &Match) -> u8 {
    match m.tier {
        Tier::Exact => 0,
        Tier::Prefix => 1,
        Tier::InitialsFromStart => 2,
        Tier::Inner => 3,
    }
}

/// The entry's winning name: lowest level, then fewest word jumps, earliest start, fewest uncommon readings,
/// display name before aliases.
fn winner(q: &Query, item: &SearchItem, matcher: &mut Matcher) -> Option<(usize, Match)> {
    item.names()
        .enumerate()
        .filter_map(|(i, n)| matcher.match_name(q, n).map(|m| (i, m)))
        .min_by_key(|(i, m)| (class(m), m.jumps, m.start, m.alt, *i))
}

/// Ranks the entries that match `q`. `include_apps` is the "search local apps" setting (REQ-29).
pub fn search(q: &Query, set: &SearchSet, history: &History, include_apps: bool, matcher: &mut Matcher) -> Vec<Hit> {
    let mut hits = Vec::new();
    for item in set.items.iter().filter(|i| include_apps || !i.entry.is_system()) {
        if let Some((w, m)) = winner(q, item, matcher) {
            hits.push(Hit {
                entry: item.entry.clone(),
                alias: (w > 0).then(|| item.aliases[w - 1].text.clone()),
                class: class(&m),
                m,
                learned: history.learned(&q.key, &item.entry.key),
                total: history.total(&item.entry.key),
            });
        }
    }
    hits.sort_by(compare);
    hits
}

/// The order of hits: learned entries first (REQ-56), the REQ-55 level, word jumps, start, total opens and
/// name length; then common readings before others (REQ-47; R-09: same level, same name length); then name
/// and key, so the same inputs always give the same order (REQ-55).
pub fn compare(a: &Hit, b: &Hit) -> Ordering {
    let key = |h: &Hit| (Reverse(h.learned), h.class, h.m.jumps, h.m.start, Reverse(h.total), h.entry.name.char_count, h.m.alt);
    key(a).cmp(&key(b)).then_with(|| (&a.entry.name.folded, &a.entry.key).cmp(&(&b.entry.name.folded, &b.entry.key)))
}
