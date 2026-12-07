//! The launcher's state machine. Events go in, effects come out; nothing here calls the operating system.
//! The Windows crate turns effects into calls and what the system reports into events.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

pub use ft_actions_core::action::{Action, Failure, Outcome as ActionOutcome};
pub use ft_actions_core::settings::ActionSettings;
pub use ft_common::summon::SummonGate;

use ft_actions_core::content::Context;
use ft_actions_core::offer::{offer, Offer};
use ft_actions_core::registry::{Builtin, ContentKind, CONTENT, NAMED};

use crate::catalog::{CatalogSnapshot, Entry, EntryKey, LaunchTarget, TargetClass};
use crate::matcher::Matcher;
use crate::placement::{dragged, place, primary_index, MonitorInfo, PlaceInput, Placement, PointPx, MAX_LINES};
use crate::search::{search, SearchSet};
use crate::settings::{Hotkey, InputRetention, Settings};
use crate::text::Query;
use crate::user::UserData;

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
    /// Open URL and go to path for the typed text (03's REQ-301 section 2).
    Recognized,
    /// One web search per enabled engine (03's REQ-301 section 3).
    WebSearch,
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

/// An action shown in the result area (03's REQ-304). Never pinned, recent or learned (03's REQ-305): nothing
/// turns it into an [`EntryKey`].
#[derive(Clone, Debug)]
pub struct ActionRow {
    pub action: Action,
    pub section: Section,
    /// Character indices to mark in the name.
    pub highlights: Vec<u32>,
}

