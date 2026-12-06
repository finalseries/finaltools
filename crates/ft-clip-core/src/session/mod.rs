//! The history window's state machine (plan 1.6, as far as it is pure). Events go in, effects come out; nothing
//! here calls the operating system, reads the clipboard or searches. The window crate turns effects into calls,
//! runs searches on its worker and answers with events.
//!
//! What it decides: summon and hide (REQ-248, REQ-250 to REQ-253, REQ-255), the list under the query and the
//! type filter (REQ-265, REQ-269, REQ-271, REQ-272), the highlight (REQ-258, REQ-273, REQ-274, REQ-290), keys and
//! mouse (REQ-275 to REQ-278), the item and window menus and the clear dialog (REQ-276, REQ-277, REQ-292, REQ-293),
//! the take and what follows it (REQ-279 to REQ-286), and where the window goes (REQ-257, WIN-201 to WIN-204).

pub mod layout;

use ft_common::placement::{MonitorInfo, PlaceInput, Placement, PointPx};
use ft_common::summon::{Hotkey, SummonGate, SummonPosition};
use ft_common::text::Query;

use crate::history::{Clear, Refusal, Written};
use crate::model::{ItemId, Kind, Zone};
use crate::search::names::RowText;
use crate::search::Filter;
use crate::settings::TakeMode;
use layout::{dragged, place, Layout};

/// One item of the history as the window lists it, in the zone order of REQ-227, none expired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemInfo {
    pub id: ItemId,
    pub kind: Kind,
    pub zone: Zone,
}

/// The keys the window acts on. Any other key belongs to the search box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
    Tab,
    /// The application (menu) key.
    Apps,
    F10,
    P,
    D,
    M,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    pub const NONE: Mods = Mods { ctrl: false, shift: false, alt: false };
    pub const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
    pub const SHIFT: Mods = Mods { ctrl: false, shift: true, alt: false };
}

/// The item menu (REQ-276). Each entry has the key the menu shows beside it (REQ-277).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Paste,
    CopyOnly,
    Pin,
    Unpin,
    Delete,
}

impl MenuItem {
    /// The equivalent key, shown beside the entry. None is a single key that edits text in the search box.
    pub fn key(self) -> (Key, Mods) {
        match self {
            MenuItem::Paste => (Key::Enter, Mods::CTRL),
            MenuItem::CopyOnly => (Key::Enter, Mods::SHIFT),
            MenuItem::Pin | MenuItem::Unpin => (Key::P, Mods::CTRL),
            MenuItem::Delete => (Key::D, Mods::CTRL),
        }
    }

    pub fn key_label(self) -> &'static str {
        match self {
            MenuItem::Paste => "Ctrl+Enter",
            MenuItem::CopyOnly => "Shift+Enter",
            MenuItem::Pin | MenuItem::Unpin => "Ctrl+P",
            MenuItem::Delete => "Ctrl+D",
        }
    }
}

/// The window menu's clear commands (REQ-292): 清空全部, then one per kind.
pub const CLEAR_SCOPES: [Option<Kind>; 4] = [None, Some(Kind::Text), Some(Kind::Image), Some(Kind::Files)];

/// The key that opens the window menu.
pub const WINDOW_MENU_KEY: (Key, Mods) = (Key::M, Mods::CTRL);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// 默认取用动作 (REQ-278).
    pub take: TakeMode,
    /// 01's 呼出位置, which the history window follows (REQ-257).
    pub position: SummonPosition,
    pub hotkey: Hotkey,
}

/// What the list area shows when it has no row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The history is empty (REQ-256).
    Empty,
    /// Nothing matches the query and the filter (REQ-271).
    NoMatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: ItemId,
    pub kind: Kind,
    pub zone: Zone,
    /// What the row shows of a hit, with its marks (REQ-270); `None` shows the summary.
    pub text: Option<RowText>,
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub rows: Vec<Row>,
    /// Exactly one row is highlighted whenever there is a row (REQ-273).
    pub selected: Option<usize>,
    /// The first visible row (REQ-274).
    pub top: usize,
    pub status: Option<Status>,
    pub filter: Filter,
}

impl Default for View {
    fn default() -> View {
        View { rows: Vec::new(), selected: None, top: 0, status: None, filter: Filter::All }
    }
}

impl View {
    pub fn selected_id(&self) -> Option<ItemId> {
        self.selected.and_then(|s| self.rows.get(s)).map(|r| r.id)
    }

    fn reveal(&mut self, visible: usize) {
        let Some(s) = self.selected else { return };
        let visible = visible.max(1);
        if s < self.top {
            self.top = s;
        }
        if s >= self.top + visible {
            self.top = s + 1 - visible;
        }
    }
}

