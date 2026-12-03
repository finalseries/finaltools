//! The launcher's state machine. Events go in, effects come out; nothing here calls the operating system.
//! The Windows crate turns effects into calls and what the system reports into events.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::Arc;

use crate::catalog::{CatalogSnapshot, Entry, EntryKey, EntryKind, LaunchTarget, TargetClass};
use crate::matcher::Matcher;
use crate::placement::{dragged, place, primary_index, MonitorInfo, PlaceInput, Placement, PointPx, MAX_LINES};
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

/// The item menu of one entry (REQ-71, REQ-31 to REQ-34).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    OpenLocation,
    RunAsAdmin,
    Pin,
    Unpin,
    RemoveFromRecents,
    RemoveUserItem,
    AddAlias,
    /// Removes this alias of the entry.
    RemoveAlias(String),
}

/// The window menu, opened outside the input box and the rows (implementer-chosen means for REQ-30, REQ-58).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowItem {
    AddFile,
    AddFolder,
    ClearHistory,
}

pub const WINDOW_ITEMS: [WindowItem; 3] = [WindowItem::AddFile, WindowItem::AddFolder, WindowItem::ClearHistory];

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
    /// How this entry launches depends on an open question in the specification; nothing was launched.
    LaunchUnresolved { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    AddUserItem { path: String, is_dir: bool },
    RemoveUserItem(EntryKey),
    SetAliases(EntryKey, Vec<String>),
    AddAlias { key: EntryKey, alias: String },
    RemoveAlias { key: EntryKey, alias: String },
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
    /// A choice from the item menu shown for this entry; it does nothing once the entry is gone.
    MenuChosen { key: EntryKey, item: MenuItem },
    WindowMenu,
    WindowMenuChosen(WindowItem),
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
    /// Show the item menu of this entry, at the selected row.
    ShowMenu { key: EntryKey, items: Vec<MenuItem> },
    ShowWindowMenu(Vec<WindowItem>),
    /// Ask for the text of a new alias of this entry; the answer comes back as `Command::AddAlias`.
    AskAlias { key: EntryKey, name: String },
    /// Ask for a file (or a folder) to add; the answer comes back as `Command::AddUserItem`.
    PickPath { folder: bool },
    Notify(Notice),
    RegisterHotkey(Hotkey),
    SaveSettings,
    SaveUserData,
}

