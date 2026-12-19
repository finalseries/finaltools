//! The launcher's state machine. Events go in, effects come out; nothing here calls the operating system.
//! The Windows crate turns effects into calls and what the system reports into events.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::sync::{Arc, OnceLock};

pub use ft_actions_core::action::{Action, Failure, Outcome as ActionOutcome, Power};
pub use ft_actions_core::settings::ActionSettings;
pub use ft_actions_core::tools::Rgb;
pub use ft_common::summon::SummonGate;

use ft_actions_core::content::{Attached, Context, FileRef, FrontWindow, ItemKind};
use ft_actions_core::offer::{offer, ContentAction, Offer};
use ft_actions_core::registry::{Builtin, ContentKind, Named, CONTENT, NAMED};
use ft_actions_core::settings::BringIn;

use crate::catalog::{CatalogSnapshot, Entry, EntryKey, LaunchTarget, TargetClass};
use crate::matcher::Matcher;
use crate::name::IndexedName;
use crate::placement::{dragged, place, primary_index, MonitorInfo, PlaceInput, Placement, PointPx, MAX_LINES};
use crate::search::{ranked, search, search_content, search_named, ContentItem, NamedItem, Ranked, SearchSet};
use crate::settings::{Hotkey, InputRetention, Settings};
use ft_common::summon::SummonPosition;
use crate::text::Query;
use crate::user::{UserData, UserItem};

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
    /// Sent only on an empty box with something attached (03's REQ-330); the box takes every other.
    Backspace,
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
    /// Copy path and open in terminal on the window in front at summon, below the pinned and recent areas, with no
    /// header (03's REQ-303).
    Front,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub entry: Arc<Entry>,
    pub section: Section,
    /// The alias the match went through (REQ-34).
    pub alias: Option<Box<str>>,
    /// A system synonym when it won the match.
    pub matched: Option<Box<str>>,
    /// Character indices in the winning alias, synonym or display name (REQ-51).
    pub highlights: Vec<u32>,
}

/// Host-provided names are indexed just like built-ins. Keys stay stable across replacements.
#[derive(Clone, Debug)]
pub struct Extension {
    pub key: EntryKey,
    pub display: &'static str,
    pub aliases: &'static [&'static str],
    pub glyph: char,
}

#[derive(Clone, Debug)]
pub struct ExtensionRow {
    pub extension: Extension,
    pub section: Section,
    pub highlights: Vec<u32>,
    pub matched: Option<Box<str>>,
}

#[derive(Clone, Debug)]
enum Source {
    Builtin(Named),
    Extension(Extension),
}

/// An action shown in the result area (03's REQ-304). Only a named action can be pinned, recent or learned
/// (03's REQ-305): [`EntryKey::for_named`] takes a [`Named`], and no content action converts to one.
#[derive(Clone, Debug)]
pub struct ActionRow {
    pub action: Action,
    pub section: Section,
    /// Character indices to mark in `matched` when it is set, else in the name.
    pub highlights: Vec<u32>,
    /// The lookup name a named action was found by, when it is not its display name.
    pub matched: Option<Box<str>>,
}

/// The confirm step of a named action that asks first (03's REQ-311), as it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub action: Named,
    /// The choice Enter takes: Cancel when the step opens.
    pub choice: Choice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Cancel,
    Proceed,
}

/// Where a press or release landed while the confirm step shows: inside the drawn rectangle of a choice, or anywhere
/// else (the prompt line, the input row, the input box, the notice, outside the window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Choice(Choice),
    Elsewhere,
}

/// What a selectable line shows: an entry or an action.
#[derive(Clone, Copy, Debug)]
pub enum Pick<'a> {
    Entry(&'a Row),
    Action(&'a ActionRow),
    Extension(&'a ExtensionRow),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// REQ-52. `loading` when some source has not been scanned yet (REQ-28).
    NoMatch { loading: bool },
    /// Empty input, nothing pinned or recent (REQ-61).
    Guide { loading: bool },
    /// Empty input, something attached, and no action takes it (03's REQ-302).
    NoActions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Header(Section),
    Row(usize),
    /// An index into [`View::actions`].
    Action(usize),
    Extension(usize),
    Status(Status),
}

/// What the result area shows: one column of lines, with exactly one selected pick whenever there is one (REQ-67).
/// A pick is a selectable line, a row or an action; picks are counted in display order.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub rows: Vec<Row>,
    pub actions: Vec<ActionRow>,
    pub extensions: Vec<ExtensionRow>,
    pub lines: Vec<Line>,
    /// The selected pick. With no action line, picks are the rows, so this is an index into `rows`.
    pub selected: Option<usize>,
    /// The first visible line (REQ-69).
    pub top: usize,
}

impl View {
    fn push_extension(&mut self, extension: Extension, section: Section, highlights: Vec<u32>, matched: Option<Box<str>>) {
        self.lines.push(Line::Extension(self.extensions.len()));
        self.extensions.push(ExtensionRow { extension, section, highlights, matched });
    }

    /// Every pick in display order, with its line.
    pub fn picks(&self) -> impl Iterator<Item = (usize, Pick<'_>)> + '_ {
        self.lines.iter().enumerate().filter_map(|(i, l)| match *l {
            Line::Row(r) => Some((i, Pick::Entry(&self.rows[r]))),
            Line::Extension(e) => Some((i, Pick::Extension(&self.extensions[e]))),
            Line::Action(a) => Some((i, Pick::Action(&self.actions[a]))),
            Line::Header(_) | Line::Status(_) => None,
        })
    }

    pub fn pick(&self, n: usize) -> Option<Pick<'_>> {
        self.picks().nth(n).map(|(_, p)| p)
    }

    pub fn pick_count(&self) -> usize {
        self.rows.len() + self.actions.len() + self.extensions.len()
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

/// 附带内容 (03's REQ-325, REQ-328): text, or the paths of files and folders. `Debug` shows the kind and a count,
/// never the content.
#[derive(Clone, PartialEq, Eq)]
pub enum Attachment {
    /// Always [`Attached::Text`]: kept as the content rules read it, so the result area is built without a copy.
    Text(Attached),
    Files(Vec<String>),
}

impl Attachment {
    pub fn text(text: String) -> Attachment {
        Attachment::Text(Attached::Text(text))
    }

    /// The attached text.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Attachment::Text(Attached::Text(t)) => Some(t),
            _ => None,
        }
    }

    /// The attached paths.
    pub fn files(&self) -> Option<&[String]> {
        match self {
            Attachment::Files(p) => Some(p),
            Attachment::Text(_) => None,
        }
    }
}

impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Attachment::Text(_) => write!(f, "Text({} chars)", self.as_text().map_or(0, |t| t.chars().count())),
            Attachment::Files(p) => write!(f, "Files({})", p.len()),
        }
    }
}

/// The paths a paste key found on the clipboard (03's REQ-328). `Debug` shows the count, never a path.
#[derive(Clone, PartialEq, Eq)]
pub struct PastedPaths(pub Vec<String>);

impl fmt::Debug for PastedPaths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PastedPaths({})", self.0.len())
    }
}

/// The last copy, as the window took it at a summon: what was copied and how long before the summon.
#[derive(Clone, PartialEq, Eq)]
pub struct Copied {
    pub age_ms: u32,
    pub content: Attachment,
}

impl fmt::Debug for Copied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Copied").field("age_ms", &self.age_ms).field("content", &self.content).finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    HotkeyUnavailable(Hotkey),
    LaunchFailed { name: String },
    /// 03's REQ-307.
    ActionFailed { action: Action, failure: Failure },
    /// The window has no room for the whole confirm step of this action, so it neither asked nor ran (03's REQ-311;
    /// the operator's decision on PR 3's review).
    NoRoomToConfirm(Named),
    /// 03's REQ-307 for an action run on what was attached: its kind and engine, never the content.
    AttachedFailed { kind: ContentKind, engine: Option<Box<str>>, failure: Failure },
    /// 03's REQ-337: the colour picked is on the clipboard.
    ColorCopied(Rgb),
    /// 04-preferences' REQ-419: a command hotkey whose target is gone or disabled was pressed; nothing ran. `name` is
    /// the target's name as last known, or what its key says.
    CommandTarget { hotkey: Hotkey, name: String, why: TargetState },
}

/// What a command hotkey's target is now (04-preferences' REQ-419).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetState {
    Ready,
    /// Not in the catalog or the user items, or a named action this build does not run.
    Gone,
    /// In the disabled set, or a named action switched off (REQ-425).
    Disabled,
}

/// What a command hotkey's target is, for the settings window's picker and list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    /// An entry from the catalog's sources (01's REQ-20 to REQ-27).
    System,
    UserItem,
    Named,
}

