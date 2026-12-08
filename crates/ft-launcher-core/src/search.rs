//! One search entry point for the session: every name of every entry is matched once and the hits are
//! ranked (REQ-40 to REQ-58).

use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ft_actions_core::registry::Named;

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

/// The winning name of an entry or a named action: lowest level, then fewest word jumps, earliest start, fewest
/// uncommon readings, the display name before aliases and synonyms.
fn winner<'a>(q: &Query, names: impl Iterator<Item = &'a IndexedName>, matcher: &mut Matcher) -> Option<(usize, Match)> {
    names
        .enumerate()
        .filter_map(|(i, n)| matcher.match_name(q, n).map(|m| (i, m)))
        .min_by_key(|(i, m)| (class(m), m.jumps, m.start, m.alt, *i))
}

/// Ranks the entries that match `q`. `include_apps` is the "search local apps" setting (REQ-29).
pub fn search(q: &Query, set: &SearchSet, history: &History, include_apps: bool, matcher: &mut Matcher) -> Vec<Hit> {
    let mut hits = Vec::new();
    for item in set.items.iter().filter(|i| include_apps || !i.entry.is_system()) {
        if let Some((w, m)) = winner(q, item.names(), matcher) {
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
    a.rank().cmp(&b.rank())
}

/// What the order of results compares, for an entry and a named action alike: the display name gives the length,
/// the name and the key.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank<'a> {
    learned: Reverse<(u32, u64)>,
    class: u8,
    jumps: u16,
    start: u32,
    total: Reverse<u32>,
    chars: u32,
    alt: u16,
    folded: &'a [char],
    key: &'a EntryKey,
}

fn rank<'a>(m: &Match, class: u8, learned: (u32, u64), total: u32, name: &'a IndexedName, key: &'a EntryKey) -> Rank<'a> {
    Rank { learned: Reverse(learned), class, jumps: m.jumps, start: m.start, total: Reverse(total), chars: name.char_count, alt: m.alt, folded: &name.folded, key }
}

impl Hit {
    fn rank(&self) -> Rank<'_> {
        rank(&self.m, self.class, self.learned, self.total, &self.entry.name, &self.entry.key)
    }
}

/// A named action as the name search sees it (03's REQ-308): its key and every lookup name, the display name first.
#[derive(Clone, Debug)]
pub struct NamedItem {
    pub action: Named,
    pub key: EntryKey,
    pub names: Vec<IndexedName>,
}

impl NamedItem {
    pub fn new(action: Named) -> NamedItem {
        NamedItem { action, key: EntryKey::for_named(action), names: action.row().names.iter().map(|n| IndexedName::new(n)).collect() }
    }
}

#[derive(Clone, Debug)]
pub struct NamedHit {
    pub item: Arc<NamedItem>,
    /// The lookup name the best match went through when it is not the display name.
    pub matched: Option<Box<str>>,
    /// Highlights index the characters of `matched` when it is set, else of the display name.
    pub m: Match,
    pub class: u8,
    pub learned: (u32, u64),
    pub total: u32,
}

impl NamedHit {
    fn rank(&self) -> Rank<'_> {
        rank(&self.m, self.class, self.learned, self.total, &self.item.names[0], &self.item.key)
    }
}

/// The named actions among `items` that match `q`, in the order of [`compare`].
pub fn search_named(q: &Query, items: &[Arc<NamedItem>], history: &History, matcher: &mut Matcher) -> Vec<NamedHit> {
    let mut hits: Vec<NamedHit> = items
        .iter()
        .filter_map(|item| {
            let (w, m) = winner(q, item.names.iter(), matcher)?;
            Some(NamedHit {
                matched: (w > 0).then(|| item.names[w].display.clone()),
                class: class(&m),
                m,
                learned: history.learned(&q.key, &item.key),
                total: history.total(&item.key),
                item: item.clone(),
            })
        })
        .collect();
    hits.sort_by(|a, b| a.rank().cmp(&b.rank()));
    hits
}

/// One line of 03's REQ-301 first section: an entry or a named action.
#[derive(Clone, Debug)]
pub enum Ranked {
    Entry(Hit),
    Named(NamedHit),
}

/// Entries and named actions in one order, the order of [`compare`] (03's 1.3 ③). Both lists come sorted.
pub fn ranked(entries: Vec<Hit>, named: Vec<NamedHit>) -> Vec<Ranked> {
    let mut out = Vec::with_capacity(entries.len() + named.len());
    let mut e = entries.into_iter().peekable();
    let mut n = named.into_iter().peekable();
    loop {
        let entry_first = match (e.peek(), n.peek()) {
            (Some(a), Some(b)) => a.rank() <= b.rank(),
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return out,
        };
        out.push(if entry_first { e.next().map(Ranked::Entry) } else { n.next().map(Ranked::Named) }.expect("peeked"));
    }
}