/// A search for the worker to run: the items `filter` admits that hit the query in the box, in zone order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub generation: u64,
    pub query: String,
    pub filter: Filter,
}

/// One hit of a search answer, with the row text the worker made for it when the row is on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: ItemId,
    pub text: Option<RowText>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The history hotkey is taken by another program (REQ-249).
    HotkeyUnavailable(Hotkey),
    /// An operation did not happen (REQ-236, REQ-243, REQ-245, REQ-286).
    Refused(Refusal),
    /// A file take left out paths that are gone (REQ-245).
    SkippedPaths(u32),
    /// A paste could not be sent because the focus did not go back to the original window, or there was none: the
    /// content is on the clipboard, to be pasted by hand (REQ-282).
    PasteByHand,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The history hotkey was pressed; `focused` says whether the window has the keyboard focus.
    Hotkey { focused: bool, at: PlaceInput },
    HotkeyRegistered { ok: bool },
    /// The other mode takes the window (REQ-255): hide without giving the focus back.
    Replaced,
    TextChanged(String),
    /// `composing` is set while an input method holds uncommitted text (REQ-272, 01's REQ-54).
    Key { key: Key, mods: Mods, composing: bool },
    RowClicked(usize),
    RowDoubleClicked(usize),
    RowMenu(usize),
    FilterChosen(Filter),
    /// A choice from the item menu shown for `id`; nothing happens once the item is gone.
    MenuChosen { id: ItemId, item: MenuItem },
    /// A menu closed without a choice.
    MenuClosed,
    /// A clear command of the window menu (REQ-292).
    WindowMenuChosen(Option<Kind>),
    /// The clear dialog's answer; `None` when the user cancelled (REQ-292, REQ-293).
    ClearAnswered(Option<Clear>),
    /// The window lost activation (REQ-252).
    Deactivated,
    DragEnded { top_left: PointPx, monitor: usize },
    MonitorsChanged(Vec<MonitorInfo>),
    SettingsChanged(Settings),
    /// The history as it now is (REQ-258), in zone order.
    HistoryChanged(Vec<ItemInfo>),
    /// The answer to the search request of `generation`.
    Found { generation: u64, hits: Vec<Hit> },
    /// The outcome of the take last requested.
    TakeDone(Result<Written, Refusal>),
    /// What became of the paste after a take: `sent` when the original window had the foreground and got one paste
    /// chord (REQ-280, REQ-283); otherwise no input was sent (REQ-282).
    Pasted { sent: bool },
    /// A pin, unpin, delete or clear did not happen, or the preview found a text damaged and the engine removed
    /// it (REQ-243).
    Refused(Refusal),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Show at this placement, focused, with an empty search box (REQ-248, REQ-250).
    Show { placement: Placement, layout: Layout },
    /// The window is shown without the keyboard focus and its hotkey was pressed: bring it to the front with the
    /// focus in the search box, where it is and as it is (REQ-248).
    Focus,
    /// `restore_origin`: give the focus back to the original window (REQ-251, REQ-253, REQ-279).
    Hide { restore_origin: bool },
    Move { placement: Placement, layout: Layout },
    SetText(String),
    Redraw,
    Search(Request),
    /// Put this item on the clipboard (REQ-279 to REQ-281); answered by [`Event::TakeDone`].
    Take { id: ItemId, mode: TakeMode },
    /// After a take written in paste mode: one paste to the original window (REQ-280, REQ-284); answered by
    /// [`Event::Pasted`].
    Paste,
    /// After a take written in copy-only mode: no paste, and a modifier the user still holds triggers nothing in the
    /// original window when released (REQ-279, REQ-284).
    Settle,
    Pin(ItemId),
    Unpin(ItemId),
    Delete(ItemId),
    Clear(Clear),
    ShowItemMenu { id: ItemId, items: Vec<MenuItem> },
    ShowWindowMenu(Vec<Option<Kind>>),
    /// The clear dialog for this scope, its 同时移除置顶项 box off (REQ-293).
    AskClear(Option<Kind>),
    Notify(Notice),
    /// Keep this as the history window's remembered position (REQ-257).
    SaveRemembered(PointPx),
}

/// Why the list is rebuilt: a new query or filter highlights the first row (REQ-273); a change of the history
/// keeps the highlighted item (REQ-258).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Reset,
    Keep,
}