/// A named action that is a window of the launcher's own: it runs while the launcher still shows, and says when it
/// has the foreground with [`Event::ToolOpened`] (03's REQ-334, REQ-335, REQ-337).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    WindowInfo,
    ClipboardHistory,
    ColorPicker,
    /// 04-preferences' settings window (its REQ-401 way 1).
    Settings,
    /// 04-preferences' 加入不呼出名单: reads the origin window's program (D12) and adds it to the list.
    NoSummon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    AddUserItem { path: String, is_dir: bool },
    RemoveUserItem(EntryKey),
    SetAliases(EntryKey, Vec<String>),
    AddAlias { key: EntryKey, alias: String },
    RemoveAlias { key: EntryKey, alias: String },
    /// 04-preferences' REQ-427: the entry's alias `old` becomes `new`, in its place, under [`crate::user::check_alias`].
    RenameAlias { key: EntryKey, old: String, new: String },
    /// 04-preferences' REQ-434: an import replaces the user items, the aliases and the pinned list whole. Recents and
    /// usage history stay as they are, so a user item the import drops keeps its usage history (its D3).
    ReplaceCommandData { user_items: Vec<UserItem>, aliases: BTreeMap<EntryKey, Vec<String>>, pinned: Vec<EntryKey> },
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
    /// The last copy, given right before the `Hotkey` or `SecondInstance` it is for when [`Session::may_bring_in`]
    /// said so (03's REQ-325). Any other event next drops it.
    LastCopy(Copied),
    /// A paste key in the box found files on the clipboard: they become what is attached (03's REQ-328).
    Pasted(PastedPaths),
    HotkeyRegistered { ok: bool },
    TextChanged(String),
    /// A fresh key press. `composing` is set while an input method holds uncommitted text (REQ-54). Its time is
    /// unknown: inside a confirm step it does nothing.
    Key { key: Key, composing: bool },
    /// A key as the window got it: `held` when it repeats a key already down, which never confirms or opens a
    /// confirm step; `made` when it was made, on the message clock (milliseconds, wrapping) (03's REQ-311).
    KeyMade { key: Key, composing: bool, held: bool, made: u32 },
    /// A left-button press in any window of the launcher. `double`: Windows reported it as the second press of a
    /// double-click. `double_click_ms`: the system's double-click time at that press. `made`: when it was made, on the
    /// message clock.
    Pressed { spot: Spot, double: bool, double_click_ms: u32, made: u32 },
    /// Confirm step `step` ([`Session::confirm_unshown`]) is on the screen since `at`, on the message clock: input
    /// made before then was made against what showed before, and never chooses.
    StepShown { step: u64, at: u32 },
    /// A left-button release while the confirm step shows, where it replaces `RowClicked`; outside the step, a
    /// release on no row.
    Released { spot: Spot },
    /// The window in front at summon, once known (03's REQ-303): `None` for none, or to take the rows of the showing
    /// before away. Dropped while hidden.
    Front(Option<FrontWindow>),
    /// A drawn frame put `rows` ([`Session::front_unshown`]) of front generation `front` on the screen at `at`, on
    /// the message clock: input made before then was made against what showed before, and never opens them.
    FrontShown { front: u64, rows: u8, at: u32 },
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
    /// A tool's window has the foreground, or the tool ended before it had: the launcher hides if it still shows,
    /// giving the foreground back to the window in front at summon only when `hand_back` says so.
    ToolOpened { hand_back: bool },
    SettingsChanged(Settings),
    /// 03's settings (spec 2.8): applied at once, never saved by the launcher.
    ActionSettingsChanged(ActionSettings),
    /// 04-preferences' 停用的条目 (REQ-425): these entries are left out of the results, the pinned and the recent
    /// areas, and nothing of theirs is deleted. Actions are switched off through [`Event::ActionSettingsChanged`].
    DisabledEntries(BTreeSet<EntryKey>),
    MonitorsChanged(Vec<MonitorInfo>),
    Command(Command),
    /// 04-preferences' REQ-418: a command hotkey for `key` was pressed, the window shown or not. `at` is the pointer's
    /// and the foreground's monitor at the press: a confirm step shows on the pointer's (D8), a tool takes it as its
    /// place. The window in front at the press is the app's to keep, as an origin.
    CommandHotkey { key: EntryKey, hotkey: Hotkey, at: PlaceInput },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Show (or bring back to the front) at this placement with this input text, focused.
    Show { placement: Placement, text: String },
    /// `restore_previous`: give the focus back to the window that had it before the summon (REQ-02).
    Hide { restore_previous: bool },
    /// Release the surface without transferring foreground permission to arbitrary processes.
    HideForExtension,
    SetText(String),
    Redraw,
    Move(Placement),
    Launch { ticket: u64, request: LaunchRequest },
    /// Run an action; its outcome comes back as `ActionFinished` with this ticket. Tickets are shared with
    /// launches.
    Run { ticket: u64, action: Action },
    RunExtension { ticket: u64, key: EntryKey },
    /// Open a tool while the launcher still shows; its outcome comes back as `ActionFinished` with this ticket.
    Tool { ticket: u64, tool: Tool },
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
    /// Ask the program to end (04-preferences' REQ-407). The last effect of its step.
    Quit,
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

/// Run and not finished: what ran and the query a success is learned for.
struct Running {
    ran: Ran,
    query: Option<Box<str>>,
}

/// What a running action keeps: the action itself, or, for one built from what was attached, only its kind and
/// engine, so nothing of the content stays once the window hides (03's REQ-330, SAFE-303).
enum Ran {
    Extension(EntryKey),
    Action(Action),
    Attached { kind: ContentKind, engine: Option<Box<str>> },
}

/// The confirm step while it shows.
#[derive(Clone)]
struct Asking {
    shown: Confirm,
    /// Which step this is, counting from one per session.
    step: u64,
    /// When the step was on the screen, on the message clock; `None` until the window says so. Input made before it
    /// does not choose, and a press sooner than the double-click time after it cancels.
    shown_at: Option<u32>,
    /// The choice a plain press landed on; its release on the same choice takes it.
    armed: Option<Choice>,
    /// A button went down during the step and has not come up: if the step ends first, its release does nothing.
    held: bool,
    query: Option<Box<str>>,
    /// Opened by the window menu's 清空使用历史 (04-preferences' SAFE-404): proceeding clears as that menu choice
    /// does, the window staying.
    from_menu: bool,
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
    running: BTreeMap<u64, Running>,
    next_ticket: u64,
    menu: Option<OpenMenu>,
    actions: ActionSettings,
    /// 04-preferences' disabled entries (REQ-425): shown nowhere, kept everywhere.
    disabled: BTreeSet<EntryKey>,
    /// The named actions this build runs, with their lookup names.
    named: Vec<Arc<NamedItem<Source>>>,
    asking: Option<Asking>,
    /// A press cancelled the confirm step, or the step ended while a button that went down during it was down: that
    /// click's release opens nothing.
    swallow_release: bool,
    /// The last confirm step's number.
    steps: u64,
    /// Whether a summon may bring in the last copy: `false` for 01's session from [`Session::new`].
    attaches: bool,
    /// 附带内容, until the next hide (03's REQ-330).
    attached: Option<Attachment>,
    /// The copy given by [`Event::LastCopy`], for the one event after it.
    offered: Option<Copied>,
    /// The window in front at summon and which of its rows a frame displayed, until the next hide.
    front: FrontRows,
    /// When the last press outside a confirm step was made: spent by its release, cleared by a hide and by any
    /// change of the front rows.
    last_press: Option<u32>,
    /// 04-preferences' D8: the window shows only a command hotkey's confirm step, over the session as it was, hidden
    /// or shown. Holds the hide time from before, so the retained query's clock is not restarted by this showing.
    confirm_only: Option<ConfirmOnly>,
    /// Result lines at the top of the area that the window gives to something else (08-plugins: the plug-in rows a
    /// typed keyword brings up): the session's own lines have the placement's lines less these, and its selection is
    /// kept inside them.
    reserved: usize,
}

/// The session as it was before a confirm-only showing (D8).
#[derive(Clone)]
struct ConfirmOnly {
    hidden_at: Option<u64>,
    /// The window's placement when it showed before the step; `None` when it was hidden. The query is the session's
    /// text, which the step never changes.
    was_shown: Option<Placement>,
    /// What was attached when the step opened over a shown window: out of the scene while the step shows, back on a
    /// cancel.
    attached: Option<Attachment>,
    /// The monitors when the step opened: a cancel checks the saved placement again only when they changed.
    monitors: Vec<MonitorInfo>,
}

