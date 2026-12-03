//! The launcher's state machine. Events go in, effects come out; nothing here calls the operating system.
//! The Windows crate turns effects into calls and what the system reports into events.

use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::Arc;

use crate::catalog::{CatalogSnapshot, Entry, EntryKey, LaunchTarget, TargetClass};
use crate::matcher::Matcher;
use crate::placement::{dragged, place, MonitorInfo, PlaceInput, Placement, PointPx, MAX_LINES};
use crate::search::{search, SearchSet};
use crate::settings::{Hotkey, InputRetention, Settings};
use crate::text::Query;
use crate::user::UserData;

/// Asked before a hotkey press summons the window (WIN-10). 04-preferences supplies the do-not-disturb
/// rule; until then every press is allowed.
pub trait SummonGate {
    fn allows_summon(&self) -> bool;
}

pub struct AllowAll;

impl SummonGate for AllowAll {
    fn allows_summon(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Results,
    Pinned,
    Recent,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub entry: Arc<Entry>,
    pub section: Section,
    /// The alias the match went through (REQ-34).
    pub alias: Option<Box<str>>,
    /// Character indices to mark in the alias when `alias` is set, else in the display name (REQ-51).
    pub highlights: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// REQ-52. `loading` when some source has not been scanned yet (REQ-28).
    NoMatch { loading: bool },
    /// Empty input, nothing pinned or recent (REQ-61).
    Guide { loading: bool },
    /// The result for this input depends on an open question in the specification, so none is shown.
    Unresolved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Header(Section),
    Row(usize),
    Status(Status),
}

/// What the result area shows: one column of lines, with exactly one selected row whenever there is a row
/// (REQ-67).
#[derive(Clone, Debug, Default)]
pub struct View {
    pub rows: Vec<Row>,
    pub lines: Vec<Line>,
    pub selected: Option<usize>,
    /// The first visible line (REQ-69).
    pub top: usize,
}

impl View {
    fn line_of(&self, row: usize) -> usize {
        self.lines.iter().position(|l| *l == Line::Row(row)).unwrap_or(0)
    }