pub struct Session {
    settings: Settings,
    monitors: Vec<MonitorInfo>,
    gate: Box<dyn SummonGate>,
    items: Vec<ItemInfo>,
    visible: bool,
    text: String,
    view: View,
    placement: Option<Placement>,
    remembered: Option<PointPx>,
    generation: u64,
    pending: Option<(u64, Reason)>,
    /// A menu or the clear dialog is open: losing activation to it does not hide the window.
    modal: bool,
    /// A take was requested and has not been answered.
    taking: Option<TakeMode>,
}

impl Session {
    /// `monitors` must not be empty. `remembered` is the history window's own remembered position.
    pub fn new(settings: Settings, monitors: Vec<MonitorInfo>, remembered: Option<PointPx>, gate: Box<dyn SummonGate>) -> Session {
        Session {
            settings,
            monitors,
            gate,
            items: Vec::new(),
            visible: false,
            text: String::new(),
            view: View::default(),
            placement: None,
            remembered,
            generation: 0,
            pending: None,
            modal: false,
            taking: None,
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn view(&self) -> &View {
        &self.view
    }
    pub fn placement(&self) -> Option<&Placement> {
        self.placement.as_ref()
    }
    /// Whether the rows wait for the answer to the box's current query (REQ-272): until it comes, they are the
    /// previous query's.
    pub fn searching(&self) -> bool {
        self.pending.is_some()
    }

    pub fn layout(&self) -> Option<Layout> {
        self.placement.as_ref().map(layout::layout)
    }
    pub fn remembered(&self) -> Option<PointPx> {
        self.remembered
    }
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn handle(&mut self, event: Event) -> Vec<Effect> {
        let mut out = Vec::new();
        match event {
            Event::Hotkey { focused, at } => {
                if self.visible && focused {
                    self.hide(true, &mut out);
                } else if self.visible {
                    // Shown without the keyboard focus: back to the front, not a new summon, so the text, the filter
                    // and the highlight stay (REQ-248; REQ-250 does not apply). The gate is not asked here: the surface
                    // asks it for this press (`ft_common::surface::gate_heeded`, the code owner's ruling of 2026-12-06).
                    out.push(Effect::Focus);
                } else if self.gate.allows_summon() {
                    self.summon(at, &mut out);
                }
            }
            Event::HotkeyRegistered { ok } => {
                if !ok {
                    out.push(Effect::Notify(Notice::HotkeyUnavailable(self.settings.hotkey)));
                }
            }
            Event::Replaced => {
                if self.visible {
                    self.hide(false, &mut out);
                }
            }
            Event::TextChanged(text) => {
                if self.visible {
                    self.text = text;
                    self.refresh(Reason::Reset, &mut out);
                }
            }
            Event::Key { key, mods, composing } => {
                if self.visible && !composing {
                    self.key(key, mods, &mut out);
                }
            }
            Event::RowClicked(row) => {
                if self.visible && row < self.view.rows.len() {
                    self.select(row, &mut out);
                }
            }
            Event::RowDoubleClicked(row) => {
                if self.visible && row < self.view.rows.len() {
                    self.select(row, &mut out);
                    self.take(self.settings.take, &mut out);
                }
            }
            Event::RowMenu(row) => {
                if self.visible && row < self.view.rows.len() {
                    self.select(row, &mut out);
                    self.item_menu(&mut out);
                }
            }
            Event::FilterChosen(filter) => {
                if self.visible && filter != self.view.filter {
                    self.view.filter = filter;
                    self.refresh(Reason::Reset, &mut out);
                }
            }
            Event::MenuChosen { id, item } => {
                self.modal = false;
                if let Some(row) = self.view.rows.iter().position(|r| r.id == id).filter(|_| self.visible) {
                    self.act(row, item, &mut out);
                }
            }
            Event::MenuClosed => self.modal = false,
            Event::WindowMenuChosen(scope) => {
                if self.visible {
                    self.modal = true;
                    out.push(Effect::AskClear(scope));
                }
            }
            Event::ClearAnswered(answer) => {
                self.modal = false;
                if let Some(clear) = answer {
                    out.push(Effect::Clear(clear));
                }
            }
            Event::Deactivated => {
                if self.visible && !self.modal {
                    self.hide(false, &mut out);
                }
            }
            Event::DragEnded { top_left, monitor } => {
                if self.visible {
                    let p = dragged(top_left, monitor, &self.monitors);
                    let at = PointPx { x: p.x, y: p.y };
                    self.remembered = Some(at);
                    self.placement = Some(p);
                    let l = layout::layout(&p);
                    self.view.reveal(l.rows as usize);
                    out.push(Effect::Move { placement: p, layout: l });
                    out.push(Effect::SaveRemembered(at));
                }
            }
            Event::MonitorsChanged(monitors) => {
                if !monitors.is_empty() {
                    self.monitors = monitors;
                }
            }
            Event::SettingsChanged(settings) => self.settings = settings,
            Event::HistoryChanged(items) => {
                self.items = items;
                if self.visible {
                    self.refresh(Reason::Keep, &mut out);
                }
            }
            Event::Found { generation, hits } => {
                if let Some((_, reason)) = self.pending.filter(|(g, _)| *g == generation) {
                    self.pending = None;
                    let rows = hits
                        .into_iter()
                        .filter_map(|h| {
                            let info = self.items.iter().find(|i| i.id == h.id)?;
                            Some(Row { id: h.id, kind: info.kind, zone: info.zone, text: h.text })
                        })
                        .collect();
                    self.apply(rows, reason);
                    out.push(Effect::Redraw);
                }
            }
            Event::TakeDone(result) => {
                if let Some(mode) = self.taking.take() {
                    match result {
                        // Hidden meanwhile (Esc, the other mode, another window activated): the content is on the
                        // clipboard and nothing is pasted into whatever is in front now (REQ-282).
                        Ok(_) if !self.visible => {}
                        Ok(written) => {
                            self.hide(true, &mut out);
                            out.push(if mode == TakeMode::Paste { Effect::Paste } else { Effect::Settle });
                            if written.skipped_paths > 0 {
                                out.push(Effect::Notify(Notice::SkippedPaths(written.skipped_paths)));
                            }
                        }
                        // The window stays; the item is unchanged (REQ-243, REQ-245, REQ-286).
                        Err(refusal) => out.push(Effect::Notify(Notice::Refused(refusal))),
                    }
                }
            }
            Event::Pasted { sent } => {
                if !sent {
                    out.push(Effect::Notify(Notice::PasteByHand));
                }
            }
            Event::Refused(refusal) => out.push(Effect::Notify(Notice::Refused(refusal))),
        }
        out
    }

    fn summon(&mut self, at: PlaceInput, out: &mut Vec<Effect>) {
        let p = place(self.settings.position, at, self.remembered, &self.monitors);
        if let Some(r) = p.new_remembered {
            self.remembered = Some(r);
            out.push(Effect::SaveRemembered(r));
        }
        self.placement = Some(p);
        self.visible = true;
        self.modal = false;
        self.taking = None;
        // REQ-250: an empty box, 全部, the first row.
        self.text.clear();
        self.view = View::default();
        out.push(Effect::Show { placement: p, layout: layout::layout(&p) });
        self.refresh(Reason::Reset, out);
    }

    fn hide(&mut self, restore_origin: bool, out: &mut Vec<Effect>) {
        self.visible = false;
        self.modal = false;
        self.pending = None;
        out.push(Effect::Hide { restore_origin });
    }

    fn visible_rows(&self) -> usize {
        self.placement.as_ref().map_or(1, |p| layout::layout(p).rows as usize)
    }

    fn select(&mut self, row: usize, out: &mut Vec<Effect>) {
        self.view.selected = Some(row);
        self.view.reveal(self.visible_rows());
        out.push(Effect::Redraw);
    }

    /// Rebuilds the list for the box's query and the filter: at once for the empty query, else by a search
    /// request whose answer only counts if no later request was made (REQ-272).
    fn refresh(&mut self, reason: Reason, out: &mut Vec<Effect>) {
        self.generation += 1;
        let filter = self.view.filter;
        let row = |i: &ItemInfo| Row { id: i.id, kind: i.kind, zone: i.zone, text: None };
        match Query::parse(&self.text) {
            None => {
                self.pending = None;
                let rows = self.items.iter().filter(|i| filter.admits(i.kind)).map(row).collect();
                self.apply(rows, reason);
            }
            Some(_) => {
                self.pending = Some((self.generation, reason));
                if reason == Reason::Keep {
                    // Items that are gone leave the list at once (REQ-258, REQ-290); new hits come with the answer.
                    let rows = self
                        .view
                        .rows
                        .iter()
                        .filter_map(|r| self.items.iter().find(|i| i.id == r.id).map(|i| Row { zone: i.zone, ..r.clone() }))
                        .collect();
                    self.apply(rows, Reason::Keep);
                }
                out.push(Effect::Search(Request { generation: self.generation, query: self.text.clone(), filter }));
            }
        }
        out.push(Effect::Redraw);
    }

    /// Shows `rows`. A reset highlights the first; otherwise the highlighted item stays highlighted, or, when it
    /// is gone, the one after it, else the one before it (REQ-258, REQ-290).
    fn apply(&mut self, rows: Vec<Row>, reason: Reason) {
        let old = std::mem::take(&mut self.view.rows);
        let selected = match (reason, self.view.selected) {
            (Reason::Keep, Some(s)) if s < old.len() => {
                let find = |id: ItemId| rows.iter().position(|r| r.id == id);
                find(old[s].id)
                    .or_else(|| old[s + 1..].iter().find_map(|r| find(r.id)))
                    .or_else(|| old[..s].iter().rev().find_map(|r| find(r.id)))
                    .or((!rows.is_empty()).then_some(0))
            }
            _ => {
                self.view.top = 0;
                (!rows.is_empty()).then_some(0)
            }
        };
        self.view.status = match (rows.is_empty(), self.items.is_empty()) {
            (false, _) => None,
            (true, true) => Some(Status::Empty),
            (true, false) => Some(Status::NoMatch),
        };
        self.view.rows = rows;
        self.view.selected = selected;
        if self.view.top >= self.view.rows.len() {
            self.view.top = 0;
        }
        self.view.reveal(self.visible_rows());
    }

    fn key(&mut self, key: Key, mods: Mods, out: &mut Vec<Effect>) {
        match (key, mods) {
            (Key::Down | Key::Up, Mods::NONE) => {
                let n = self.view.rows.len();
                if let Some(s) = self.view.selected {
                    // One column: wrap at both ends (REQ-274).
                    let next = if key == Key::Down { (s + 1) % n } else { (s + n - 1) % n };
                    self.select(next, out);
                }
            }
            (Key::Enter, Mods::NONE) => self.take(self.settings.take, out),
            (Key::Enter, Mods::CTRL) => self.take(TakeMode::Paste, out),
            (Key::Enter, Mods::SHIFT) => self.take(TakeMode::CopyOnly, out),
            (Key::Escape, Mods::NONE) => {
                // REQ-253.
                if self.text.is_empty() {
                    self.hide(true, out);
                } else {
                    self.text.clear();
                    out.push(Effect::SetText(String::new()));
                    self.refresh(Reason::Reset, out);
                }
            }
            (Key::Tab, Mods::NONE) | (Key::Tab, Mods::SHIFT) => {
                let f = if mods.shift { self.view.filter.prev() } else { self.view.filter.next() };
                self.view.filter = f;
                self.refresh(Reason::Reset, out);
            }
            (Key::Apps, Mods::NONE) | (Key::F10, Mods::SHIFT) => self.item_menu(out),
            (Key::P, Mods::CTRL) => {
                if let Some(s) = self.view.selected {
                    let item = if self.view.rows[s].zone == Zone::Pinned { MenuItem::Unpin } else { MenuItem::Pin };
                    self.act(s, item, out);
                }
            }
            (Key::D, Mods::CTRL) => {
                if let Some(s) = self.view.selected {
                    self.act(s, MenuItem::Delete, out);
                }
            }
            (Key::M, Mods::CTRL) => {
                self.modal = true;
                out.push(Effect::ShowWindowMenu(CLEAR_SCOPES.to_vec()));
            }
            _ => {}
        }
    }

    fn item_menu(&mut self, out: &mut Vec<Effect>) {
        let Some(s) = self.view.selected else { return };
        let r = &self.view.rows[s];
        let pin = if r.zone == Zone::Pinned { MenuItem::Unpin } else { MenuItem::Pin };
        self.modal = true;
        out.push(Effect::ShowItemMenu { id: r.id, items: vec![MenuItem::Paste, MenuItem::CopyOnly, pin, MenuItem::Delete] });
    }

    fn act(&mut self, row: usize, item: MenuItem, out: &mut Vec<Effect>) {
        let id = self.view.rows[row].id;
        match item {
            MenuItem::Paste | MenuItem::CopyOnly => {
                self.view.selected = Some(row);
                self.take(if item == MenuItem::Paste { TakeMode::Paste } else { TakeMode::CopyOnly }, out);
            }
            MenuItem::Pin => out.push(Effect::Pin(id)),
            MenuItem::Unpin => out.push(Effect::Unpin(id)),
            MenuItem::Delete => out.push(Effect::Delete(id)),
        }
    }

    /// One take at a time: the window stays shown until it is answered (REQ-286).
    fn take(&mut self, mode: TakeMode, out: &mut Vec<Effect>) {
        if self.taking.is_some() {
            return;
        }
        if let Some(id) = self.view.selected_id() {
            self.taking = Some(mode);
            out.push(Effect::Take { id, mode });
        }
    }
}