/// The item menu last shown, bound to its entry.
#[derive(Clone)]
struct OpenMenu {
    key: EntryKey,
    items: Vec<MenuItem>,
    /// The query an open from this menu is learned for.
    query: Option<Box<str>>,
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
    menu: Option<OpenMenu>,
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
            menu: None,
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
                    // Built before anything changes: the builder can reach an open question.
                    let items = self.menu_items(row);
                    let key = self.view.rows[row].entry.key.clone();
                    self.menu = Some(OpenMenu { key: key.clone(), items: items.clone(), query: self.row_query(row) });
                    self.view.selected = Some(row);
                    out.push(Effect::Redraw);
                    out.push(Effect::ShowMenu { key, items });
                }
            }
            Event::MenuChosen { key, item } => {
                if self.visible {
                    self.menu_chosen(now_ms, key, item, &mut out);
                }
            }
            Event::WindowMenu => {
                if self.visible {
                    out.push(Effect::ShowWindowMenu(WINDOW_ITEMS.to_vec()));
                }
            }
            Event::WindowMenuChosen(item) => {
                if self.visible {
                    match item {
                        WindowItem::AddFile => out.push(Effect::PickPath { folder: false }),
                        WindowItem::AddFolder => out.push(Effect::PickPath { folder: true }),
                        WindowItem::ClearHistory => self.command(Command::ClearHistory, &mut out),
                    }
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
                    // An entry removed since the launch records nothing.
                    let exists = self.set.get(&p.key).is_some();
                    match outcome {
                        LaunchOutcome::Started if p.learns && exists => {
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
                    let moved = match (self.visible, self.placement) {
                        (true, Some(p)) => Some(self.placed_again(p, &monitors)),
                        _ => None,
                    };
                    self.monitors = monitors;
                    if let Some(p) = moved {
                        if let Some(r) = p.new_remembered {
                            self.user.remembered_position = Some(r);
                            out.push(Effect::SaveUserData);
                        }
                        self.placement = Some(p);
                        self.view.reveal(p.max_lines as usize);
                        out.push(Effect::Move(p));
                    }
                }
            }
            Event::Command(c) => self.command(c, &mut out),
        }
        out
    }

    /// A visible window after the monitors changed: kept on the monitor that holds most of it, sized for it
    /// and moved inside its work area; placed afresh when no monitor holds any of it.
    fn placed_again(&self, p: Placement, monitors: &[MonitorInfo]) -> Placement {
        let rect = p.max_rect();
        let best = monitors.iter().enumerate().map(|(i, m)| (m.bounds.overlap(&rect), Reverse(i))).max();
        match best {
            Some((area, Reverse(i))) if area > 0 => dragged(PointPx { x: p.x, y: p.y }, i, monitors),
            _ => {
                let primary = primary_index(monitors);
                let at = PlaceInput { pointer_monitor: primary, foreground_monitor: primary };
                place(self.settings.summon_position, at, self.user.remembered_position, monitors)
            }
        }
    }

    fn summon(&mut self, now: u64, at: PlaceInput, out: &mut Vec<Effect>) {
        if self.visible {
            if let Some(placement) = self.placement {
                out.push(Effect::Show { placement, text: self.text.clone() });
                return;
            }
        }
        // Placed before anything changes: placing can reach an open question.
        let placement = place(self.settings.summon_position, at, self.user.remembered_position, &self.monitors);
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
        self.menu = None;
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

    /// The query an open from this row is learned for: none from the pinned and recent areas.
    fn row_query(&self, row: usize) -> Option<Box<str>> {
        match self.view.rows[row].section {
            Section::Results => Query::parse(&self.text).map(|q| q.key),
            Section::Pinned | Section::Recent => None,
        }
    }

    fn open(&mut self, now: u64, row: usize, action: Action, out: &mut Vec<Effect>) {
        let entry = self.view.rows[row].entry.clone();
        let query = self.row_query(row);
        self.launch(now, entry, query, action, out);
    }

    /// Builds the launch request before anything changes. A marker reached while building it is contained here:
    /// nothing is launched or recorded, the window stays, and a notice says why. Any other panic goes on.
    fn launch(&mut self, now: u64, entry: Arc<Entry>, query: Option<Box<str>>, action: Action, out: &mut Vec<Effect>) {
        let built = catch_unwind(AssertUnwindSafe(|| match action {
            Action::Open => Some((LaunchRequest::Open(entry.launch_target().clone()), true)),
            Action::RunAsAdmin => Some((LaunchRequest::RunAsAdmin(entry.launch_target().clone()), true)),
            Action::OpenLocation => entry.location.as_ref().map(|path| (LaunchRequest::OpenLocation { path: path.clone() }, false)),
        }));
        let (request, learns) = match built {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(payload) if is_marker(payload.as_ref()) => {
                out.push(Effect::Notify(Notice::LaunchUnresolved { name: entry.name.display.to_string() }));
                return;
            }
            Err(payload) => resume_unwind(payload),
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
        } else if e.kind == EntryKind::AppProtocol {
            items.extend(open_location_for_protocol());
        }
        if e.target_class == TargetClass::Exe {
            items.push(MenuItem::RunAsAdmin);
        }
        items.push(if self.user.pinned.contains(&e.key) { MenuItem::Unpin } else { MenuItem::Pin });
        items.push(MenuItem::AddAlias);
        items.extend(self.user.aliases.get(&e.key).into_iter().flatten().map(|a| MenuItem::RemoveAlias(a.clone())));
        if r.section == Section::Recent {
            items.push(MenuItem::RemoveFromRecents);
        }
        if !e.is_system() {
            items.push(MenuItem::RemoveUserItem);
        }
        items
    }

    /// A choice is acted on only when it was offered for this entry in the menu last shown and the entry is
    /// still there.
    fn menu_chosen(&mut self, now: u64, key: EntryKey, item: MenuItem, out: &mut Vec<Effect>) {
        let Some(menu) = self.menu.clone() else { return };
        if menu.key != key || !menu.items.contains(&item) {
            return;
        }
        let Some(entry) = self.set.get(&key).map(|i| i.entry.clone()) else {
            self.menu = None;
            return;
        };
        match item {
            MenuItem::OpenLocation => self.launch(now, entry, None, Action::OpenLocation, out),
            MenuItem::RunAsAdmin => self.launch(now, entry, menu.query, Action::RunAsAdmin, out),
            MenuItem::Pin => self.command(Command::Pin(key), out),
            MenuItem::Unpin => self.command(Command::Unpin(key), out),
            MenuItem::RemoveFromRecents => self.command(Command::RemoveRecent(key), out),
            MenuItem::RemoveUserItem => self.command(Command::RemoveUserItem(key), out),
            MenuItem::AddAlias => out.push(Effect::AskAlias { key, name: entry.name.display.to_string() }),
            MenuItem::RemoveAlias(alias) => self.command(Command::RemoveAlias { key, alias }, out),
        }
        self.menu = None;
    }

    /// The in-process commands; a settings module calls the same ones. A command about an entry that is not
    /// there does nothing.
    fn command(&mut self, c: Command, out: &mut Vec<Effect>) {
        let mut set_changed = false;
        let exists = |s: &Self, k: &EntryKey| s.set.get(k).is_some();
        match c {
            Command::AddUserItem { path, is_dir } => set_changed = self.user.add_user_item(&path, is_dir),
            Command::RemoveUserItem(key) => {
                self.user.remove_user_item(&key);
                self.missing.remove(&key);
                set_changed = true;
            }
            Command::SetAliases(key, list) => {
                if !exists(self, &key) {
                    return;
                }
                self.user.set_aliases(&key, list);
                set_changed = true;
            }
            Command::AddAlias { key, alias } => {
                if !exists(self, &key) {
                    return;
                }
                set_changed = self.user.add_alias(&key, &alias);
            }
            Command::RemoveAlias { key, alias } => set_changed = self.user.remove_alias(&key, &alias),
            Command::ClearHistory => self.user.clear_history(),
            Command::Pin(key) => {
                if !exists(self, &key) {
                    return;
                }
                self.user.pin(&key);
            }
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
    /// selected (REQ-67). A marker reached while the view is built ends in the unresolved state, here and
    /// nowhere else, so the event that asked for the view still completes; the next input builds it again.
    /// Any other panic goes on.
    fn rebuild_view(&mut self) {
        let built = catch_unwind(AssertUnwindSafe(|| self.build_view()));
        let mut view = match built {
            Ok(view) => view,
            Err(payload) if is_marker(payload.as_ref()) => {
                self.matcher = Matcher::new();
                View { lines: vec![Line::Status(Status::Unresolved)], ..View::default() }
            }
            Err(payload) => resume_unwind(payload),
        };
        view.selected = if view.rows.is_empty() { None } else { Some(0) };
        self.view = view;
    }

    fn build_view(&mut self) -> View {
        let loading = !self.catalog.all_scanned();
        let mut view = View::default();
        match Query::parse(&self.text) {
            Some(q) => {
                let hits = search(&q, &self.set, &self.user.history, self.settings.search_local_apps, &mut self.matcher);
                for h in hits {
                    view.lines.push(Line::Row(view.rows.len()));
                    view.rows.push(Row { entry: h.entry, section: Section::Results, alias: h.alias, highlights: h.m.highlights });
                }
                if view.rows.is_empty() {
                    view.lines.push(Line::Status(Status::NoMatch { loading }));
                }
            }
            None => {
                let (pinned, recent) = empty_areas(&self.set, &self.user, &self.settings);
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
        view
    }
}

/// The pinned area in its order and the recent area most recent first, each cut to its limit; recent leaves
/// out pinned entries (REQ-61 to REQ-66). Keys with no entry right now are skipped, not dropped.
pub fn empty_areas(set: &SearchSet, user: &UserData, settings: &Settings) -> (Vec<Arc<Entry>>, Vec<Arc<Entry>>) {
    let resolve = |k: &EntryKey| set.get(k).map(|i| i.entry.clone());
    let pinned: Vec<Arc<Entry>> = user.pinned.iter().filter_map(resolve).collect();
    let recent: Vec<Arc<Entry>> = if settings.show_recents {
        user.recents.iter().filter(|k| !user.pinned.contains(k)).filter_map(resolve).collect()
    } else {
        Vec::new()
    };
    let (pl, rl) = (settings.pinned_limit as usize, settings.recents_limit as usize);
    let cut = |v: &[Arc<Entry>], n: usize| v.iter().take(n).cloned().collect::<Vec<_>>();
    let shown = (cut(&pinned, pl), cut(&recent, rl));
    if !settings.search_local_apps {
        let users = |v: &[Arc<Entry>]| v.iter().filter(|e| !e.is_system()).cloned().collect::<Vec<_>>();
        let without = (cut(&users(&pinned), pl), cut(&users(&recent), rl));
        let keys = |l: &[Arc<Entry>]| l.iter().map(|e| e.key.clone()).collect::<Vec<_>>();
        if keys(&shown.0) != keys(&without.0) || keys(&shown.1) != keys(&without.1) {
            stop_app_entries_while_apps_off();
        }
    }
    shown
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
/// is off. Reached only when the two answers list different entries.
fn stop_app_entries_while_apps_off() {
    todo!("GAP-05")
}

/// Open question: what "open location" opens for an entry whose target is a protocol address.
fn open_location_for_protocol() -> Option<MenuItem> {
    todo!("GAP-10")
}