/// The front window's rows: a new `generation` for every change of them, and per row (bit 0 copy path, bit 1 open in
/// terminal) when a frame first displayed it in this generation, on the message clock.
#[derive(Default)]
struct FrontRows {
    window: Option<FrontWindow>,
    generation: u64,
    shown_at: [Option<u32>; 2],
}

/// What a pick is, so a rebuild can find it again. A front row is the same pick whatever folder it carries.
#[derive(PartialEq)]
enum PickId {
    Entry(EntryKey, Section),
    Action(Action, Section),
    Front(usize, Section),
}

/// The named actions a session can find, with their lookup names indexed once per process: they never change.
fn named_items() -> &'static [Arc<NamedItem<Source>>] {
    static ITEMS: OnceLock<Vec<Arc<NamedItem<Source>>>> = OnceLock::new();
    ITEMS.get_or_init(|| NAMED.iter().filter(|r| route(r.action).is_some()).map(|r| {
        let NamedItem { action, key, names } = NamedItem::new(r.action);
        Arc::new(NamedItem { action: Source::Builtin(action), key, names })
    }).collect())
}

impl Session {
    /// `monitors` must not be empty. Every action is off: the session shows what 01 alone shows.
    pub fn new(settings: Settings, user: UserData, monitors: Vec<MonitorInfo>) -> Session {
        Session { attaches: false, ..Session::build(settings, user, monitors, actions_off()) }
    }

    /// `monitors` must not be empty. 设置 is on whatever `actions` says (04-preferences' SAFE-401).
    pub fn with_actions(settings: Settings, user: UserData, monitors: Vec<MonitorInfo>, actions: ActionSettings) -> Session {
        Session::build(settings, user, monitors, actions.with_settings_on())
    }

