//! Entries, the per-source catalog builder and the immutable snapshot the UI searches (REQ-20 to REQ-28).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::filter::{keep_shortcut, keep_url};
use crate::name::IndexedName;
use crate::pathkey::{extension, file_name, parent, PathKey};

/// Persistent identity of an entry; pins, recents, history and aliases refer to entries by it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntryKey(pub Box<str>);

impl EntryKey {
    pub fn new(s: impl Into<Box<str>>) -> EntryKey {
        EntryKey(s.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// Keys of entries that come from the REQ-20 sources.
    pub fn is_system(&self) -> bool {
        !self.0.starts_with("item|")
    }
    pub fn for_user_item(path: &str) -> EntryKey {
        EntryKey::new(format!("item|{}", PathKey::from_windows_path(path).as_str()))
    }
}

/// The REQ-20 sources, in the order that decides which duplicate survives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceId {
    StartMenuUser,
    StartMenuCommon,
    DesktopUser,
    DesktopCommon,
    PackagedApps,
}

pub const SOURCES: [SourceId; 5] =
    [SourceId::StartMenuUser, SourceId::StartMenuCommon, SourceId::DesktopUser, SourceId::DesktopCommon, SourceId::PackagedApps];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Shortcut,
    AppProtocol,
    PackagedApp,
    UserFile,
    UserFolder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchTarget {
    /// Hand this file to the shell. For a shortcut it is the shortcut file itself, so the shell applies the
    /// shortcut's own arguments and start directory (REQ-73).
    ShellFile { file: String, working_dir: Option<String> },
    /// A packaged app, started through its application id.
    Packaged { app_id: String },
}

/// What kind of file the launch target is, for the run-as-administrator item (REQ-71).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetClass {
    /// `.exe`, `.com`, `.bat`, `.cmd`: an executable entry.
    Exe,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: EntryKey,
    pub kind: EntryKind,
    pub source: Option<SourceId>,
    pub name: IndexedName,
    /// Shown under the name when two entries share a name (REQ-24).
    pub detail: Option<String>,
    pub launch: LaunchTarget,
    /// The file "open location" selects (REQ-76); `None` when there is no file to point at.
    pub location: Option<String>,
    pub target_class: TargetClass,
    /// A user item whose path is gone (REQ-32).
    pub broken: bool,
    /// Two or more shortcuts of the source this entry launches from disagree on their arguments or start
    /// directory. Shortcuts of later sources never count: the first source's shortcut is the one launched.
    pub launch_settings_disagree: bool,
}

impl Entry {
    pub fn is_system(&self) -> bool {
        self.source.is_some()
    }

    /// What a launch of this entry hands to the system (REQ-73). Every launch request is built from this.
    pub fn launch_target(&self) -> &LaunchTarget {
        stop_if_launch_settings_disagree(self);
        &self.launch
    }
}

/// Shortcuts that share display name and target are one entry (REQ-24). When they disagree on arguments or
/// start directory, the code owner's answer of 2026-12-04 decides by source: the shortcut of the first source
/// in the order user Start menu, common Start menu, user desktop, public desktop is launched, by "open" and by
/// "run as administrator" alike (`CatalogBuilder::build` picks it). That answer does not say which one wins
/// when the disagreeing shortcuts come from that same first source, so building the launch request stops here
/// in that case only. Arguments are compared as written; start directories as paths.
fn stop_if_launch_settings_disagree(e: &Entry) {
    if e.launch_settings_disagree {
        todo!("GAP-07");
    }
}

