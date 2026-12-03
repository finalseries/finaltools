//! User data: user items, aliases, pinned and recent lists, usage history, remembered position.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::catalog::EntryKey;
use crate::placement::PointPx;

/// The count of successful opens with one query after which an entry is learned for it (R-04).
pub const LEARN_AFTER: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserItem {
    pub path: String,
    pub is_dir: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryUse {
    pub count: u32,
    pub last: u64,
}

/// Successful opens only (REQ-57). Not capped: dropping a pair would change the order of a query the user
/// did not touch (REQ-56).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub by_query: BTreeMap<String, BTreeMap<EntryKey, QueryUse>>,
    pub totals: BTreeMap<EntryKey, u32>,
    /// A logical clock: gives "more recent" without reading the time.
    pub clock: u64,
}

impl History {
    /// (count, last) for this query and entry when the entry is learned for it, else (0, 0).
    pub fn learned(&self, query_key: &str, key: &EntryKey) -> (u32, u64) {
        match self.by_query.get(query_key).and_then(|m| m.get(key)) {
            Some(u) if u.count >= LEARN_AFTER => (u.count, u.last),
            _ => (0, 0),
        }
    }
    pub fn total(&self, key: &EntryKey) -> u32 {
        self.totals.get(key).copied().unwrap_or(0)
    }
}

/// What a removed user item leaves behind: kept only so that adding the same path back reaches the open
/// question of whether it applies again. Nothing else reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Removed {
    pub aliases: Vec<String>,
    pub by_query: BTreeMap<String, QueryUse>,
    pub total: u32,
}

impl Removed {
    fn is_empty(&self) -> bool {
        self.aliases.is_empty() && self.by_query.is_empty() && self.total == 0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserData {
    pub user_items: Vec<UserItem>,
    pub aliases: BTreeMap<EntryKey, Vec<String>>,
    /// Display order (REQ-62, REQ-63).
    pub pinned: Vec<EntryKey>,
    /// Most recent first, no duplicates (REQ-64).
    pub recents: Vec<EntryKey>,
    pub history: History,
    pub remembered_position: Option<PointPx>,
    pub removed: BTreeMap<EntryKey, Removed>,
}

impl UserData {
    /// Makes stored numbers consistent after loading: the clock is at least every recorded open.
    pub fn validate(&mut self) {
        let lasts = self.history.by_query.values().flat_map(|m| m.values()).map(|u| u.last);
        let removed = self.removed.values().flat_map(|r| r.by_query.values()).map(|u| u.last);
        self.history.clock = lasts.chain(removed).fold(self.history.clock, u64::max);
    }

    /// Adds a user item; false when one with the same path identity is already there. Nothing changes when
    /// the open question about a removed item's data is reached.
    pub fn add_user_item(&mut self, path: &str, is_dir: bool) -> bool {
        let key = EntryKey::for_user_item(path);
        if self.user_items.iter().any(|u| EntryKey::for_user_item(&u.path) == key) {
            return false;
        }
        if self.removed.contains_key(&key) {
            stop_removed_item_data_returns();
        }
        self.user_items.push(UserItem { path: path.to_string(), is_dir });
        true
    }

    /// Removes a user item from the catalog, the pinned and the recent areas (REQ-31). Its aliases and usage
    /// history no longer apply; they are set aside, not read.
    pub fn remove_user_item(&mut self, key: &EntryKey) {
        if !self.user_items.iter().any(|u| EntryKey::for_user_item(&u.path) == *key) {
            return;
        }
        self.user_items.retain(|u| EntryKey::for_user_item(&u.path) != *key);
        self.pinned.retain(|k| k != key);
        self.recents.retain(|k| k != key);
        let mut left = Removed {
            aliases: self.aliases.remove(key).unwrap_or_default(),
            by_query: BTreeMap::new(),
            total: self.history.totals.remove(key).unwrap_or(0),
        };
        for (q, m) in self.history.by_query.iter_mut() {
            if let Some(u) = m.remove(key) {
                left.by_query.insert(q.clone(), u);
            }
        }
        self.history.by_query.retain(|_, m| !m.is_empty());
        if !left.is_empty() {
            self.removed.insert(key.clone(), left);
        }
    }

    /// Empty or blank aliases are dropped; an empty list removes the entry's aliases.
    pub fn set_aliases(&mut self, key: &EntryKey, aliases: Vec<String>) {
        let list: Vec<String> = aliases.into_iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
        if list.is_empty() {
            self.aliases.remove(key);
        } else {
            self.aliases.insert(key.clone(), list);
        }
    }

    /// Adds one alias (trimmed); false when it is blank or already there.
    pub fn add_alias(&mut self, key: &EntryKey, alias: &str) -> bool {
        let alias = alias.trim();
        let list = self.aliases.entry(key.clone()).or_default();
        let added = !alias.is_empty() && !list.iter().any(|a| a == alias);
        if added {
            list.push(alias.to_string());
        }
        if list.is_empty() {
            self.aliases.remove(key);
        }
        added
    }

    /// Removes one alias; false when the entry has no such alias.
    pub fn remove_alias(&mut self, key: &EntryKey, alias: &str) -> bool {
        let Some(list) = self.aliases.get_mut(key) else { return false };
        let before = list.len();
        list.retain(|a| a != alias);
        let removed = list.len() != before;
        if list.is_empty() {
            self.aliases.remove(key);
        }
        removed
    }

    /// Appends to the pinned list (REQ-62).
    pub fn pin(&mut self, key: &EntryKey) {
        if !self.pinned.contains(key) {
            self.pinned.push(key.clone());
        }
    }

    pub fn unpin(&mut self, key: &EntryKey) {
        self.pinned.retain(|k| k != key);
    }

    /// Moves a pinned entry to `to` (clamped to the list).
    pub fn move_pinned(&mut self, key: &EntryKey, to: usize) {
        if let Some(from) = self.pinned.iter().position(|k| k == key) {
            let k = self.pinned.remove(from);
            let to = to.min(self.pinned.len());
            self.pinned.insert(to, k);
        }
    }

    pub fn remove_recent(&mut self, key: &EntryKey) {
        self.recents.retain(|k| k != key);
    }

    /// A successful open (REQ-56, REQ-64). `query_key` is `None` when it was opened from the empty view.
    pub fn record_open(&mut self, query_key: Option<&str>, key: &EntryKey) {
        let h = &mut self.history;
        h.clock = h.clock.saturating_add(1);
        let total = h.totals.entry(key.clone()).or_default();
        *total = total.saturating_add(1);
        if let Some(q) = query_key {
            let u = h.by_query.entry(q.to_string()).or_default().entry(key.clone()).or_default();
            u.count = u.count.saturating_add(1);
            u.last = h.clock;
        }
        self.recents.retain(|k| k != key);
        self.recents.insert(0, key.clone());
    }

    /// REQ-58: the recent list and every learned count go.
    pub fn clear_history(&mut self) {
        self.recents.clear();
        self.history = History::default();
        for r in self.removed.values_mut() {
            r.by_query.clear();
            r.total = 0;
        }
        self.removed.retain(|_, r| !r.is_empty());
    }
}

/// Open question: whether a removed user item's aliases and usage history apply again when its path is
/// added back.
fn stop_removed_item_data_returns() {
    todo!("GAP-11")
}