/// What a selectable line shows: an entry or an action.
#[derive(Clone, Copy, Debug)]
pub enum Pick<'a> {
    Entry(&'a Row),
    Action(&'a ActionRow),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// REQ-52. `loading` when some source has not been scanned yet (REQ-28).
    NoMatch { loading: bool },
    /// Empty input, nothing pinned or recent (REQ-61).
    Guide { loading: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Header(Section),
    Row(usize),
    /// An index into [`View::actions`].
    Action(usize),
    Status(Status),
}

/// What the result area shows: one column of lines, with exactly one selected pick whenever there is one (REQ-67).
/// A pick is a selectable line, a row or an action; picks are counted in display order.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub rows: Vec<Row>,
    pub actions: Vec<ActionRow>,
    pub lines: Vec<Line>,
    /// The selected pick. With no action line, picks are the rows, so this is an index into `rows`.
    pub selected: Option<usize>,
    /// The first visible line (REQ-69).
    pub top: usize,
}

impl View {
    /// Every pick in display order, with its line.
    pub fn picks(&self) -> impl Iterator<Item = (usize, Pick<'_>)> + '_ {
        self.lines.iter().enumerate().filter_map(|(i, l)| match *l {
            Line::Row(r) => Some((i, Pick::Entry(&self.rows[r]))),
            Line::Action(a) => Some((i, Pick::Action(&self.actions[a]))),
            Line::Header(_) | Line::Status(_) => None,
        })
    }

    pub fn pick(&self, n: usize) -> Option<Pick<'_>> {
        self.picks().nth(n).map(|(_, p)| p)
    }

    pub fn pick_count(&self) -> usize {
        self.rows.len() + self.actions.len()
    }

    /// The line that shows pick `n`.
    pub fn line_of_pick(&self, n: usize) -> Option<usize> {
        self.picks().nth(n).map(|(l, _)| l)
    }

    /// The pick that line `line` shows; `None` for a header or a status line.
    pub fn pick_at_line(&self, line: usize) -> Option<usize> {
        self.picks().position(|(l, _)| l == line)
    }

    /// Scrolls so the selected pick, and the header right above it, are inside `visible` lines.
    fn reveal(&mut self, visible: usize) {
        let Some(s) = self.selected else { return };
        let visible = visible.max(1);
        let l = self.line_of_pick(s).unwrap_or(0);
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
    /// 03's REQ-307.
    ActionFailed { action: Action, failure: Failure },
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
    /// A click on pick `n`.
    RowClicked(usize),
    /// The item menu of pick `n`; an action has none.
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
    /// How the action of this ticket ended.
    ActionFinished { ticket: u64, outcome: ActionOutcome },
    SettingsChanged(Settings),
    /// 03's settings (spec 2.8): applied at once, never saved by the launcher.
    ActionSettingsChanged(ActionSettings),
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
    /// Run an action; its outcome comes back as `ActionFinished` with this ticket. Tickets are shared with
    /// launches.
    Run { ticket: u64, action: Action },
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
    /// Actions run and not finished, by ticket.
    running: BTreeMap<u64, Action>,
    next_ticket: u64,
    menu: Option<OpenMenu>,
    actions: ActionSettings,
}

impl Session {
    /// `monitors` must not be empty. Every action is off: the session shows what 01 alone shows.
    pub fn new(settings: Settings, user: UserData, monitors: Vec<MonitorInfo>) -> Session {
        Session::with_actions(settings, user, monitors, actions_off())
    }

    /// `monitors` must not be empty.
    pub fn with_actions(settings: Settings, user: UserData, monitors: Vec<MonitorInfo>, actions: ActionSettings) -> Session {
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
            running: BTreeMap::new(),
            next_ticket: 1,
            menu: None,
            actions,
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
    pub fn action_settings(&self) -> &ActionSettings {
        &self.actions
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
            Event::RowClicked(n) => {
                if self.visible && n < self.view.pick_count() {
                    self.view.selected = Some(n);
                    self.open(now_ms, n, &mut out);
                }
            }
            Event::RowMenu(n) => {
                // An action has no item menu (the operator's decision 7.2 for 03).
                if let (true, Some(Pick::Entry(row))) = (self.visible, self.view.pick(n)) {
                    let items = self.menu_items(row);
                    let key = row.entry.key.clone();
                    self.menu = Some(OpenMenu { key: key.clone(), items: items.clone(), query: self.row_query(row.section) });
                    self.view.selected = Some(n);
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
                    // An entry removed since the launch records nothing; neither does one removed and added back
                    // (its pending launch was told so when it was removed).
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
            Event::ActionFinished { ticket, outcome } => {
                // Nothing is recorded either way (03's REQ-305, REQ-307).
                if let (Some(action), ActionOutcome::Failed(failure)) = (self.running.remove(&ticket), outcome) {
                    out.push(Effect::Notify(Notice::ActionFailed { action, failure }));
                }
            }
            Event::ActionSettingsChanged(actions) => {
                self.actions = actions;
                self.refresh(&mut out);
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
                let n = self.view.pick_count();
                if let Some(s) = self.view.selected {
                    // Single column: wrap at both ends (REQ-68).
                    self.view.selected = Some(if key == Key::Down { (s + 1) % n } else { (s + n - 1) % n });
                    self.view.reveal(self.visible_lines());
                    out.push(Effect::Redraw);
                }
            }
            Key::Enter => {
                if let Some(s) = self.view.selected {
                    self.open(now, s, out);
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

    /// The query an open from a row of this section is learned for: none from the pinned and recent areas.
    fn row_query(&self, section: Section) -> Option<Box<str>> {
        match section {
            Section::Results => Query::parse(&self.text).map(|q| q.key),
            Section::Pinned | Section::Recent | Section::Recognized | Section::WebSearch => None,
        }
    }

    /// Opens pick `n`: an entry launches, an action runs.
    fn open(&mut self, now: u64, n: usize, out: &mut Vec<Effect>) {
        match self.view.pick(n) {
            Some(Pick::Entry(row)) => {
                let (entry, query) = (row.entry.clone(), self.row_query(row.section));
                self.launch(now, entry, query, OpenHow::Open, out);
            }
            Some(Pick::Action(a)) => {
                let action = a.action.clone();
                let ticket = self.next_ticket;
                self.next_ticket += 1;
                self.running.insert(ticket, action.clone());
                // Hidden first, as for a launch, so a window the action opens keeps the foreground (03's REQ-306).
                self.hide(now, !action.opens_window(), out);
                out.push(Effect::Run { ticket, action });
            }
            None => {}
        }
    }

    /// Builds the launch request before anything changes.
    fn launch(&mut self, now: u64, entry: Arc<Entry>, query: Option<Box<str>>, how: OpenHow, out: &mut Vec<Effect>) {
        let built = match how {
            OpenHow::Open => Some((LaunchRequest::Open(entry.launch_target().clone()), true)),
            OpenHow::RunAsAdmin => Some((LaunchRequest::RunAsAdmin(entry.launch_target().clone()), true)),
            OpenHow::OpenLocation => entry.location.as_ref().map(|path| (LaunchRequest::OpenLocation { path: path.clone() }, false)),
        };
        let Some((request, learns)) = built else { return };
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.pending.insert(ticket, Pending { key: entry.key.clone(), query, learns });
        // Hide first, then launch, so the launched window keeps the foreground (REQ-72, REQ-77).
        self.hide(now, false, out);
        out.push(Effect::Launch { ticket, request });
    }

    fn menu_items(&self, r: &Row) -> Vec<MenuItem> {
        let e = &r.entry;
        let mut items = Vec::new();
        // An entry whose target is a protocol address has no location, so its menu has no "open location"
        // (the code owner's answer of 2026-12-04); the rest of its menu is as for any entry.
        if e.location.is_some() {
            items.push(MenuItem::OpenLocation);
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
            MenuItem::OpenLocation => self.launch(now, entry, None, OpenHow::OpenLocation, out),
            MenuItem::RunAsAdmin => self.launch(now, entry, menu.query, OpenHow::RunAsAdmin, out),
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
                // A launch of this entry that has not finished belongs to the entry, not to its path: when it
                // finishes it records nothing, even if the same path has been added back by then.
                for p in self.pending.values_mut().filter(|p| p.key == key) {
                    p.learns = false;
                }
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
    /// selected (REQ-67).
    fn rebuild_view(&mut self) {
        let mut view = self.build_view();
        view.selected = if view.pick_count() == 0 { None } else { Some(0) };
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
                // 03's REQ-301: the recognized actions, then the web searches. With nothing attached and no front
                // window, nothing joins the name search.
                if let Offer::Query { searched, after } = offer(&Context { attached: None, typed: &self.text, window: None }, &self.actions) {
                    debug_assert!(searched.is_empty());
                    for c in after {
                        let section = if c.kind() == ContentKind::WebSearch { Section::WebSearch } else { Section::Recognized };
                        view.lines.push(Line::Action(view.actions.len()));
                        view.actions.push(ActionRow { action: Action::Content(c), section, highlights: Vec::new() });
                    }
                }
                if view.pick_count() == 0 {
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
    // While "search local apps" is off, entries from the REQ-20 sources are not shown in either area; their
    // pins and recents stay recorded, so turning the setting on shows them again in the same order (the
    // code owner's answer of 2026-12-04). The display limits apply to what is shown.
    let resolve = |k: &EntryKey| set.get(k).map(|i| i.entry.clone()).filter(|e| settings.search_local_apps || !e.is_system());
    let pinned: Vec<Arc<Entry>> = user.pinned.iter().filter_map(resolve).take(settings.pinned_limit as usize).collect();
    let recent: Vec<Arc<Entry>> = if settings.show_recents {
        user.recents
            .iter()
            .filter(|k| !user.pinned.contains(k))
            .filter_map(resolve)
            .take(settings.recents_limit as usize)
            .collect()
    } else {
        Vec::new()
    };
    (pinned, recent)
}

#[derive(Clone, Copy)]
enum OpenHow {
    Open,
    RunAsAdmin,
    OpenLocation,
}

/// The settings of a session from [`Session::new`]: every action off and no engine, so it shows what 01 alone
/// shows.
fn actions_off() -> ActionSettings {
    let named = NAMED.iter().map(|r| Builtin::from(r.action));
    let content = CONTENT.iter().map(|r| Builtin::from(r.kind));
    ActionSettings { engines: Vec::new(), disabled: named.chain(content).collect(), ..ActionSettings::default() }
}