/// One item as a source scan found it, before filtering and dedupe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawItem {
    pub source: SourceId,
    /// The shortcut or Internet shortcut file; `None` for packaged apps.
    pub file: Option<String>,
    /// The name the shell shows (REQ-23).
    pub display_name: String,
    pub target: RawTarget,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawTarget {
    File { path: String, arguments: String, working_dir: String },
    Url { url: String, scheme_has_handler: bool },
    Packaged { app_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanOutcome {
    Ok(Vec<RawItem>),
    /// The folder was read, but these shortcut files in it could not be: each keeps the item it gave in an
    /// earlier scan, if any, and the source is scanned again later (REQ-27).
    Partial { items: Vec<RawItem>, unreadable: Vec<String> },
    Failed,
    TimedOut,
}

impl ScanOutcome {
    /// Whether the source should be scanned again soon.
    pub fn needs_retry(&self) -> bool {
        !matches!(self, ScanOutcome::Ok(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceHealth {
    NeverScanned,
    Fresh,
    /// The last scan failed or timed out; the items of the last good scan are kept (REQ-27).
    Stale,
}

/// Immutable; shared between the indexer and the UI thread.
#[derive(Debug, Default)]
pub struct CatalogSnapshot {
    pub entries: Vec<Arc<Entry>>,
    pub by_key: HashMap<EntryKey, usize>,
    pub health: BTreeMap<SourceId, SourceHealth>,
}

impl CatalogSnapshot {
    /// Every source has been scanned at least once (REQ-28: the empty view says entries are still loading
    /// until then).
    pub fn all_scanned(&self) -> bool {
        SOURCES.iter().all(|s| self.health.get(s).is_some_and(|h| *h != SourceHealth::NeverScanned))
    }
    pub fn get(&self, key: &EntryKey) -> Option<&Arc<Entry>> {
        self.by_key.get(key).map(|&i| &self.entries[i])
    }
}

/// Owned by the indexer thread only.
#[derive(Debug, Default)]
pub struct CatalogBuilder {
    items: BTreeMap<SourceId, Vec<RawItem>>,
    health: BTreeMap<SourceId, SourceHealth>,
}

impl CatalogBuilder {
    pub fn new() -> CatalogBuilder {
        CatalogBuilder::default()
    }

    /// `Ok` replaces that source's items; `Partial` replaces them too but keeps the earlier items of the files
    /// that could not be read; `Failed` and `TimedOut` keep the previous ones (REQ-27). A source never loses an
    /// item because one of its files could not be read. Returns whether the source's items or health changed,
    /// that is, whether a build now can differ from the one before.
    pub fn apply(&mut self, source: SourceId, outcome: ScanOutcome) -> bool {
        let (items, health) = match outcome {
            ScanOutcome::Ok(items) => (Some(items), SourceHealth::Fresh),
            ScanOutcome::Partial { mut items, unreadable } => {
                let unreadable: std::collections::HashSet<&str> = unreadable.iter().map(String::as_str).collect();
                if let Some(old) = self.items.get(&source) {
                    items.extend(old.iter().filter(|it| it.file.as_deref().is_some_and(|f| unreadable.contains(f))).cloned());
                }
                (Some(items), SourceHealth::Stale)
            }
            ScanOutcome::Failed | ScanOutcome::TimedOut => (None, SourceHealth::Stale),
        };
        let mut changed = self.health.insert(source, health) != Some(health);
        if let Some(items) = items {
            if self.items.get(&source) != Some(&items) {
                self.items.insert(source, items);
                changed = true;
            }
        }
        changed
    }

    /// The items the source holds now.
    pub fn items(&self, source: SourceId) -> &[RawItem] {
        self.items.get(&source).map_or(&[], Vec::as_slice)
    }

    pub fn health(&self, source: SourceId) -> SourceHealth {
        self.health.get(&source).copied().unwrap_or(SourceHealth::NeverScanned)
    }

    /// Filter, dedupe and index. Deterministic: the same items give the same snapshot.
    pub fn build(&self) -> CatalogSnapshot {
        // REQ-24: one entry per display name, compared as shown, and target. Folding is for matching only.
        let mut groups: BTreeMap<(String, String), Vec<&RawItem>> = BTreeMap::new();
        for items in self.items.values() {
            for it in items {
                if let Some(identity) = target_identity(it) {
                    groups.entry((it.display_name.clone(), identity)).or_default().push(it);
                }
            }
        }
        let mut entries: Vec<Entry> = Vec::new();
        for ((display, identity), mut group) in groups {
            group.sort_by(|a, b| (a.source, &a.file).cmp(&(b.source, &b.file)));
            // `group[0]` is a shortcut of the first source in `SourceId` order, which is the order the code
            // owner gave on 2026-12-04 for shortcuts that disagree; the entry launches that shortcut file.
            let mut entry = entry_from(group[0], &display, &identity);
            let first_source: Vec<&RawItem> = group.iter().copied().filter(|it| it.source == group[0].source).collect();
            entry.launch_settings_disagree = launch_settings_differ(&first_source);
            entries.push(entry);
        }
        // Same name, other target: show where each one points (REQ-24, SRC-11).
        let mut by_name: HashMap<Box<str>, usize> = HashMap::new();
        for e in &entries {
            *by_name.entry(e.name.display.clone()).or_default() += 1;
        }
        for e in &mut entries {
            if by_name[&e.name.display] > 1 {
                e.detail = Some(detail_of(e));
            }
        }
        entries.sort_by(|a, b| (&a.name.folded, &a.key).cmp(&(&b.name.folded, &b.key)));
        let entries: Vec<Arc<Entry>> = entries.into_iter().map(Arc::new).collect();
        let by_key = entries.iter().enumerate().map(|(i, e)| (e.key.clone(), i)).collect();
        let mut health = BTreeMap::new();
        for s in SOURCES {
            health.insert(s, self.health(s));
        }
        CatalogSnapshot { entries, by_key, health }
    }
}

fn launch_settings_differ(group: &[&RawItem]) -> bool {
    let settings = |it: &RawItem| match &it.target {
        RawTarget::File { arguments, working_dir, .. } => {
            (arguments.clone(), PathKey::from_windows_path(working_dir))
        }
        _ => (String::new(), PathKey::from_windows_path("")),
    };
    let Some((head, rest)) = group.split_first() else { return false };
    let first = settings(head);
    rest.iter().any(|it| settings(it) != first)
}

/// The target identity of a kept item, or `None` when the filter drops it.
fn target_identity(it: &RawItem) -> Option<String> {
    match &it.target {
        RawTarget::File { path, arguments, .. } => {
            keep_shortcut(path, arguments).then(|| format!("file|{}", PathKey::from_windows_path(path).as_str()))
        }
        RawTarget::Url { url, scheme_has_handler } => keep_url(url, *scheme_has_handler).then(|| format!("url|{url}")),
        RawTarget::Packaged { app_id } => Some(format!("app|{app_id}")),
    }
}

fn entry_from(it: &RawItem, display: &str, identity: &str) -> Entry {
    let name = IndexedName::new(&it.display_name);
    let file = it.file.clone();
    match &it.target {
        RawTarget::File { path, .. } => Entry {
            key: EntryKey::new(format!("lnk|{}|{display}", &identity["file|".len()..])),
            kind: EntryKind::Shortcut,
            source: Some(it.source),
            name,
            detail: None,
            launch: LaunchTarget::ShellFile { file: file.unwrap_or_else(|| path.clone()), working_dir: None },
            location: Some(path.clone()),
            target_class: class_of(path),
            broken: false,
            launch_settings_disagree: false,
        },
        RawTarget::Url { url, .. } => Entry {
            key: EntryKey::new(format!("url|{url}|{display}")),
            kind: EntryKind::AppProtocol,
            source: Some(it.source),
            name,
            detail: None,
            launch: LaunchTarget::ShellFile { file: file.unwrap_or_else(|| url.clone()), working_dir: None },
            location: None,
            target_class: TargetClass::Other,
            broken: false,
            launch_settings_disagree: false,
        },
        RawTarget::Packaged { app_id } => Entry {
            key: EntryKey::new(format!("app|{app_id}")),
            kind: EntryKind::PackagedApp,
            source: Some(it.source),
            name,
            detail: None,
            launch: LaunchTarget::Packaged { app_id: app_id.clone() },
            location: None,
            target_class: TargetClass::Other,
            broken: false,
            launch_settings_disagree: false,
        },
    }
}

fn detail_of(e: &Entry) -> String {
    match (&e.location, &e.launch) {
        (Some(p), _) => p.clone(),
        (None, LaunchTarget::Packaged { app_id }) => app_id.clone(),
        (None, LaunchTarget::ShellFile { file, .. }) => file.clone(),
    }
}

pub fn class_of(path: &str) -> TargetClass {
    match extension(path).as_deref() {
        Some("exe" | "com" | "bat" | "cmd") => TargetClass::Exe,
        _ => TargetClass::Other,
    }
}

/// The entry for a user-added file or folder (REQ-30). Its default name is the file or folder name.
pub fn user_entry(path: &str, is_dir: bool, exists: bool) -> Entry {
    Entry {
        key: EntryKey::for_user_item(path),
        kind: if is_dir { EntryKind::UserFolder } else { EntryKind::UserFile },
        source: None,
        name: IndexedName::new(file_name(path)),
        detail: None,
        launch: LaunchTarget::ShellFile {
            file: path.to_string(),
            // An executable starts in its own folder (REQ-73, O-11); for anything else the system decides.
            working_dir: if !is_dir && class_of(path) == TargetClass::Exe { parent(path).map(str::to_string) } else { None },
        },
        location: Some(path.to_string()),
        target_class: if is_dir { TargetClass::Other } else { class_of(path) },
        broken: !exists,
        launch_settings_disagree: false,
    }
}