    fn build(settings: Settings, user: UserData, monitors: Vec<MonitorInfo>, actions: ActionSettings) -> Session {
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
            disabled: BTreeSet::new(),
            named: named_items().to_vec(),
            asking: None,
            swallow_release: false,
            steps: 0,
            attaches: true,
            attached: None,
            offered: None,
            front: FrontRows::default(),
            last_press: None,
            confirm_only: None,
            reserved: 0,
        }
    }

    /// Replace the host's entire source. Keep pins and history for absent keys, but
    /// drop stale selections and menus, including a press awaiting mouse release.
    pub fn replace_extensions(&mut self, extensions: impl IntoIterator<Item = Extension>, screenshot_name: Option<&str>) {
        self.named = named_items().to_vec();
        if let Some(name) = screenshot_name {
            if let Some(item) = self.named.iter_mut().find(|i| matches!(i.action, Source::Builtin(Named::Screenshot))) {
                Arc::make_mut(item).names.insert(0, IndexedName::new(name));
            }
        }
        self.named.extend(extensions.into_iter().map(|e| {
            let names = std::iter::once(e.display).chain(e.aliases.iter().copied()).map(IndexedName::new).collect();
            Arc::new(NamedItem { key: e.key.clone(), action: Source::Extension(e), names })
        }));
        self.menu = None;
        self.swallow_release |= self.last_press.take().is_some();
        if self.visible {
            self.rebuild_view();
        }
    }

    pub fn named_display(&self, n: Named) -> &str {
        self.named.iter().find(|i| matches!(i.action, Source::Builtin(b) if b == n))
            .map_or(n.row().display, |i| &i.names[0].display)
    }

    fn extension(&self, key: &EntryKey) -> Option<&Extension> {
        self.named.iter().find_map(|i| match &i.action {
            Source::Extension(e) if &e.key == key => Some(e),
            _ => None,
        })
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
    /// Includes launches and actions with no window to restore focus to.
    pub fn has_pending_actions(&self) -> bool {
        !self.running.is_empty() || !self.pending.is_empty()
    }
    pub fn placement(&self) -> Option<&Placement> {
        self.placement.as_ref()
    }
    /// The result lines the session's own lines have: the placement's, less the ones the window reserves.
    pub fn session_lines(&self) -> usize {
        self.visible_lines()
    }
    /// The window reserves `lines` result lines above the session's own (08-plugins' plug-in rows): the session's
    /// lines are fewer by that many, and the view scrolls so the selected pick stays inside them. The reservation is
    /// taken at most to the placement's lines less one, so the session always keeps a line.
    pub fn set_reserved_lines(&mut self, lines: usize) {
        if self.reserved != lines {
            self.reserved = lines;
            self.view.reveal(self.visible_lines());
        }
    }
    pub fn catalog(&self) -> &Arc<CatalogSnapshot> {
        &self.catalog
    }
    /// Whether `key` is disabled (04-preferences' REQ-425): an entry in the disabled set, or a named action switched
    /// off in 03's settings. Neither shows anywhere, and neither may be run by a command hotkey.
    pub fn disabled(&self, key: &EntryKey) -> bool {
        match key.named() {
            Some(n) => !self.actions.enabled(n),
            None => self.disabled.contains(key),
        }
    }

    /// The disabled entries as the session holds them.
    pub fn disabled_entries(&self) -> &BTreeSet<EntryKey> {
        &self.disabled
    }

    /// Every entry a query can find, disabled ones included, each with its aliases: the catalog's, then the user
    /// items (04-preferences' REQ-424).
    pub fn entries(&self) -> &SearchSet {
        &self.set
    }

    pub fn action_settings(&self) -> &ActionSettings {
        &self.actions
    }
    /// 附带内容 (03's REQ-325, REQ-328).
    pub fn attachment(&self) -> Option<&Attachment> {
        self.attached.as_ref()
    }

    /// Whether the next summon may bring in the last copy: bring-in is on and the window is hidden (the operator's
    /// item 6). The window takes the copy only then, so a copy is never spent on a summon that cannot show it.
    pub fn may_bring_in(&self) -> bool {
        self.attaches && !self.visible && self.actions.bring_in.limit().is_some()
    }

    /// The confirm step while it shows (03's REQ-311).
    pub fn confirm(&self) -> Option<Confirm> {
        self.asking.as_ref().map(|a| a.shown)
    }

    /// Whether the window shows a command hotkey's confirm step alone (04-preferences' D8).
    pub fn confirm_only(&self) -> bool {
        self.confirm_only.is_some()
    }

    /// What a command hotkey's target is now (04-preferences' REQ-419).
    pub fn target_state(&self, key: &EntryKey) -> TargetState {
        if self.resolve(key).is_none() {
            TargetState::Gone
        } else if self.disabled(key) {
            TargetState::Disabled
        } else {
            TargetState::Ready
        }
    }

    /// A target's name and kind: an entry's display name, or a named action's; `None` when it names nothing now.
    pub fn target_label(&self, key: &EntryKey) -> Option<(String, TargetKind)> {
        match key.named() {
            Some(n) => route(n).map(|_| (self.named_display(n).to_string(), TargetKind::Named)),
            None => self.set.get(key).map(|i| {
                let kind = if i.entry.is_system() { TargetKind::System } else { TargetKind::UserItem };
                (i.entry.name.display.to_string(), kind)
            }),
        }
    }

    /// The command hotkey picker's matches for `text` (04-preferences' REQ-417): 01's search (its section 2.5) over
    /// every entry and every named action this build runs, disabled ones included, in the input window's order;
    /// never a content action. Empty text gives the named actions in their order.
    pub fn targets(&mut self, text: &str) -> Vec<EntryKey> {
        let all: Vec<_> = self.named.iter().filter(|i| matches!(i.action, Source::Builtin(_))).cloned().collect();
        let Some(q) = Query::parse(text) else {
            return all.iter().map(|i| i.key.clone()).collect();
        };
        let hits = search(&q, &self.set, &self.user.history, true, &mut self.matcher);
        let named = search_named(&q, &all, &self.user.history, &mut self.matcher);
        ranked(hits, named, Vec::new())
            .into_iter()
            .filter_map(|r| match r {
                Ranked::Entry(h) => Some(h.entry.key.clone()),
                Ranked::Named(h) => Some(h.item.key.clone()),
                Ranked::Content(_) => None,
            })
            .collect()
    }

    /// The confirm step open and not yet reported on the screen, by its number: the window paints it before it takes
    /// any more input, then reports [`Event::StepShown`].
    pub fn confirm_unshown(&self) -> Option<u64> {
        self.asking.as_ref().filter(|a| a.shown_at.is_none()).map(|a| a.step)
    }

    /// The window in front at summon, once known, until the next hide (03's REQ-303).
    pub fn front(&self) -> Option<&FrontWindow> {
        self.front.window.as_ref()
    }

    /// Whether a frame displayed the front copy path row and the front terminal row in this generation.
    pub fn front_shown(&self) -> [bool; 2] {
        self.front.shown_at.map(|s| s.is_some())
    }

    /// The front rows on result lines `top .. top + lines` that no frame has displayed yet in this generation, as
    /// `(generation, rows)`; `None` when there are none or the confirm step shows in their place. The window reports
    /// them with [`Event::FrontShown`] once a drawn frame showing those lines is on the screen.
    pub fn front_unshown(&self, lines: usize) -> Option<(u64, u8)> {
        if self.asking.is_some() {
            return None;
        }
        let v = &self.view;
        let end = v.lines.len().min(v.top.saturating_add(lines));
        let rows = v.lines.get(v.top..end).into_iter().flatten().fold(0u8, |rows, l| match *l {
            Line::Action(j) => match self.front_row(&v.actions[j]) {
                Some(b) if self.front.shown_at[b].is_none() => rows | (1 << b),
                _ => rows,
            },
            _ => rows,
        });
        (rows != 0).then_some((self.front.generation, rows))
    }

    /// Which front row `a` is, when it was built from the window in front: with nothing attached, copy path and open
    /// in terminal come from nothing else.
    fn front_row(&self, a: &ActionRow) -> Option<usize> {
        if self.attached.is_some() || self.front.window.is_none() {
            return None;
        }
        match a.action {
            Action::Content(ContentAction::CopyPath(_)) => Some(0),
            Action::Content(ContentAction::OpenInTerminal(_)) => Some(1),
            _ => None,
        }
    }

    /// Whether input made at `made` may open pick `n`: any pick but a front row; a front row only when a frame
    /// displayed it and `made` is strictly after that moment on the wrapping message clock (an equal time cannot be
    /// ordered, a zero or missing time is unknown).
    fn may_open(&self, n: usize, made: Option<u32>) -> bool {
        let Some(Pick::Action(a)) = self.view.pick(n) else { return true };
        let Some(b) = self.front_row(a) else { return true };
        match (self.front.shown_at[b], made) {
            (Some(at), Some(made)) => made != 0 && made.wrapping_sub(at) as i32 > 0,
            _ => false,
        }
    }

    /// A new front window, or none: a new generation with no row displayed, and no press counts across it.
    fn set_front(&mut self, window: Option<FrontWindow>) {
        let generation = self.front.generation + 1;
        self.front = FrontRows { window, generation, shown_at: [None; 2] };
        self.last_press = None;
    }

    /// Something was attached or removed: the front rows left the view or came back, so they count as unshown until
    /// a frame draws them again, in a new generation.
    fn front_rows_moved(&mut self) {
        let window = self.front.window.take();
        self.set_front(window);
    }

    fn pick_id(&self, n: usize) -> Option<PickId> {
        match self.view.pick(n)? {
            Pick::Extension(r) => Some(PickId::Entry(r.extension.key.clone(), r.section)),
            Pick::Entry(r) => Some(PickId::Entry(r.entry.key.clone(), r.section)),
            Pick::Action(a) => Some(match self.front_row(a) {
                Some(b) => PickId::Front(b, a.section),
                None => PickId::Action(a.action.clone(), a.section),
            }),
        }
    }

    /// `now_ms` is a monotonic clock in milliseconds.
    pub fn handle(&mut self, now_ms: u64, event: Event) -> Vec<Effect> {
        let mut out = Vec::new();
        // The copy given lives for the one event after it.
        let offered = match event {
            Event::LastCopy(copied) => {
                self.offered = Some(copied);
                return out;
            }
            _ => self.offered.take(),
        };
        if self.asking.is_some() {
            match to_confirm(&event) {
                ToConfirm::Acts => {
                    self.in_step(now_ms, event, &mut out);
                    return out;
                }
                ToConfirm::Keeps => {}
                // D8 over a shown window: the step goes and the window shows the query and the place it had; then the
                // event acts on that window, except an edit of the box, so the query comes back exactly.
                ToConfirm::Cancels { swallowed } if self.confirm_only.as_ref().is_some_and(|c| c.was_shown.is_some()) => {
                    self.close_step(&mut out);
                    let edits = matches!(
                        event,
                        Event::TextChanged(_) | Event::Pasted(_) | Event::Key { key: Key::Backspace, .. } | Event::KeyMade { key: Key::Backspace, .. }
                    );
                    if swallowed || edits {
                        return out;
                    }
                }
                // D8: a summon or a second start over a confirm-only showing is a summon from hidden; anything else that
                // cancels the step hides the window again and does nothing more, so typing never reaches the retained
                // query and a deactivation gives no focus back.
                ToConfirm::Cancels { .. } if self.confirm_only.is_some() => match event {
                    Event::Hotkey { .. } | Event::SecondInstance { .. } => self.leave_confirm_only(),
                    Event::Deactivated => {
                        self.end_step();
                        self.hide(now_ms, false, &mut out);
                        return out;
                    }
                    _ => {
                        self.close_step(&mut out);
                        return out;
                    }
                },
                ToConfirm::Cancels { swallowed } => {
                    self.close_step(&mut out);
                    if swallowed {
                        return out;
                    }
                }
            }
        }
        match event {
            Event::Hotkey { focused, at } => {
                if self.visible && focused {
                    self.hide(now_ms, true, &mut out);
                } else {
                    self.summon(now_ms, at, offered, &mut out);
                }
            }
            Event::SecondInstance { at } => self.summon(now_ms, at, offered, &mut out),
            // Handled above.
            Event::LastCopy(_) => {}
            Event::Pasted(PastedPaths(paths)) => {
                if self.visible && !paths.is_empty() {
                    self.attached = Some(Attachment::Files(paths));
                    self.front_rows_moved();
                    self.refresh(&mut out);
                }
            }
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
                    self.key_made(now_ms, key, None, &mut out);
                }
            }
            // A held Enter opens nothing after its first press (03's REQ-311), and a held Backspace removes nothing
            // (the operator's item 5); the other keys repeat as before.
            Event::KeyMade { key, composing, held, made } => {
                if self.visible && !composing && !(held && matches!(key, Key::Enter | Key::Backspace)) {
                    self.key_made(now_ms, key, Some(made), &mut out);
                }
            }
            // A new click begins.
            Event::Pressed { made, .. } => {
                self.swallow_release = false;
                self.last_press = Some(made);
            }
            Event::Released { .. } => self.last_press = None,
            Event::StepShown { .. } => {}
            Event::Front(window) => {
                if self.visible || window.is_none() {
                    let kept = self.view.selected.and_then(|n| self.pick_id(n));
                    self.set_front(window);
                    self.rebuild_view();
                    if let Some(n) = kept.and_then(|id| (0..self.view.pick_count()).find(|&n| self.pick_id(n).as_ref() == Some(&id))) {
                        self.view.selected = Some(n);
                    }
                    self.view.reveal(self.visible_lines());
                    if self.visible {
                        out.push(Effect::Redraw);
                    }
                }
            }
            Event::FrontShown { front, rows, at } => {
                if front == self.front.generation {
                    for (b, shown) in self.front.shown_at.iter_mut().enumerate() {
                        if rows & (1 << b) != 0 && shown.is_none() {
                            *shown = Some(at);
                        }
                    }
                }
            }
            Event::RowClicked(_) if std::mem::take(&mut self.swallow_release) => self.last_press = None,
            Event::RowClicked(n) => {
                // The press this release ends; any change of the rows since cleared it.
                let made = self.last_press.take();
                if self.visible && n < self.view.pick_count() && self.may_open(n, made) {
                    self.view.selected = Some(n);
                    self.open(now_ms, n, &mut out);
                }
            }
            Event::RowMenu(n) => {
                // A content action has no item menu (the operator's decision 7.2 for 03); a named action has pin,
                // unpin and removal from the recent area only (03's REQ-304).
                let shown = match (self.visible, self.view.pick(n)) {
                    (true, Some(Pick::Entry(row))) => Some((row.entry.key.clone(), self.menu_items(row), self.row_query(row.section))),
                    (true, Some(pick)) => {
                        let (key, section) = match pick {
                            Pick::Action(ActionRow { action: Action::Named(a), section, .. }) => (EntryKey::for_named(*a), section),
                            Pick::Extension(r) => (r.extension.key.clone(), &r.section),
                            _ => return out,
                        };
                        let mut items = vec![if self.user.pinned.contains(&key) { MenuItem::Unpin } else { MenuItem::Pin }];
                        if *section == Section::Recent {
                            items.push(MenuItem::RemoveFromRecents);
                        }
                        Some((key, items, None))
                    }
                    _ => None,
                };
                if let Some((key, items, query)) = shown {
                    self.menu = Some(OpenMenu { key: key.clone(), items: items.clone(), query });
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
                        // 04-preferences' SAFE-404: the confirm step of the named action first, Cancel chosen.
                        WindowItem::ClearHistory => {
                            let n = Named::ClearUsageHistory;
                            if self.placement.is_some_and(|p| confirm::fits(&p)) {
                                self.steps += 1;
                                let shown = Confirm { action: n, choice: Choice::Cancel };
                                self.asking =
                                    Some(Asking { shown, step: self.steps, shown_at: None, armed: None, held: false, query: None, from_menu: true });
                                out.push(Effect::Redraw);
                            } else {
                                out.push(Effect::Notify(Notice::NoRoomToConfirm(n)));
                            }
                        }
                    }
                }
            }
            Event::Deactivated => {
                if self.visible {
                    self.hide(now_ms, false, &mut out);
                }
            }
            Event::ToolOpened { hand_back } => {
                if self.visible {
                    self.hide(now_ms, hand_back, &mut out);
                }
            }
            Event::DragEnded { top_left, monitor } => {
                let p = dragged(top_left, monitor, &self.monitors);
                self.user.remembered_position = Some(PointPx { x: p.x, y: p.y });
                self.placement = Some(p);
                self.view.reveal(self.visible_lines());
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
                // A named action that ran becomes recent and is learned; a content action is not (03's REQ-305). A
                // failure records nothing (03's REQ-307), and neither does a cancelled tool.
                if let Some(r) = self.running.remove(&ticket) {
                    match (r.ran, outcome) {
                        (Ran::Extension(key), ActionOutcome::Done) if self.extension(&key).is_some() => {
                            self.user.record_open(r.query.as_deref(), &key);
                            out.push(Effect::SaveUserData);
                            self.refresh(&mut out);
                        }
                        (Ran::Extension(_), _) => {}
                        (Ran::Action(Action::Named(n)), ActionOutcome::Done) => {
                            self.user.record_open(r.query.as_deref(), &EntryKey::for_named(n));
                            out.push(Effect::SaveUserData);
                            self.refresh(&mut out);
                        }
                        (Ran::Action(Action::Named(n)), ActionOutcome::Picked(c)) => {
                            self.user.record_open(r.query.as_deref(), &EntryKey::for_named(n));
                            out.push(Effect::SaveUserData);
                            self.refresh(&mut out);
                            out.push(Effect::Notify(Notice::ColorCopied(c)));
                        }
                        (Ran::Action(Action::Content(_)) | Ran::Attached { .. }, ActionOutcome::Done | ActionOutcome::Picked(_)) => {}
                        // Ended by the user, or refused by the summon gate: nothing done and nothing to say.
                        (_, ActionOutcome::Cancelled) => {}
                        (Ran::Action(action), ActionOutcome::Failed(failure)) => {
                            out.push(Effect::Notify(Notice::ActionFailed { action, failure }));
                        }
                        (Ran::Attached { kind, engine }, ActionOutcome::Failed(failure)) => {
                            out.push(Effect::Notify(Notice::AttachedFailed { kind, engine, failure }));
                        }
                    }
                }
            }
            Event::ActionSettingsChanged(actions) => {
                // 设置 stays on (04-preferences' SAFE-401).
                self.actions = actions.with_settings_on();
                // A step for an action switched off goes with it (spec 2.8).
                if self.asking.as_ref().is_some_and(|a| !self.actions.enabled(a.shown.action)) {
                    self.close_step(&mut out);
                }
                self.refresh(&mut out);
            }
            Event::DisabledEntries(keys) => {
                if keys != self.disabled {
                    self.disabled = keys;
                    self.refresh(&mut out);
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
                        self.view.reveal(self.visible_lines());
                        out.push(Effect::Move(p));
                        if let Some(n) = self.asking.as_ref().map(|a| a.shown.action).filter(|_| !confirm::fits(&p)) {
                            self.close_step(&mut out);
                            out.push(Effect::Notify(Notice::NoRoomToConfirm(n)));
                        }
                    }
                }
            }
            Event::Command(c) => self.command(c, &mut out),
            Event::CommandHotkey { key, hotkey, at } => self.command_hotkey(now_ms, key, hotkey, at, &mut out),
        }
        out
    }

    /// 04-preferences' REQ-418: what Enter on the command would do, with the window shown or hidden. A target that is
    /// gone or disabled runs nothing and says so (REQ-419). A hidden window is never hidden again, so 01's input
    /// retention keeps its clock.
    fn command_hotkey(&mut self, now: u64, key: EntryKey, hotkey: Hotkey, at: PlaceInput, out: &mut Vec<Effect>) {
        let why = self.target_state(&key);
        if why != TargetState::Ready {
            let name = self.target_label(&key).map_or_else(|| key_name(&key), |(n, _)| n);
            out.push(Effect::Notify(Notice::CommandTarget { hotkey, name, why }));
            return;
        }
        match self.resolve(&key) {
            Some(Target::Entry(entry)) => self.launch(now, entry, None, OpenHow::Open, out),
            Some(Target::Named) => {
                let Some(n) = key.named() else { return };
                // D8: the step shows on the pointer's monitor, whatever the summon position says.
                let here = || place(SummonPosition::PointerMonitor, at, None, &self.monitors);
                if n.row().confirm {
                    // D8 has no exception: confirm-only and on the pointer's monitor, the window hidden or shown.
                    let Some(p) = Some(here()).filter(confirm::fits) else {
                        out.push(Effect::Notify(Notice::NoRoomToConfirm(n)));
                        return;
                    };
                    let was_shown = if self.visible { self.placement } else { None };
                    // The attachment leaves the scene with the query; a hidden window has none (03's REQ-330).
                    let attached = if self.visible { self.attached.take() } else { None };
                    self.confirm_only = Some(ConfirmOnly { hidden_at: self.hidden_at, was_shown, attached, monitors: self.monitors.clone() });
                    self.placement = Some(p);
                    if self.visible {
                        // First the box shows empty, with no chip, then the window moves; the session's text, the query,
                        // stays.
                        out.push(Effect::SetText(String::new()));
                        out.push(Effect::Move(p));
                    } else {
                        self.visible = true;
                        out.push(Effect::Show { placement: p, text: String::new() });
                    }
                    self.steps += 1;
                    let shown = Confirm { action: n, choice: Choice::Cancel };
                    self.asking = Some(Asking { shown, step: self.steps, shown_at: None, armed: None, held: false, query: None, from_menu: false });
                    out.push(Effect::Redraw);
                } else {
                    // A tool opened while hidden takes its place from the press, as a summon there would.
                    if !self.visible && matches!(route(n), Some(Route::Tool(_))) {
                        self.placement = Some(here());
                    }
                    self.run_named(now, n, None, out);
                }
            }
            None => {}
        }
    }

    /// A summon over a confirm-only showing: the step goes, and the session is hidden as it was before it, with no
    /// hide of its own, so the summon that follows shows the retained query by its rule.
    fn leave_confirm_only(&mut self) {
        self.end_step();
        if let Some(c) = self.confirm_only.take() {
            self.hidden_at = c.hidden_at;
            self.visible = false;
        }
    }

    /// The end of a confirm-only showing over a shown window, cancelled: the window shows the query, the attachment and
    /// the place it had, and the hide time is as it was (D8). The saved placement is kept exactly unless the monitors
    /// changed during the step; then it is checked again by the rule a visible window follows after such a change
    /// ([`Session::placed_again`]). The results are built again for the attachment brought back, since a refresh during
    /// the step built them without it; the selection is kept when its row is still there.
    fn back_to_shown(&mut self, p: Placement, out: &mut Vec<Effect>) {
        let mut p = p;
        if let Some(c) = self.confirm_only.take() {
            self.hidden_at = c.hidden_at;
            self.attached = c.attached;
            if c.monitors != self.monitors {
                p = Placement { new_remembered: None, ..self.placed_again(p, &self.monitors) };
            }
        }
        self.placement = Some(p);
        let kept = self.view.selected.and_then(|n| self.pick_id(n));
        self.rebuild_view();
        if let Some(n) = kept.and_then(|id| (0..self.view.pick_count()).find(|&n| self.pick_id(n).as_ref() == Some(&id))) {
            self.view.selected = Some(n);
        }
        self.view.reveal(self.visible_lines());
        out.push(Effect::Move(p));
        out.push(Effect::SetText(self.text.clone()));
        out.push(Effect::Redraw);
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

    fn summon(&mut self, now: u64, at: PlaceInput, offered: Option<Copied>, out: &mut Vec<Effect>) {
        // A confirm step does not survive a summon (03's SAFE-301).
        self.end_step();
        // Nor do the front rows of the showing before: the window reports this summon's front window.
        if self.front.window.is_some() {
            self.set_front(None);
            self.rebuild_view();
        }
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
        // 03's REQ-325: a copy no older than the limit, inclusive.
        let limit = self.actions.bring_in.limit().filter(|_| self.attaches);
        self.attached = offered.filter(|c| limit.is_some_and(|l| u128::from(c.age_ms) <= l.as_millis())).map(|c| c.content);
        self.rebuild_view();
        out.push(Effect::Show { placement, text: self.text.clone() });
    }

    fn hide(&mut self, now: u64, restore_previous: bool, out: &mut Vec<Effect>) {
        self.finish_hide(now);
        out.push(Effect::Hide { restore_previous });
    }

    fn finish_hide(&mut self, now: u64) {
        self.visible = false;
        self.menu = None;
        // Hiding cancels the confirm step (03's REQ-311, SAFE-301).
        self.end_step();
        // A confirm-only showing leaves the hide time as it found it (D8).
        self.hidden_at = match self.confirm_only.take() {
            Some(c) => c.hidden_at,
            None => Some(now),
        };
        // 03's REQ-330: what was attached goes with the hide, whatever 01's input retention keeps, and so do the
        // actions built from it.
        let had_front = self.front.window.is_some();
        self.set_front(None);
        if self.attached.take().is_some() || had_front {
            self.rebuild_view();
        }
    }

    fn key(&mut self, now: u64, key: Key, out: &mut Vec<Effect>) {
        self.key_made(now, key, None, out);
    }

    /// A key made at `made` on the message clock, `None` when its time is unknown.
    fn key_made(&mut self, now: u64, key: Key, made: Option<u32>, out: &mut Vec<Effect>) {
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
                if let Some(s) = self.view.selected.filter(|&s| self.may_open(s, made)) {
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
            // 03's REQ-330: on an empty box it removes what is attached.
            Key::Backspace => {
                if self.text.is_empty() && self.attached.take().is_some() {
                    self.front_rows_moved();
                    self.refresh(out);
                }
            }
        }
    }

    /// The query an open from a row of this section is learned for: none from the pinned and recent areas.
    fn row_query(&self, section: Section) -> Option<Box<str>> {
        match section {
            Section::Results => Query::parse(&self.text).map(|q| q.key),
            Section::Pinned | Section::Recent | Section::Recognized | Section::WebSearch | Section::Front => None,
        }
    }

    /// Opens pick `n`: an entry launches, an action runs.
    fn open(&mut self, now: u64, n: usize, out: &mut Vec<Effect>) {
        match self.view.pick(n) {
            Some(Pick::Extension(row)) => {
                let key = row.extension.key.clone();
                let query = self.row_query(row.section);
                let ticket = self.next_ticket;
                self.next_ticket += 1;
                self.running.insert(ticket, Running { ran: Ran::Extension(key.clone()), query });
                self.finish_hide(now);
                out.push(Effect::HideForExtension);
                out.push(Effect::RunExtension { ticket, key });
            }
            Some(Pick::Entry(row)) => {
                if self.disabled.contains(&row.entry.key) {
                    return;
                }
                let (entry, query) = (row.entry.clone(), self.row_query(row.section));
                self.launch(now, entry, query, OpenHow::Open, out);
            }
            Some(Pick::Action(a)) => {
                let (action, query) = (a.action.clone(), self.row_query(a.section));
                match action {
                    // From every place a row can be run, pinned and recent included (03's REQ-305, SAFE-301).
                    // Only a window with room for the whole step asks; otherwise nothing runs (the operator's decision).
                    Action::Named(n) if n.row().confirm => {
                        if self.placement.is_some_and(|p| confirm::fits(&p)) {
                            self.steps += 1;
                            let shown = Confirm { action: n, choice: Choice::Cancel };
                            self.asking = Some(Asking { shown, step: self.steps, shown_at: None, armed: None, held: false, query, from_menu: false });
                            out.push(Effect::Redraw);
                        } else {
                            out.push(Effect::Notify(Notice::NoRoomToConfirm(n)));
                        }
                    }
                    Action::Named(n) => self.run_named(now, n, query, out),
                    // With something attached, every content action shown was built from it (03's REQ-309).
                    Action::Content(ref c) if self.attached.is_some() => {
                        let engine = match c {
                            ContentAction::WebSearch(s) => Some(s.engine().into()),
                            _ => None,
                        };
                        let ran = Ran::Attached { kind: c.kind(), engine };
                        self.run_as(now, ran, action, None, out);
                    }
                    Action::Content(_) => self.run(now, action, None, out),
                }
            }
            None => {}
        }
    }

    /// Hidden first, as for a launch, so a window the action opens keeps the foreground (03's REQ-306).
    fn run(&mut self, now: u64, action: Action, query: Option<Box<str>>, out: &mut Vec<Effect>) {
        self.run_as(now, Ran::Action(action.clone()), action, query, out);
    }

    /// Runs `action`, keeping `ran` until it finishes.
    fn run_as(&mut self, now: u64, ran: Ran, action: Action, query: Option<Box<str>>, out: &mut Vec<Effect>) {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.running.insert(ticket, Running { ran, query });
        if self.visible {
            self.hide(now, !action.opens_window(), out);
        }
        out.push(Effect::Run { ticket, action });
    }

    fn run_named(&mut self, now: u64, n: Named, query: Option<Box<str>>, out: &mut Vec<Effect>) {
        match route(n) {
            Some(Route::System) => self.run(now, Action::Named(n), query, out),
            // 03's REQ-315: REQ-58's effect, pins kept; nothing is recorded into the history just cleared.
            Some(Route::ClearUsageHistory) => {
                if self.visible {
                    self.hide(now, true, out);
                }
                self.user.clear_history();
                out.push(Effect::SaveUserData);
            }
            // The launcher stays until the tool's window has the foreground, so the foreground is never handed to a
            // window outside this program in between.
            Some(Route::Tool(tool)) => {
                let ticket = self.next_ticket;
                self.next_ticket += 1;
                self.running.insert(ticket, Running { ran: Ran::Action(Action::Named(n)), query });
                out.push(Effect::Tool { ticket, tool });
            }
            // 04-preferences' REQ-407: the focus goes back (REQ-306), the user data is saved, the program ends. Nothing
            // is recorded: a quit in the recents would quit again on Enter at the next start.
            Some(Route::Quit) => {
                if self.visible {
                    self.hide(now, true, out);
                }
                out.push(Effect::SaveUserData);
                out.push(Effect::Quit);
            }
            None => {}
        }
    }

    /// An event the confirm step acts on (03's REQ-311). Only input made strictly after the step was on the screen
    /// moves the choice or chooses: a fresh Enter on the proceed choice, or a plain press and release on it whose
    /// press was made at least the double-click time after the step showed. Times compare on the message clock,
    /// wrapping; a time equal to the shown moment cannot be ordered against it, and a zero time is unknown, so
    /// neither counts. Escape cancels whatever its time: cancelling needs no proof.
    fn in_step(&mut self, now: u64, event: Event, out: &mut Vec<Effect>) {
        let Some(ask) = self.asking.as_mut() else { return };
        // How long after the shown moment `made` was, when it surely was after it.
        let after_shown = |made: u32| ask.shown_at.filter(|_| made != 0).map(|at| made.wrapping_sub(at) as i32).filter(|d| *d > 0);
        match event {
            // 01's REQ-04 unchanged (03's 1.3 ④): the text is cleared, or the window hides.
            Event::Key { key: Key::Escape, composing: false } | Event::KeyMade { key: Key::Escape, composing: false, .. } => {
                // A confirm-only showing hides with its step (D8); the retained query is not cleared.
                let only = self.confirm_only.is_some();
                self.close_step(out);
                if !only {
                    self.key(now, Key::Escape, out);
                }
            }
            Event::StepShown { step, at } => {
                if step == ask.step && ask.shown_at.is_none() {
                    ask.shown_at = Some(at);
                }
            }
            Event::KeyMade { key, composing: false, held: false, made } if after_shown(made).is_some() => {
                match (key, ask.shown.choice) {
                    (Key::Up | Key::Down, c) => {
                        ask.shown.choice = if c == Choice::Cancel { Choice::Proceed } else { Choice::Cancel };
                        out.push(Effect::Redraw);
                    }
                    (Key::Enter, Choice::Cancel) => self.close_step(out),
                    (Key::Enter, Choice::Proceed) => self.proceed(now, out),
                    // Escape is handled above; Backspace closes the step before it gets here.
                    (Key::Escape | Key::Backspace, _) => {}
                }
            }
            Event::Pressed { spot, double, double_click_ms, made } => {
                ask.held = true;
                let early = after_shown(made).is_none_or(|d| (d as u32) < double_click_ms);
                match spot {
                    Spot::Choice(c) if !double && !early => {
                        ask.armed = Some(c);
                        self.swallow_release = false;
                    }
                    _ => {
                        self.close_step(out);
                        self.swallow_release = true;
                    }
                }
            }
            Event::Released { spot } => {
                ask.held = false;
                match ask.armed.take() {
                    None => {}
                    Some(Choice::Proceed) if spot == Spot::Choice(Choice::Proceed) => self.proceed(now, out),
                    Some(_) => self.close_step(out),
                }
            }
            // A key not made after the step showed, a key of unknown time, a composing key or a held key: nothing.
            _ => {}
        }
    }

    /// Closes the step on the screen. A confirm-only showing hides with it, the focus going back, or shows the window as
    /// it was when it opened over a shown one (D8).
    fn close_step(&mut self, out: &mut Vec<Effect>) {
        if self.end_step().is_some() {
            match self.confirm_only.as_ref().map(|c| c.was_shown) {
                Some(Some(p)) => self.back_to_shown(p, out),
                Some(None) => self.hide(0, true, out),
                None => out.push(Effect::Redraw),
            }
        }
    }

    /// Ends the step, the one way every path ends it: cancelled, hidden, summoned again, out of room, or chosen. A
    /// button that went down during it and is still down takes its release with it.
    fn end_step(&mut self) -> Option<Asking> {
        let ask = self.asking.take()?;
        if ask.held {
            self.swallow_release = true;
        }
        Some(ask)
    }

    fn proceed(&mut self, now: u64, out: &mut Vec<Effect>) {
        match self.end_step() {
            Some(ask) if ask.from_menu => {
                out.push(Effect::Redraw);
                self.command(Command::ClearHistory, out);
            }
            Some(ask) => self.run_named(now, ask.shown.action, ask.query, out),
            None => {}
        }
    }

    /// What a key names now: an entry, or a named action this build runs. Neither when it names nothing.
    fn resolve(&self, key: &EntryKey) -> Option<Target> {
        match key.named() {
            Some(n) => route(n).map(|_| Target::Named),
            None => self.set.get(key).map(|i| Target::Entry(i.entry.clone())),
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
        // Hide first, then launch, so the launched window keeps the foreground (REQ-72, REQ-77). A command hotkey's
        // launch while hidden does not hide again (04-preferences' REQ-418).
        if self.visible {
            self.hide(now, false, out);
        }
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
        let target = if self.extension(&key).is_some() { Some(Target::Named) } else { self.resolve(&key) };
        let entry = match target {
            Some(Target::Entry(entry)) => entry,
            Some(Target::Named) => {
                match item {
                    MenuItem::Pin => self.command(Command::Pin(key), out),
                    MenuItem::Unpin => self.command(Command::Unpin(key), out),
                    MenuItem::RemoveFromRecents => self.command(Command::RemoveRecent(key), out),
                    _ => {}
                }
                self.menu = None;
                return;
            }
            None => {
                self.menu = None;
                return;
            }
        };
        // A menu shown before its entry was disabled launches nothing (04-preferences' REQ-425).
        if self.disabled.contains(&key) && matches!(item, MenuItem::OpenLocation | MenuItem::RunAsAdmin) {
            self.menu = None;
            return;
        }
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
            Command::RenameAlias { key, old, new } => set_changed = self.user.rename_alias(&key, &old, &new).is_ok(),
            Command::ReplaceCommandData { user_items, aliases, pinned } => {
                self.user.user_items = user_items;
                self.user.aliases = aliases;
                self.user.pinned = pinned;
                // A path marked missing belongs to an item that may be gone; the next check marks the new ones.
                let keys: HashSet<EntryKey> = self.user.user_items.iter().map(|u| EntryKey::for_user_item(&u.path)).collect();
                self.missing.retain(|k| keys.contains(k));
                set_changed = true;
            }
            Command::ClearHistory => self.user.clear_history(),
            Command::Pin(key) => {
                if self.resolve(&key).is_none() && self.extension(&key).is_none() {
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
        let all = self.placement.map_or(MAX_LINES, |p| p.max_lines) as usize;
        all.saturating_sub(self.reserved.min(all.saturating_sub(1))).max(1)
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
        // What the content rules see of the attachment: pasted items are of a kind not read yet (03's REQ-332).
        let files = match &self.attached {
            Some(Attachment::Files(paths)) => {
                Some(Attached::Files(paths.iter().map(|p| FileRef { path: p.clone(), kind: ItemKind::Unknown }).collect()))
            }
            _ => None,
        };
        let attached = match &self.attached {
            Some(Attachment::Text(a)) => Some(a),
            Some(Attachment::Files(_)) => files.as_ref(),
            None => None,
        };
        let cx = Context { attached, typed: &self.text, window: self.front.window.as_ref() };
        match Query::parse(&self.text) {
            Some(q) => {
                let mut hits = search(&q, &self.set, &self.user.history, self.settings.search_local_apps, &mut self.matcher);
                // 04-preferences' REQ-425: a disabled entry is in no result.
                hits.retain(|h| !self.disabled.contains(&h.entry.key));
                // 03's REQ-301 section 1: entries and the named actions switched on, in one order (03's 1.3 ③).
                let on: Vec<_> = self.named.iter().filter(|i| match i.action {
                    Source::Builtin(n) => self.actions.enabled(n),
                    Source::Extension(_) => true,
                }).cloned().collect();
                let named = search_named(&q, &on, &self.user.history, &mut self.matcher);
                // 03's REQ-302, REQ-303: the actions on what is attached, or else on the window in front, join the
                // name search; with something attached nothing searches or recognizes the typed text.
                let (searched, after) = match offer(&cx, &self.actions) {
                    Offer::Query { searched, after } => (searched, after),
                    Offer::Idle(_) | Offer::Attached(_) => (Vec::new(), Vec::new()),
                };
                let content = search_content(&q, searched.into_iter().map(ContentItem::new).collect(), &mut self.matcher);
                for r in ranked(hits, named, content) {
                    match r {
                        Ranked::Entry(h) => {
                            view.lines.push(Line::Row(view.rows.len()));
                            view.rows.push(Row { entry: h.entry, section: Section::Results, alias: h.alias, matched: h.matched, highlights: h.m.highlights });
                        }
                        Ranked::Named(h) => {
                            let action = match &h.item.action {
                                Source::Builtin(n) => Action::Named(*n),
                                Source::Extension(e) => {
                                    view.push_extension(e.clone(), Section::Results, h.m.highlights, h.matched);
                                    continue;
                                }
                            };
                            view.lines.push(Line::Action(view.actions.len()));
                            view.actions.push(ActionRow {
                                action,
                                section: Section::Results,
                                highlights: h.m.highlights,
                                matched: h.matched,
                            });
                        }
                        Ranked::Content(h) => {
                            view.lines.push(Line::Action(view.actions.len()));
                            view.actions.push(ActionRow {
                                action: Action::Content(h.action),
                                section: Section::Results,
                                highlights: h.m.highlights,
                                matched: h.matched,
                            });
                        }
                    }
                }
                // 03's REQ-301: the recognized actions, then the web searches, on the typed text.
                for c in after {
                    view.lines.push(Line::Action(view.actions.len()));
                    view.actions.push(ActionRow { section: section_of(&c), action: Action::Content(c), highlights: Vec::new(), matched: None });
                }
                if view.pick_count() == 0 {
                    view.lines.push(Line::Status(Status::NoMatch { loading }));
                }
            }
            // 03's REQ-302: only the actions that take what is attached; no pinned or recent area.
            None if self.attached.is_some() => {
                let list = match attached.map(|_| offer(&cx, &self.actions)) {
                    Some(Offer::Attached(list)) => list,
                    _ => Vec::new(),
                };
                for c in list {
                    view.lines.push(Line::Action(view.actions.len()));
                    view.actions.push(ActionRow { section: section_of(&c), action: Action::Content(c), highlights: Vec::new(), matched: None });
                }
                if view.pick_count() == 0 {
                    view.lines.push(Line::Status(Status::NoActions));
                }
            }
            None => {
                let (pinned, recent) = areas(&self.set, &self.user, &self.settings, &self.actions, &self.disabled, |k| self.extension(k).cloned());
                for (section, list) in [(Section::Pinned, pinned), (Section::Recent, recent)] {
                    if list.is_empty() {
                        continue;
                    }
                    view.lines.push(Line::Header(section));
                    for z in list {
                        match z {
                            Zoned::Extension(e) => view.push_extension(e, section, Vec::new(), None),
                            Zoned::Entry(entry) => {
                                view.lines.push(Line::Row(view.rows.len()));
                                view.rows.push(Row { entry, section, alias: None, matched: None, highlights: Vec::new() });
                            }
                            Zoned::Named(n) => {
                                view.lines.push(Line::Action(view.actions.len()));
                                view.actions.push(ActionRow { action: Action::Named(n), section, highlights: Vec::new(), matched: None });
                            }
                        }
                    }
                }
                // 03's REQ-303: the rows on the window in front, with no header.
                if let Offer::Idle(list) = offer(&cx, &self.actions) {
                    for c in list {
                        view.lines.push(Line::Action(view.actions.len()));
                        view.actions.push(ActionRow { action: Action::Content(c), section: Section::Front, highlights: Vec::new(), matched: None });
                    }
                }
                if view.pick_count() == 0 {
                    view.lines.push(Line::Status(Status::Guide { loading }));
                }
            }
        }
        view
    }
}

/// Where a content action shows outside the name search (03's REQ-301 sections 2 and 3).
fn section_of(c: &ContentAction) -> Section {
    if c.kind() == ContentKind::WebSearch {
        Section::WebSearch
    } else {
        Section::Recognized
    }
}

/// What a pinned or recent key shows as.
#[derive(Clone, Debug)]
pub enum Zoned {
    Extension(Extension),
    Entry(Arc<Entry>),
    Named(Named),
}

/// The pinned area in its order and the recent area most recent first, each cut to its limit; recent leaves
/// out pinned keys (REQ-61 to REQ-66). Keys with nothing to show right now are skipped, not dropped: an entry that
/// is not there, or a named action switched off (03's spec 2.8, K-25) or not run by this build.
pub fn empty_areas(set: &SearchSet, user: &UserData, settings: &Settings, actions: &ActionSettings) -> (Vec<Zoned>, Vec<Zoned>) {
    empty_areas_without(set, user, settings, actions, &BTreeSet::new())
}

/// [`empty_areas`] with the disabled entries skipped like a key with nothing to show (04-preferences' REQ-425): their
/// pins and recents stay recorded, so enabling one shows it again in its place.
pub fn empty_areas_without(
    set: &SearchSet,
    user: &UserData,
    settings: &Settings,
    actions: &ActionSettings,
    disabled: &BTreeSet<EntryKey>,
) -> (Vec<Zoned>, Vec<Zoned>) {
    areas(set, user, settings, actions, disabled, |_| None)
}

fn areas(
    set: &SearchSet,
    user: &UserData,
    settings: &Settings,
    actions: &ActionSettings,
    disabled: &BTreeSet<EntryKey>,
    extension: impl Fn(&EntryKey) -> Option<Extension>,
) -> (Vec<Zoned>, Vec<Zoned>) {
    // While "search local apps" is off, entries from the REQ-20 sources are not shown in either area; their
    // pins and recents stay recorded, so turning the setting on shows them again in the same order (the
    // code owner's answer of 2026-12-04). The display limits apply to what is shown.
    let resolve = |k: &EntryKey| match k.named() {
        Some(n) => (route(n).is_some() && actions.enabled(n)).then_some(Zoned::Named(n)),
        None if disabled.contains(k) => None,
        None => set.get(k).map(|i| i.entry.clone()).filter(|e| settings.search_local_apps || !e.is_system()).map(Zoned::Entry)
            .or_else(|| extension(k).map(Zoned::Extension)),
    };
    let pinned: Vec<Zoned> = user.pinned.iter().filter_map(resolve).take(settings.pinned_limit as usize).collect();
    let recent: Vec<Zoned> = if settings.show_recents {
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

/// What a command hotkey's key says of its target when the target is gone: a named action's id, or the last part of
/// an entry's path or address.
pub fn key_name(key: &EntryKey) -> String {
    let s = key.as_str();
    let rest = s.split_once('|').map_or(s, |(_, r)| r);
    let last = rest.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(rest);
    if last.is_empty() { s.to_string() } else { last.to_string() }
}

/// What a key names now.
enum Target {
    Entry(Arc<Entry>),
    Named,
}

/// How a named action runs. `None`: not in this build; such an action shows nowhere.
#[derive(Clone, Copy)]
enum Route {
    /// Through the system: the power calls (03's REQ-312 to REQ-314) and the snipping tool (REQ-336).
    System,
    /// In the session itself (03's REQ-315).
    ClearUsageHistory,
    /// A window of the launcher's own (REQ-334, REQ-335, REQ-337).
    Tool(Tool),
    /// 04-preferences' 退出 (REQ-407): the program ends.
    Quit,
}

/// The confirm step's room on the screen: one place for the rule, so it is easy to change.
pub mod confirm {
    use crate::placement::Placement;

    /// The lines the step draws: what will happen, then Cancel, then the action.
    pub const LINES: usize = 3;
    pub const CANCEL_LINE: usize = 1;
    pub const PROCEED_LINE: usize = 2;

    /// Whether a window at this placement shows the whole step. When it does not, the step does not open and the
    /// action does not run: a notice says why (the operator's decision on PR 3's review).
    pub fn fits(p: &Placement) -> bool {
        p.max_lines as usize >= LINES && crate::placement::window_height(p, LINES) >= crate::placement::slot_rect(p, PROCEED_LINE).1
    }
}

/// Whether this build runs a named action: one it does not run shows nowhere (04-preferences' overview included).
pub fn runs(n: Named) -> bool {
    route(n).is_some()
}

fn route(n: Named) -> Option<Route> {
    match n {
        Named::Lock | Named::Sleep | Named::SignOut | Named::Restart | Named::ShutDown | Named::Screenshot => Some(Route::System),
        Named::ClearUsageHistory => Some(Route::ClearUsageHistory),
        Named::WindowInfo => Some(Route::Tool(Tool::WindowInfo)),
        Named::ClipboardHistory => Some(Route::Tool(Tool::ClipboardHistory)),
        Named::ColorPicker => Some(Route::Tool(Tool::ColorPicker)),
        Named::NoSummonAdd => Some(Route::Tool(Tool::NoSummon)),
        Named::Quit => Some(Route::Quit),
        Named::Settings => Some(Route::Tool(Tool::Settings)),
    }
}

/// What the confirm step does with an event (03's REQ-311, SAFE-301), one place for every kind.
enum ToConfirm {
    /// The step handles it.
    Acts,
    /// It goes on as usual and the step stays.
    Keeps,
    /// The step closes first; a `swallowed` event then does nothing else.
    Cancels { swallowed: bool },
}

fn to_confirm(e: &Event) -> ToConfirm {
    match e {
        // A Backspace that removes the attachment changes what shows, as typing does.
        Event::Key { key: Key::Backspace, .. } | Event::KeyMade { key: Key::Backspace, .. } | Event::Pasted(_) => {
            ToConfirm::Cancels { swallowed: false }
        }
        Event::Key { .. } | Event::KeyMade { .. } | Event::Pressed { .. } | Event::Released { .. } | Event::StepShown { .. } => {
            ToConfirm::Acts
        }
        // The rows behind the step change; the step stays.
        Event::Front(_) | Event::FrontShown { .. } => ToConfirm::Keeps,
        Event::CatalogReady(_)
        | Event::UserItemsChecked(_)
        | Event::LaunchFinished { .. }
        | Event::ActionFinished { .. }
        | Event::ToolOpened { .. }
        | Event::HotkeyRegistered { .. }
        | Event::SettingsChanged(_)
        | Event::MonitorsChanged(_)
        | Event::Command(_)
        | Event::ActionSettingsChanged(_)
        | Event::DisabledEntries(_)
        | Event::LastCopy(_) => ToConfirm::Keeps,
        // 04-preferences' C3: the app drops a command hotkey's press while a step shows; one that came here anyway is
        // the step's, which does nothing with it.
        Event::CommandHotkey { .. } => ToConfirm::Acts,
        Event::Hotkey { .. }
        | Event::SecondInstance { .. }
        | Event::TextChanged(_)
        | Event::Deactivated
        | Event::DragEnded { .. } => {
            ToConfirm::Cancels { swallowed: false }
        }
        Event::RowClicked(_) | Event::RowMenu(_) | Event::MenuChosen { .. } | Event::WindowMenu | Event::WindowMenuChosen(_) => {
            ToConfirm::Cancels { swallowed: true }
        }
    }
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
    ActionSettings { bring_in: BringIn::Off, engines: Vec::new(), disabled: named.chain(content).collect(), ..ActionSettings::default() }
}