    /// Scrolls so the selected row, and the header right above it, are inside `visible` lines.
    fn reveal(&mut self, visible: usize) {
        let Some(s) = self.selected else { return };
        let visible = visible.max(1);
        let l = self.line_of(s);
        let first = if l > 0 && matches!(self.lines[l - 1], Line::Header(_)) { l - 1 } else { l };
        if first < self.top {
            self.top = first;
        }
        if l >= self.top + visible {
            self.top = l + 1 - visible;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    OpenLocation,
    RunAsAdmin,
    Pin,
    Unpin,
    RemoveFromRecents,
    RemoveUserItem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchRequest {
    Open(LaunchTarget),
    RunAsAdmin(LaunchTarget),
    /// Open the folder that holds `path` with `path` selected (REQ-76).
    OpenLocation { path: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchOutcome {
    Started,
    Failed,
    /// The user said no to the elevation prompt (REQ-75).
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    HotkeyUnavailable(Hotkey),
    LaunchFailed { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    AddUserItem { path: String, is_dir: bool },
    RemoveUserItem(EntryKey),
    SetAliases(EntryKey, Vec<String>),
    ClearHistory,
    Pin(EntryKey),
    Unpin(EntryKey),
    MovePinned { key: EntryKey, to: usize },
    RemoveRecent(EntryKey),
}

#[derive(Clone, Debug)]
pub enum Event {
    /// The hotkey was pressed; `focused` says whether the window has the keyboard focus.
    Hotkey { focused: bool, at: PlaceInput },
    /// The program was started again while running (REQ-07).
    SecondInstance { at: PlaceInput },
    HotkeyRegistered { ok: bool },
    TextChanged(String),
    /// `composing` is set while an input method holds uncommitted text (REQ-54).
    Key { key: Key, composing: bool },
    RowClicked(usize),
    RowMenu(usize),
    MenuChosen { row: usize, item: MenuItem },
    /// The window lost activation (REQ-03).
    Deactivated,
    DragEnded { top_left: PointPx, monitor: usize },
    CatalogReady(Arc<CatalogSnapshot>),
    /// Whether each user item's path exists (REQ-32).
    UserItemsChecked(Vec<(EntryKey, bool)>),
    LaunchFinished { ticket: u64, outcome: LaunchOutcome },
    SettingsChanged(Settings),
    MonitorsChanged(Vec<MonitorInfo>),
    Command(Command),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Show (or bring back to the front) at this placement with this input text, focused.
    Show { placement: Placement, text: String },
    /// `restore_previous`: give the focus back to the window that had it before the summon (REQ-02).
    Hide { restore_previous: bool },
    SetText(String),
    Redraw,
    Move(Placement),
    Launch { ticket: u64, request: LaunchRequest },
    ShowMenu { row: usize, items: Vec<MenuItem> },
    Notify(Notice),
    RegisterHotkey(Hotkey),
    SaveSettings,
    SaveUserData,
}

struct Pending {
    key: EntryKey,
    query: Option<Box<str>>,
    learns: bool,
}

pub struct Session {
    settings: Settings,
    user: UserData,
    catalog: Arc<CatalogSnapshot>,
    missing: HashSet<EntryKey>,
    set: SearchSet,
    matcher: Matcher,
    monitors: Vec<MonitorInfo>,
    visible: bool,
    text: String,
    hidden_at: Option<u64>,
    placement: Option<Placement>,
    view: View,
    pending: BTreeMap<u64, Pending>,
    next_ticket: u64,
}

impl Session {
    /// `monitors` must not be empty.
    pub fn new(settings: Settings, user: UserData, monitors: Vec<MonitorInfo>) -> Session {
        let catalog = Arc::new(CatalogSnapshot::default());
        let missing = HashSet::new();
        let set = SearchSet::new(&catalog, &user, &missing);
        Session {
            settings,
            user,
            catalog,
            missing,
            set,
            matcher: Matcher::new(),
            monitors,
            visible: false,
            text: String::new(),
            hidden_at: None,
            placement: None,
            view: View::default(),
            pending: BTreeMap::new(),
            next_ticket: 1,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    pub fn user(&self) -> &UserData {
        &self.user
    }
    pub fn view(&self) -> &View {
        &self.view
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn placement(&self) -> Option<&Placement> {
        self.placement.as_ref()
    }
    pub fn catalog(&self) -> &Arc<CatalogSnapshot> {
        &self.catalog
    }

    /// `now_ms` is a monotonic clock in milliseconds.
    pub fn handle(&mut self, now_ms: u64, event: Event) -> Vec<Effect> {
        let mut out = Vec::new();
        match event {
            Event::Hotkey { focused, at } => {
                if self.visible && focused {
                    self.hide(now_ms, true, &mut out);
                } else {
                    self.summon(now_ms, at, &mut out);
                }
            }
            Event::SecondInstance { at } => self.summon(now_ms, at, &mut out),
            Event::HotkeyRegistered { ok } => {
                if !ok {
                    out.push(Effect::Notify(Notice::HotkeyUnavailable(self.settings.hotkey)));
                }
            }
            Event::TextChanged(text) => {
                self.text = text;
                self.refresh(&mut out);
            }
            Event::Key { key, composing } => {
                if self.visible && !composing {
                    self.key(now_ms, key, &mut out);
                }
            }
            Event::RowClicked(row) => {
                if self.visible && row < self.view.rows.len() {
                    self.view.selected = Some(row);
                    self.open(now_ms, row, Action::Open, &mut out);
                }
            }
            Event::RowMenu(row) => {
                if self.visible && row < self.view.rows.len() {
                    self.view.selected = Some(row);
                    out.push(Effect::Redraw);
                    out.push(Effect::ShowMenu { row, items: self.menu_items(row) });
                }
            }
            Event::MenuChosen { row, item } => {
                if self.visible && row < self.view.rows.len() {
                    self.menu_chosen(now_ms, row, item, &mut out);
                }
            }
            Event::Deactivated => {
                if self.visible {
                    self.hide(now_ms, false, &mut out);
                }
            }
            Event::DragEnded { top_left, monitor } => {
                let p = dragged(top_left, monitor, &self.monitors);
                self.user.remembered_position = Some(PointPx { x: p.x, y: p.y });
                self.placement = Some(p);
                self.view.reveal(p.max_lines as usize);
                out.push(Effect::Move(p));
                out.push(Effect::SaveUserData);
            }
            Event::CatalogReady(snapshot) => {
                self.catalog = snapshot;
                self.rebuild_set();
                self.refresh(&mut out);
            }
            Event::UserItemsChecked(list) => {
                for (key, exists) in list {
                    if exists {
                        self.missing.remove(&key);
                    } else {
                        self.missing.insert(key);
                    }
                }
                self.rebuild_set();
                self.refresh(&mut out);
            }
            Event::LaunchFinished { ticket, outcome } => {
                if let Some(p) = self.pending.remove(&ticket) {
                    match outcome {
                        LaunchOutcome::Started if p.learns => {
                            self.user.record_open(p.query.as_deref(), &p.key);
                            out.push(Effect::SaveUserData);
                            self.refresh(&mut out);
                        }
                        LaunchOutcome::Started | LaunchOutcome::Cancelled => {}
                        LaunchOutcome::Failed => {
                            let name = self.set.get(&p.key).map_or_else(|| p.key.as_str().to_string(), |i| i.entry.name.display.to_string());
                            out.push(Effect::Notify(Notice::LaunchFailed { name }));
                        }
                    }
                }
            }
            Event::SettingsChanged(settings) => {
                if settings.hotkey != self.settings.hotkey {
                    out.push(Effect::RegisterHotkey(settings.hotkey));
                }
                self.settings = settings;
                out.push(Effect::SaveSettings);
                self.refresh(&mut out);
            }
            Event::MonitorsChanged(monitors) => {
                if !monitors.is_empty() {
                    self.monitors = monitors;
                }
            }
            Event::Command(c) => self.command(c, &mut out),
        }
        out
    }

    fn summon(&mut self, now: u64, at: PlaceInput, out: &mut Vec<Effect>) {
        if self.visible {
            if let Some(placement) = self.placement {
                out.push(Effect::Show { placement, text: self.text.clone() });
                return;
            }
        }
        // REQ-08: hidden for longer than the retention time clears the text; up to it keeps it.
        let keep = match self.settings.input_retention {
            InputRetention::Immediately => false,
            InputRetention::Never => true,
            InputRetention::After { seconds } => {
                self.hidden_at.is_none_or(|h| now.saturating_sub(h) <= u64::from(seconds) * 1000)
            }
        };
        if !keep {
            self.text.clear();
        }
        let placement = place(self.settings.summon_position, at, self.user.remembered_position, &self.monitors);
        if let Some(p) = placement.new_remembered {
            self.user.remembered_position = Some(p);
            out.push(Effect::SaveUserData);
        }
        self.placement = Some(placement);
        self.visible = true;
        self.rebuild_view();
        out.push(Effect::Show { placement, text: self.text.clone() });
    }

    fn hide(&mut self, now: u64, restore_previous: bool, out: &mut Vec<Effect>) {
        self.visible = false;
        self.hidden_at = Some(now);
        out.push(Effect::Hide { restore_previous });
    }

    fn key(&mut self, now: u64, key: Key, out: &mut Vec<Effect>) {
        match key {
            Key::Down | Key::Up => {
                let n = self.view.rows.len();
                if let Some(s) = self.view.selected {
                    // Single column: wrap at both ends (REQ-68).
                    self.view.selected = Some(if key == Key::Down { (s + 1) % n } else { (s + n - 1) % n });
                    self.view.reveal(self.visible_lines());
                    out.push(Effect::Redraw);
                }
            }
            Key::Enter => {
                if let Some(s) = self.view.selected {
                    self.open(now, s, Action::Open, out);
                }
            }
            Key::Escape => {
                // REQ-04.
                if self.text.is_empty() {
                    self.hide(now, true, out);
                } else {
                    self.text.clear();
                    out.push(Effect::SetText(String::new()));
                    self.refresh(out);
                }
            }
        }
    }

    fn open(&mut self, now: u64, row: usize, action: Action, out: &mut Vec<Effect>) {
        let r = &self.view.rows[row];
        let entry = r.entry.clone();
        let query = match r.section {
            Section::Results => Query::parse(&self.text).map(|q| q.key),
            Section::Pinned | Section::Recent => None,
        };
        let (request, learns) = match action {
            Action::Open => (LaunchRequest::Open(entry.launch.clone()), true),
            Action::RunAsAdmin => (LaunchRequest::RunAsAdmin(entry.launch.clone()), true),
            Action::OpenLocation => match &entry.location {
                Some(path) => (LaunchRequest::OpenLocation { path: path.clone() }, false),
                None => return,
            },
        };
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.pending.insert(ticket, Pending { key: entry.key.clone(), query, learns });
        // Hide first, then launch, so the launched window keeps the foreground (REQ-72, REQ-77).
        self.hide(now, false, out);
        out.push(Effect::Launch { ticket, request });
    }

    fn menu_items(&self, row: usize) -> Vec<MenuItem> {
        let r = &self.view.rows[row];
        let e = &r.entry;
        let mut items = Vec::new();
        if e.location.is_some() {
            items.push(MenuItem::OpenLocation);
        }
        match e.target_class {
            TargetClass::Exe => items.push(MenuItem::RunAsAdmin),
            TargetClass::Script => items.extend(run_as_admin_for_script()),
            TargetClass::Other => {}
        }
        items.push(if self.user.pinned.contains(&e.key) { MenuItem::Unpin } else { MenuItem::Pin });
        if r.section == Section::Recent {
            items.push(MenuItem::RemoveFromRecents);
        }
        if !e.is_system() {
            items.push(MenuItem::RemoveUserItem);
        }
        items
    }

    fn menu_chosen(&mut self, now: u64, row: usize, item: MenuItem, out: &mut Vec<Effect>) {
        if !self.menu_items(row).contains(&item) {
            return;
        }
        let key = self.view.rows[row].entry.key.clone();
        match item {
            MenuItem::OpenLocation => self.open(now, row, Action::OpenLocation, out),
            MenuItem::RunAsAdmin => self.open(now, row, Action::RunAsAdmin, out),
            MenuItem::Pin => self.command(Command::Pin(key), out),
            MenuItem::Unpin => self.command(Command::Unpin(key), out),
            MenuItem::RemoveFromRecents => self.command(Command::RemoveRecent(key), out),
            MenuItem::RemoveUserItem => self.command(Command::RemoveUserItem(key), out),
        }
    }

    fn command(&mut self, c: Command, out: &mut Vec<Effect>) {
        let mut set_changed = false;
        match c {
            Command::AddUserItem { path, is_dir } => set_changed = self.user.add_user_item(&path, is_dir),
            Command::RemoveUserItem(key) => {
                self.user.remove_user_item(&key);
                self.missing.remove(&key);
                set_changed = true;
            }
            Command::SetAliases(key, list) => {
                self.user.set_aliases(&key, list);
                set_changed = true;
            }
            Command::ClearHistory => self.user.clear_history(),
            Command::Pin(key) => self.user.pin(&key),
            Command::Unpin(key) => self.user.unpin(&key),
            Command::MovePinned { key, to } => self.user.move_pinned(&key, to),
            Command::RemoveRecent(key) => self.user.remove_recent(&key),
        }
        if set_changed {
            self.rebuild_set();
        }
        out.push(Effect::SaveUserData);
        self.refresh(out);
    }

    fn rebuild_set(&mut self) {
        self.set = SearchSet::new(&self.catalog, &self.user, &self.missing);
    }

    fn visible_lines(&self) -> usize {
        self.placement.map_or(MAX_LINES, |p| p.max_lines) as usize
    }

    fn refresh(&mut self, out: &mut Vec<Effect>) {
        if self.visible {
            self.rebuild_view();
            out.push(Effect::Redraw);
        }
    }

    /// Results for the current text, or the pinned and recent areas when it is empty. The first row is
    /// selected (REQ-67).
    fn rebuild_view(&mut self) {
        let loading = !self.catalog.all_scanned();
        let mut view = View::default();
        match Query::parse(&self.text) {
            Some(q) => {
                // The one search call. A marker reached inside it ends this query in the unresolved state;
                // the next input searches again. Any other panic goes on.
                let (set, history, include_apps) = (&self.set, &self.user.history, self.settings.search_local_apps);
                let matcher = &mut self.matcher;
                match catch_unwind(AssertUnwindSafe(|| search(&q, set, history, include_apps, matcher))) {
                    Ok(hits) => {
                        for h in hits {
                            view.lines.push(Line::Row(view.rows.len()));
                            view.rows.push(Row { entry: h.entry, section: Section::Results, alias: h.alias, highlights: h.m.highlights });
                        }
                        if view.rows.is_empty() {
                            view.lines.push(Line::Status(Status::NoMatch { loading }));
                        }
                    }
                    Err(payload) if is_marker(payload.as_ref()) => {
                        self.matcher = Matcher::new();
                        view.lines.push(Line::Status(Status::Unresolved));
                    }
                    Err(payload) => resume_unwind(payload),
                }
            }
            None => {
                let (pinned, recent) = self.empty_lists();
                for (section, list) in [(Section::Pinned, pinned), (Section::Recent, recent)] {
                    if list.is_empty() {
                        continue;
                    }
                    view.lines.push(Line::Header(section));
                    for entry in list {
                        view.lines.push(Line::Row(view.rows.len()));
                        view.rows.push(Row { entry, section, alias: None, highlights: Vec::new() });
                    }
                }
                if view.rows.is_empty() {
                    view.lines.push(Line::Status(Status::Guide { loading }));
                }
            }
        }
        view.selected = if view.rows.is_empty() { None } else { Some(0) };
        self.view = view;
    }

    /// The pinned area in its order and the recent area most recent first, each cut to its limit; recent
    /// leaves out pinned entries (REQ-61 to REQ-66). Keys with no entry right now are skipped, not dropped.
    fn empty_lists(&self) -> (Vec<Arc<Entry>>, Vec<Arc<Entry>>) {
        let resolve = |k: &EntryKey| self.set.get(k).map(|i| i.entry.clone());
        let pinned: Vec<Arc<Entry>> = self.user.pinned.iter().filter_map(resolve).collect();
        let recent: Vec<Arc<Entry>> = if self.settings.show_recents {
            self.user.recents.iter().filter(|k| !self.user.pinned.contains(k)).filter_map(resolve).collect()
        } else {
            Vec::new()
        };
        if !self.settings.search_local_apps {
            stop_if_app_entries_listed(&pinned, &recent);
        }
        let cut = |mut v: Vec<Arc<Entry>>, n: u16| {
            v.truncate(n as usize);
            v
        };
        (cut(pinned, self.settings.pinned_limit), cut(recent, self.settings.recents_limit))
    }
}

/// A panic from an open question's marker, as opposed to any other panic.
fn is_marker(payload: &(dyn std::any::Any + Send)) -> bool {
    let text = payload.downcast_ref::<String>().map(String::as_str).or_else(|| payload.downcast_ref::<&str>().copied());
    text.is_some_and(|t| t.starts_with("not yet implemented"))
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    RunAsAdmin,
    OpenLocation,
}

/// Open question: whether pinned and recent entries from the system sources show while searching local apps
/// is off. Stops only when such an entry would be listed.
fn stop_if_app_entries_listed(pinned: &[Arc<Entry>], recent: &[Arc<Entry>]) {
    if pinned.iter().chain(recent).any(|e| e.is_system()) {
        todo!("GAP-05");
    }
}

/// Open question: whether a `.com`, `.bat` or `.cmd` target offers run as administrator.
fn run_as_admin_for_script() -> Option<MenuItem> {
    todo!("GAP-08")
}
