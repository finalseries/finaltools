//! One search entry point for the session: every name of every entry is matched once and the hits are
//! ranked (REQ-40 to REQ-58).

use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ft_actions_core::offer::ContentAction;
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
        std::iter::once(&self.entry.name).chain(self.aliases.iter().map(|a| &a.name)).chain(&self.entry.synonyms)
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
    /// The user alias the best match went through (REQ-34).
    pub alias: Option<Box<str>>,
    /// The system synonym, distinct from editable aliases.
    pub matched: Option<Box<str>>,
    /// Highlights index the winning alias, synonym or display name.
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
                alias: (1..=item.aliases.len()).contains(&w).then(|| item.aliases[w - 1].text.clone()),
                matched: (w > item.aliases.len()).then(|| item.entry.synonyms[w - 1 - item.aliases.len()].display.clone()),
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
    tie: Tie<'a>,
}

/// The last word of the order: an entry or a named action by its key; a content action, which has no key and is
/// never learned (03's REQ-305), after them by the order it was offered in.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Tie<'a> {
    Entry(&'a EntryKey),
    Named(&'a EntryKey),
    Offered(usize),
}

fn rank<'a>(m: &Match, class: u8, learned: (u32, u64), total: u32, name: &'a IndexedName, tie: Tie<'a>) -> Rank<'a> {
    Rank { learned: Reverse(learned), class, jumps: m.jumps, start: m.start, total: Reverse(total), chars: name.char_count, alt: m.alt, folded: &name.folded, tie }
}

impl Hit {
    fn rank(&self) -> Rank<'_> {
        rank(&self.m, self.class, self.learned, self.total, &self.entry.name, Tie::Entry(&self.entry.key))
    }
}

/// A named action as the name search sees it (03's REQ-308): its key and every lookup name, the display name first.
#[derive(Clone, Debug)]
pub struct NamedItem<T = Named> {
    pub action: T,
    pub key: EntryKey,
    pub names: Vec<IndexedName>,
}

impl NamedItem {
    pub fn new(action: Named) -> NamedItem {
        NamedItem { action, key: EntryKey::for_named(action), names: action.row().names.iter().map(|n| IndexedName::new(n)).collect() }
    }
}

#[derive(Clone, Debug)]
pub struct NamedHit<T = Named> {
    pub item: Arc<NamedItem<T>>,
    /// The lookup name the best match went through when it is not the display name.
    pub matched: Option<Box<str>>,
    /// Highlights index the characters of `matched` when it is set, else of the display name.
    pub m: Match,
    pub class: u8,
    pub learned: (u32, u64),
    pub total: u32,
}

impl<T> NamedHit<T> {
    fn rank(&self) -> Rank<'_> {
        rank(&self.m, self.class, self.learned, self.total, &self.item.names[0], Tie::Named(&self.item.key))
    }
}

/// The named actions among `items` that match `q`, in the order of [`compare`].
pub fn search_named<T>(q: &Query, items: &[Arc<NamedItem<T>>], history: &History, matcher: &mut Matcher) -> Vec<NamedHit<T>> {
    let mut hits: Vec<NamedHit<T>> = items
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

/// A content action offered for what is attached, as the name search sees it (03's REQ-302): every name it is
/// found by, the display name first.
#[derive(Clone, Debug)]
pub struct ContentItem {
    pub action: ContentAction,
    pub names: Vec<IndexedName>,
}

impl ContentItem {
    pub fn new(action: ContentAction) -> ContentItem {
        let names = action.names().iter().map(|n| IndexedName::new(n)).collect();
        ContentItem { action, names }
    }
}

#[derive(Clone, Debug)]
pub struct ContentHit {
    pub action: ContentAction,
    /// The name the best match went through when it is not the display name.
    pub matched: Option<Box<str>>,
    /// Highlights index the characters of `matched` when it is set, else of the display name.
    pub m: Match,
    pub class: u8,
    /// Where it was offered: the last word of the order.
    offered: usize,
    display: IndexedName,
}

impl ContentHit {
    fn rank(&self) -> Rank<'_> {
        rank(&self.m, self.class, (0, 0), 0, &self.display, Tie::Offered(self.offered))
    }
}

/// The content actions among `items`, in offer order, that match `q`, in the order of [`compare`]: never learned,
/// never opened before (03's REQ-305).
pub fn search_content(q: &Query, items: Vec<ContentItem>, matcher: &mut Matcher) -> Vec<ContentHit> {
    let mut hits: Vec<ContentHit> = items
        .into_iter()
        .enumerate()
        .filter_map(|(offered, mut item)| {
            let (w, m) = winner(q, item.names.iter(), matcher)?;
            let matched = (w > 0).then(|| item.names[w].display.clone());
            let display = item.names.swap_remove(0);
            Some(ContentHit { action: item.action, matched, class: class(&m), m, offered, display })
        })
        .collect();
    hits.sort_by(|a, b| a.rank().cmp(&b.rank()));
    hits
}

/// One line of 03's REQ-301 first section, or of REQ-302's name search: an entry, a named action, or a content
/// action offered for what is attached.
#[derive(Clone, Debug)]
pub enum Ranked<T = Named> {
    Entry(Hit),
    Named(NamedHit<T>),
    Content(ContentHit),
}

impl<T> Ranked<T> {
    fn rank(&self) -> Rank<'_> {
        match self {
            Ranked::Entry(h) => h.rank(),
            Ranked::Named(h) => h.rank(),
            Ranked::Content(h) => h.rank(),
        }
    }
}

/// Entries, named actions and content actions in one order, the order of [`compare`] (03's 1.3 ③). Each list comes
/// sorted.
pub fn ranked<T>(entries: Vec<Hit>, named: Vec<NamedHit<T>>, content: Vec<ContentHit>) -> Vec<Ranked<T>> {
    let lists: [Vec<Ranked<T>>; 3] = [
        entries.into_iter().map(Ranked::Entry).collect(),
        named.into_iter().map(Ranked::Named).collect(),
        content.into_iter().map(Ranked::Content).collect(),
    ];
    let mut at = [0; 3];
    let mut order = Vec::with_capacity(lists.iter().map(Vec::len).sum());
    loop {
        // On a tie the earlier list goes first: entries, then named actions, then content actions.
        let mut best: Option<usize> = None;
        for (i, list) in lists.iter().enumerate() {
            let Some(head) = list.get(at[i]) else { continue };
            if best.is_none_or(|b| head.rank() < lists[b][at[b]].rank()) {
                best = Some(i);
            }
        }
        let Some(i) = best else { break };
        order.push((i, at[i]));
        at[i] += 1;
    }
    let mut lists = lists.map(|l| l.into_iter().map(Some).collect::<Vec<_>>());
    order.into_iter().map(|(i, j)| lists[i][j].take().expect("each once")).collect()
}
