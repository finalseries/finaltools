//! The launcher window and its message loop. Window messages become session events; session effects become
//! calls. The app state lives in a thread-local cell that is borrowed only for short, non-reentrant work: no
//! borrow is held across a call that can send a message to one of our windows (showing, hiding, focusing,
//! moving, menus, dialogs). A panic while handling one action is caught here, logged, and costs that one
//! action, not the process.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ft_actions_core::content::{FrontWindow, Unread, WindowKind};
use ft_actions_core::offer::{ContentAction, StartAt};
use ft_actions_core::registry::Named;
use ft_actions_win::System;
use ft_clip_core::session::{self as clip, layout::Layout as HistoryLayout};
use ft_clip_core::history::{Clear, Refusal};
use ft_clip_core::model::Kind;
use ft_clip_core::settings::ClipSettings;
use ft_clip_win::engine::{Engine, EngineOptions};
use ft_clip_win::ops::{Done, Op, Ops};
use ft_clip_win::paste::Delivered;
use ft_clip_win::tap::{self, Brought, Tap};
use ft_common::summon::{EqualHotkeys, Hotkeys};
use ft_launcher_core::catalog::{CatalogSnapshot, EntryKey};
use ft_launcher_core::chip;
use ft_launcher_core::placement::{slot_at, slot_rect, window_height, PlaceInput, PointPx, INPUT_HEIGHT_DIP, LINE_HEIGHT_DIP};
use ft_launcher_core::surface::{self, Foreground, Input, Mode, Surface};
use ft_launcher_core::session::{
    Action, ActionOutcome, ActionRow, ActionSettings, AllowAll, Attachment, Choice, Command, Confirm, Copied, Effect, Event, Failure, Key,
    LaunchOutcome, Line, MenuItem, Notice, PastedPaths, Power, Rgb, Section, Session, Spot, Status, SummonGate, Tool, WindowItem,
};
use ft_actions_core::registry::ContentKind;
use ft_launcher_core::settings::Hotkey;
use ft_launcher_core::user::UserItem;
use ft_prefs_core::groups::Group;
use ft_prefs_core::hotkey::form;
use ft_prefs_core::notice::{kept_notice, report_notice, Held};
use ft_prefs_core::prefs::Prefs;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, ScreenToClient, UpdateWindow, SelectObject, SetBkColor, SetBkMode, SetTextColor, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_WORDBREAK, HBRUSH, HDC, HFONT,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::Ime::{ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_COMPSTR};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_APPS, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F10, VK_INSERT, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::copy::{EngineSlot, Slot, ThisRun, EXIT_WAIT, RUN_WITHIN, SHOWINGS};
use crate::dialogs::{ask_alias, ask_clear, modal_open, ours, pick_path, text_of, track_menu};
use crate::front::{classify, Classified, Give, OnSummon, Reads};
use crate::icons::{self, IconReady, IconRequest};
use crate::indexer::{self, FromIndexer, Indexer, ToIndexer};
use crate::info;
use crate::picker;
use crate::tool::Started;
use crate::instance::{self, Acquired, WM_SECOND_INSTANCE};
use crate::history::{Answer, HistoryMode, Job, WHEEL_DIP};
use crate::live::{
    ActionMailbox, ActionSettingsLink, ClipSettingsLink, LaunchMailbox, Links, PrefsLink, SettingsFileWatch, SettingsLink,
    WM_ACTION_SETTINGS, WM_CLIP_SETTINGS, WM_PREFS, WM_SETTINGS, WM_STORE,
};
use crate::launch::launch;
use crate::monitors::{self, Monitors};
use crate::paste_slot::PasteSlot;
use crate::render::{Chip, Marked, Renderer, Scene, SceneLine, CHIP_PAD, FONT, ICON_DIP};
use crate::sources::SourceDirs;
use crate::storage::{Flusher, Start, Store};
use crate::theme::{self, Palette};
use crate::util::{flush_log, guarded, log, open_log, Apartment};

const WM_INDEXER: u32 = WM_APP + 2;
const WM_ICON: u32 = WM_APP + 3;
const WM_LAUNCHED: u32 = WM_APP + 4;
/// The engine: the history changed (02's REQ-258).
const WM_HISTORY_CHANGED: u32 = WM_APP + 6;
/// The history worker answered.
const WM_HISTORY_WORKER: u32 = WM_APP + 7;
/// The clipboard history's engine has started, or could not.
const WM_ENGINE_STARTED: u32 = WM_APP + 9;
/// The history's command thread answered.
const WM_HISTORY_OPS: u32 = WM_APP + 10;
/// An action thread finished (03).
const WM_ACTED: u32 = WM_APP + 12;
/// A confirm step is painted and on the screen: `wParam` is its number. Posted, it is taken before any input already
/// queued, and its message time is the step's shown moment (03's REQ-311).
const WM_STEP_SHOWN: u32 = WM_APP + 13;
/// A paste key's reader finished (03's REQ-328).
const WM_PASTED: u32 = WM_APP + 14;
/// The read of File Explorer's folder ended; its answer waits in the app's slot (03's REQ-303).
const WM_FRONT_READ: u32 = WM_APP + 15;
/// Front rows are painted and on the screen: `wParam` is their generation, `lParam` which rows. Posted, it is taken
/// before any input already queued, and its message time is their shown moment (03's K-19).
const WM_FRONT_SHOWN: u32 = WM_APP + 16;
/// Test builds only: a direct clipboard write saw something; the state file is written again.
#[cfg(feature = "desktop-tests")]
const WM_TEST_SEEN: u32 = WM_APP + 0x34;
/// Test builds only: the next loss of activation leaves the history shown (the way CW-12 asks for).
#[cfg(feature = "desktop-tests")]
pub const WM_TEST_HOLD: u32 = WM_APP + 0x31;
/// Test builds only: a window of FinalTools comes to the front (CW-13); wParam 1 closes it again.
#[cfg(feature = "desktop-tests")]
pub const WM_TEST_FRONT: u32 = WM_APP + 0x32;
/// Test builds only: the next clipboard write of a take fails after the clipboard was emptied (the way CP-17
/// asks the implementation to give; the clipboard thread's `WriteFault`).
#[cfg(feature = "desktop-tests")]
pub const WM_TEST_WRITE_FAULT: u32 = WM_APP + 0x33;
const HOTKEY_ID: i32 = 1;
const HISTORY_HOTKEY_ID: i32 = 2;
const NOTICE_CLASS: &str = "FinalTools.Notice";
const NOTICE_TIMER: usize = 1;
/// On the launcher window: paint a confirm step again that no frame has shown yet.
const STEP_PAINT_TIMER: usize = 2;
const STEP_PAINT_MS: u32 = 100;
/// The running read of File Explorer's folder reached its deadline.
const FRONT_READ_TIMER: usize = 3;
const NOTICE_MS: u32 = 8000;
/// Where the input box sits inside the input row, in DIP.
const EDIT_LEFT: u32 = 16;
const EDIT_TOP: u32 = 12;
const EDIT_HEIGHT: u32 = 32;
const EDIT_FONT_DIP: u32 = 20;

pub struct Options {
    pub data_dir: PathBuf,
    pub sources: SourceDirs,
    /// Asked before every summon (WIN-10); allows by default. 04-preferences supplies its own.
    pub gate: Box<dyn SummonGate>,
    /// Lock, sleep, sign out, restart and shut down (03's REQ-312 to REQ-314), handed over by the program's binary.
    /// `None`: each fails with a notice. A `desktop-tests` build ignores it and records what it would have run.
    pub power: Option<fn(Power) -> ActionOutcome>,
    /// Test builds only: detach the input method from the input boxes, so injected letters are not composed.
    #[cfg(feature = "desktop-tests")]
    pub detach_input_method: bool,
    /// Test builds only: after every event, write what the window shows to this file.
    #[cfg(feature = "desktop-tests")]
    pub state_file: Option<PathBuf>,
    /// Test builds only: every monitor's work area cut to at most this width and height in pixels (CM-05).
    #[cfg(feature = "desktop-tests")]
    pub work_area: Option<(i32, i32)>,
}

impl Options {
    /// This data folder and these sources, with the default gate.
    pub fn new(data_dir: PathBuf, sources: SourceDirs) -> Options {
        Options {
            data_dir,
            sources,
            gate: Box::new(AllowAll),
            power: None,
            #[cfg(feature = "desktop-tests")]
            detach_input_method: false,
            #[cfg(feature = "desktop-tests")]
            state_file: None,
            #[cfg(feature = "desktop-tests")]
            work_area: None,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Handles {
    hwnd: HWND,
    edit: HWND,
    notice: HWND,
}

struct App {
    session: Session,
    /// The history mode (02-clipboard).
    history: HistoryMode,
    /// The two hotkeys as the settings give them (REQ-249).
    hotkeys: Hotkeys,
    clip_link: ClipSettingsLink,
    _clip_watch: Option<SettingsFileWatch>,
    /// The clipboard history's settings now in force.
    clip: ClipSettings,
    /// The engine while it starts on its own thread.
    engine_start: Option<EngineStart>,
    store: Store,
    monitors: Monitors,
    gate: Box<dyn SummonGate>,
    settings_link: SettingsLink,
    _settings_watch: Option<SettingsFileWatch>,
    launched: LaunchMailbox,
    actions_link: ActionSettingsLink,
    _actions_watch: Option<SettingsFileWatch>,
    /// 04's settings now in force (spec 2.9).
    prefs: Prefs,
    prefs_link: PrefsLink,
    _prefs_watch: Option<SettingsFileWatch>,
    /// While notices are held (at start, and while the mailboxes are drained), the hold.
    held: Option<Held>,
    /// Notices placed so far.
    placed: u64,
    /// What actions run against: the real system, or in test builds the recorder.
    system: Arc<dyn System>,
    acted: ActionMailbox,
    /// What 03 may bring in from the last copy; the clipboard thread fills it (03's REQ-325).
    tap: Arc<Tap>,
    /// The paste key's request for the files on the clipboard and its one reader (03's REQ-328). A hide or the next
    /// paste key ends the request, so a late answer is dropped unread.
    paste: PasteSlot<ClipSettings>,
    /// The chip label the input box was last laid out for.
    chip_laid: Option<String>,
    /// Test builds only: the age the tap gave the attached copy at its summon.
    #[cfg(feature = "desktop-tests")]
    brought_age: Option<u32>,
    /// The window the focus went back to before the launcher's last hide, as the surface had it then.
    hidden_origin: Option<HWND>,
    /// For each action that runs, the window in front at its summon: a failure gives it the focus back (REQ-306).
    running: HashMap<u64, Summoner>,
    /// How many times the surface has been shown, in either mode.
    showings: u64,
    /// Test builds only: what the actions handed on instead of opening it.
    #[cfg(feature = "desktop-tests")]
    recorder: ft_actions_win::Recorder,
    indexer: Indexer,
    from_indexer: Receiver<FromIndexer>,
    icon_tx: Sender<IconRequest>,
    icon_rx: Receiver<IconReady>,
    icons: HashMap<(EntryKey, u32), Option<Arc<Vec<u8>>>>,
    icons_asked: HashSet<(EntryKey, u32)>,
    renderer: Option<Renderer>,
    /// The confirm step whose shown report was posted: reported once, after a frame that drew it.
    reported_step: Option<u64>,
    /// The front rows whose shown report was posted, as `(generation, rows)`: each pair once.
    reported_front: Option<(u64, u8)>,
    /// Which showing gets which answer of File Explorer's folder (03's REQ-303).
    reads: Reads,
    /// The answer of the read that ended, until the window thread takes it.
    front_answer: Arc<Mutex<Option<crate::front::Done>>>,
    /// The clipboard history's engine as copy path sees it (03's REQ-331).
    engine_slot: Arc<EngineSlot<Engine>>,
    /// Test builds only: what direct clipboard writes saw.
    #[cfg(feature = "desktop-tests")]
    direct_seen: Arc<DirectSeen>,
    palette: Palette,
    edit_brush: HBRUSH,
    font: HFONT,
    font_dpi: u32,
    /// Which mode the window shows, and the window the focus goes back to.
    surface: Surface<HWND>,
    start: Instant,
    /// Where the next item menu opens: at the pointer after a right-click, else under the selected row.
    menu_at_pointer: bool,
    /// The history's commands, run in order off this thread (plan 1.6).
    ops: Option<Ops>,
    /// Tickets of the history's takes, counting up, and the one whose answer is awaited.
    take_ticket: u64,
    pending_take: Option<u64>,
    /// The window the focus was handed back to at the history's last hide: where a paste goes (REQ-280, REQ-287).
    handed: Option<HWND>,
    /// A left press landed in the history since it showed: only then does a double-click there take a row (03's
    /// entry to the history, the operator's (S)).
    history_pressed: bool,
    notice: String,
    detach_input_method: bool,
    #[cfg(feature = "desktop-tests")]
    state_file: Option<PathBuf>,
    #[cfg(feature = "desktop-tests")]
    menu_open: Option<Vec<String>>,
    /// Test builds only: the window of FinalTools that CW-13 brings to the front.
    #[cfg(feature = "desktop-tests")]
    test_front: HWND,
    /// Test builds only: CP-17's write fault, handed to the engine at its start.
    #[cfg(feature = "desktop-tests")]
    write_fault: ft_clip_win::WriteFault,
    /// Test builds only: the clear dialog while it is open, by what it clears.
    #[cfg(feature = "desktop-tests")]
    dialog_open: Option<String>,
}

/// The window in front when the launcher was summoned for an action, and the showing it was summoned at.
struct Summoner {
    window: HWND,
    showings: u64,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static H: Cell<Handles> = Cell::new(Handles::default());
    /// Set while the launcher itself changes the input text, so the change is not reported back.
    static SUPPRESS: Cell<bool> = const { Cell::new(false) };
    /// Set while the launcher itself places the window, so the system's suggested DPI rectangle is ignored.
    static POSITIONING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` on the app state. The borrow ends when `f` returns; `f` must not call anything that can send a
/// message to one of our windows.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => {
            log("app state was already borrowed; event dropped");
            None
        }
    })
}

fn handles() -> Handles {
    H.with(|h| h.get())
}

/// A line of the detailed trace that the desktop tests read when one fails: what the hotkey found, what showing
/// and hiding achieved, where the activation went. Written only in test builds, so the measured launcher pays
/// nothing for it.
fn trace(line: impl FnOnce() -> String) {
    #[cfg(feature = "desktop-tests")]
    log(&line());
    #[cfg(not(feature = "desktop-tests"))]
    let _ = line;
}

/// A window for the trace: ours (and which), none, or another process's, by process id and class.
fn describe(hwnd: HWND) -> String {
    if hwnd.is_invalid() {
        return "none".into();
    }
    let h = handles();
    if hwnd == h.hwnd {
        return "the launcher".into();
    }
    if hwnd == h.notice {
        return "the notice".into();
    }
    let mut pid = 0u32;
    let mut class = [0u16; 64];
    // SAFETY: plain queries; the buffer outlives the call.
    let n = unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        GetClassNameW(hwnd, &mut class)
    };
    let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
    if ours(hwnd) {
        format!("our {class}")
    } else {
        format!("process {pid} {class}")
    }
}

fn px(dpi: u32, dip: u32) -> i32 {
    ft_launcher_core::placement::Dpi(dpi).px(dip)
}

/// Runs the launcher until its window is closed. Returns the process exit code.
pub fn run(opts: Options) -> i32 {
    // SAFETY: set once, before any window exists (WIN-01).
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let _apartment = Apartment::enter();
    let Ok(store) = Store::open(&opts.data_dir) else {
        refuse(&format!("无法使用数据文件夹 {}。", opts.data_dir.display()));
        return 2;
    };
    open_log(&opts.data_dir);
    // A diagnosing run (PERF-204's): the clipboard thread's holds and the paste's surroundings in the trace.
    #[cfg(feature = "desktop-tests")]
    if std::env::var_os("FT_TRACE_CLIPBOARD").is_some() {
        ft_clip_win::diag::switch_on();
    }
    let _instance = match instance::acquire(&opts.data_dir) {
        Acquired::First(i) => i,
        Acquired::HandedOver => {
            log("another launcher runs on this data folder; handed over");
            flush_log(Duration::from_secs(2));
            return 0;
        }
        Acquired::Failed(reason) => {
            log(&format!("second start could not hand over: {reason}"));
            refuse(&reason);
            return 4;
        }
    };
    // The window first, then the settings and the hotkey (PERF-04). The window gets the name a second start
    // finds it by only after the hotkey is registered: whoever finds it can summon it.
    let Some(h) = guarded("window creation", create_windows).flatten() else {
        log("the launcher window could not be created");
        flush_log(Duration::from_secs(2));
        return 3;
    };
    // Every settings file is loaded, then watched through the store, and each watch's start check reads its file
    // once more: one cutoff then gives what the program starts on and what the startup notice says, together. A
    // change accepted after the cutoff reaches the program through its link, as any change to a file does.
    let _ = store.load_settings();
    let user = store.load_user_data();
    let _ = store.load_clip_settings();
    let _ = store.load_action_settings();
    let _ = store.load_prefs();
    let links = Links::new();
    store.connect(links.clone());
    let checker = store.checker();
    let [settings_watch, clip_watch, actions_watch, prefs_watch] = Group::ALL.map(|g| {
        let watch = SettingsFileWatch::start_group(&opts.data_dir, g, checker.clone());
        if watch.is_none() {
            log(&format!("the {} file cannot be watched; its changes reach this launcher through its link only", g.file()));
        }
        watch
    });
    let Start { settings, clip: clip_settings, actions: action_settings, prefs, report } = store.cutoff();
    #[cfg(feature = "desktop-tests")]
    if let Some(cut) = opts.work_area {
        let _ = WORK_AREA.set(cut);
    }
    let monitors = enumerate_monitors();
    let tap = Arc::new(Tap::default());
    tap.want(action_settings.bring_in.limit());
    let session = Session::with_actions(settings.clone(), user, monitors.infos.clone(), action_settings);
    let hotkeys = Hotkeys::new(settings.hotkey, clip_settings.hotkey);
    let history = HistoryMode::new(history_session(&settings, &clip_settings, &monitors, None), None);

    H.with(|c| c.set(h));
    #[cfg(feature = "desktop-tests")]
    let detach = opts.detach_input_method;
    #[cfg(not(feature = "desktop-tests"))]
    let detach = false;
    if detach {
        // SAFETY: detaching the input method from our own edit control.
        unsafe {
            windows::Win32::UI::Input::Ime::ImmAssociateContext(h.edit, windows::Win32::UI::Input::Ime::HIMC::default());
        }
    }
    let (indexer, from_indexer) = indexer::spawn(opts.sources.clone(), h.hwnd.0 as isize, WM_INDEXER);
    let (icon_tx, icon_rx) = icons::spawn(h.hwnd.0 as isize, WM_ICON);
    let palette = theme::current();
    // A build with the desktop tests has no real system: nothing reaches a browser or a separate Explorer.
    // Terminal starts reach only the test's own helper copies, named by the desktop tests at spawn.
    #[cfg(feature = "desktop-tests")]
    let recorder = ft_actions_win::Recorder::with_helpers(
        std::env::var_os("FT_TEST_HELPERS").map(|v| std::env::split_paths(&v).collect()).unwrap_or_default(),
    );
    #[cfg(feature = "desktop-tests")]
    let system: Arc<dyn System> = Arc::new(recorder.clone());
    // The recorder stands in for the power calls too: whatever was handed over is never called.
    #[cfg(feature = "desktop-tests")]
    let _ = opts.power;
    #[cfg(not(feature = "desktop-tests"))]
    let system: Arc<dyn System> = Arc::new(Desk { power: opts.power });
    let app = App {
        session,
        history,
        hotkeys,
        clip_link: links.clip.clone(),
        _clip_watch: clip_watch,
        clip: clip_settings,
        engine_start: None,
        store,
        monitors,
        gate: opts.gate,
        settings_link: links.settings.clone(),
        _settings_watch: settings_watch,
        launched: LaunchMailbox::default(),
        actions_link: links.actions.clone(),
        _actions_watch: actions_watch,
        prefs,
        prefs_link: links.prefs.clone(),
        _prefs_watch: prefs_watch,
        // The startup hold: released once start is over, just before the message loop.
        held: Some(Held::new(0)),
        placed: 0,
        system,
        acted: ActionMailbox::default(),
        tap,
        paste: PasteSlot::default(),
        chip_laid: None,
        #[cfg(feature = "desktop-tests")]
        brought_age: None,
        hidden_origin: None,
        running: HashMap::new(),
        showings: 0,
        #[cfg(feature = "desktop-tests")]
        recorder,
        indexer,
        from_indexer,
        icon_tx,
        icon_rx,
        icons: HashMap::new(),
        icons_asked: HashSet::new(),
        renderer: Renderer::new().map_err(|e| log(&format!("renderer: {e}"))).ok(),
        reported_step: None,
        reported_front: None,
        reads: Reads::default(),
        front_answer: Arc::new(Mutex::new(None)),
        engine_slot: EngineSlot::new(),
        #[cfg(feature = "desktop-tests")]
        direct_seen: Arc::new(DirectSeen::default()),
        palette,
        // SAFETY: a brush owned by the app and deleted when replaced.
        edit_brush: unsafe { CreateSolidBrush(palette.background.colorref()) },
        font: HFONT::default(),
        font_dpi: 0,
        surface: Surface::new(),
        start: Instant::now(),
        menu_at_pointer: false,
        ops: None,
        take_ticket: 0,
        pending_take: None,
        handed: None,
        history_pressed: false,
        notice: String::new(),
        detach_input_method: detach,
        #[cfg(feature = "desktop-tests")]
        state_file: opts.state_file.clone(),
        #[cfg(feature = "desktop-tests")]
        menu_open: None,
        #[cfg(feature = "desktop-tests")]
        test_front: HWND::default(),
        #[cfg(feature = "desktop-tests")]
        write_fault: ft_clip_win::WriteFault::default(),
        #[cfg(feature = "desktop-tests")]
        dialog_open: None,
    };
    APP.with(|c| *c.borrow_mut() = Some(app));
    // SAFETY: plain query on our window.
    set_edit_font(unsafe { GetDpiForWindow(h.hwnd) });
    let user_items = user_item_paths();
    register_hotkeys();
    with(|a| a.indexer.send(ToIndexer::Summoned { user_items }));
    links.settings.attach(h.hwnd, WM_SETTINGS);
    // SAFETY: naming our own window; from here a second start finds it.
    if unsafe { SetWindowTextW(h.hwnd, &HSTRING::from(instance::window_title(&opts.data_dir))) }.is_err() {
        log("the launcher window could not be named; a second start will not find it");
    }
    start_engine(&opts.data_dir, clip_settings, h.hwnd);
    links.clip.attach(h.hwnd, WM_CLIP_SETTINGS);
    links.actions.attach(h.hwnd, WM_ACTION_SETTINGS);
    links.prefs.attach(h.hwnd, WM_PREFS);
    with(|a| a.store.announce_to(h.hwnd, WM_STORE));
    // The startup notice (REQ-408), after the notices start placed and held.
    let report = report_notice(&report);
    if let Some(r) = &report {
        log(&format!("notice: {r}"));
    }
    release_notices(report.as_deref());

    let mut msg = MSG::default();
    // SAFETY: the standard message loop of this thread.
    unsafe {
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0).0;
            if r <= 0 {
                break;
            }
            // Outcomes and settings whose announcement could not be posted arrive with the next message.
            guarded("mailboxes", drain_mailboxes);
            // 03's window info takes its own keys first; anything not for it goes on as before.
            if guarded("window info keys", || info::pre_translate(&msg)).unwrap_or(false) {
                continue;
            }
            if guarded("key handling", || pre_translate(&msg)).unwrap_or(false) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // 03's tools end with the loop, giving nothing back; a pick's ticket ends with the session.
    guarded("tools at exit", || {
        picker::finish_exit();
        info::close_exit();
    });
    // Dropping the app finishes every pending write and stops its threads: the history's workers first, then the
    // engine. Copy path is refused from here on; a copy already handed to the engine is waited for, at most
    // `EXIT_WAIT`, and one still in flight then keeps the engine until the process ends.
    let app = APP.with(|c| c.borrow_mut().take());
    let app = app.map(|mut a| {
        a.engine_slot.close();
        if let Some(start) = a.engine_start.take() {
            let _ = start.thread.join();
        }
        if let Some(mut ops) = a.ops.take() {
            ops.stop();
        }
        a.history.shutdown();
        if !a.engine_slot.wait_idle(EXIT_WAIT) {
            log("exit: a copy path is still with the clipboard engine; the process end stops it");
        }
        a
    });
    drop(app);
    flush_log(Duration::from_secs(2));
    0
}

/// Says why this start ends, in a message box, since there is no launcher window to show it in.
fn refuse(reason: &str) {
    // SAFETY: a message box with no owner; the strings outlive the call.
    unsafe {
        MessageBoxW(None, &HSTRING::from(reason), w!("FinalTools"), MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
    }
}

/// The real system, with the power calls the binary handed over (03's REQ-312 to REQ-314); without them every power
/// action is refused.
#[cfg(not(feature = "desktop-tests"))]
struct Desk {
    power: Option<fn(Power) -> ActionOutcome>,
}

#[cfg(not(feature = "desktop-tests"))]
impl System for Desk {
    fn home(&self) -> Option<String> {
        ft_actions_win::Shell.home()
    }
    fn variable(&self, name: &str) -> Option<String> {
        ft_actions_win::Shell.variable(name)
    }
    fn kind(&self, path: &std::path::Path) -> Option<ft_actions_win::Kind> {
        ft_actions_win::Shell.kind(path)
    }
    fn open_address(&self, address: &str) -> ActionOutcome {
        ft_actions_win::Shell.open_address(address)
    }
    fn open_folder(&self, folder: &std::path::Path) -> ActionOutcome {
        ft_actions_win::Shell.open_folder(folder)
    }
    fn select_in_folder(&self, file: &std::path::Path) -> ActionOutcome {
        ft_actions_win::Shell.select_in_folder(file)
    }
    fn select_in_explorer(&self, path: &std::path::Path) -> ActionOutcome {
        ft_actions_win::Shell.select_in_explorer(path)
    }
    fn power(&self, p: Power) -> ActionOutcome {
        self.power.map_or(ActionOutcome::Failed(Failure::Refused), |f| f(p))
    }
    fn find(&self, file: &str) -> Option<PathBuf> {
        ft_actions_win::Shell.find(file)
    }
    fn identify(&self, word: &str) -> Result<(PathBuf, String), Failure> {
        ft_actions_win::Shell.identify(word)
    }
    fn start(&self, s: &ft_actions_win::Start) -> ActionOutcome {
        ft_actions_win::Shell.start(s)
    }
    fn snip(&self) -> ActionOutcome {
        ft_actions_win::Shell.snip()
    }
}

/// Test builds only: what direct clipboard writes saw, for the state file: failed opens, and whether the owner
/// right after the text was set was the writer's window (0 not seen, 1 no, 2 yes).
#[cfg(feature = "desktop-tests")]
#[derive(Default)]
struct DirectSeen {
    opens_failed: std::sync::atomic::AtomicU32,
    owner: std::sync::atomic::AtomicU8,
}

/// How long an action that ends the Windows session, or the end of the session itself, waits for the data to be on
/// disk (the operator's decision: not on disk within 2 s, the action does not run).
const FLUSH_WITHIN: Duration = Duration::from_secs(2);

/// Whether an action ends the Windows session, so it runs only once the data is on disk.
fn ends_session(action: &Action) -> bool {
    matches!(action, Action::Named(n) if n.power().is_some_and(Power::ends_session))
}

/// Runs an action on its own thread. One that ends the Windows session first has `flush` put the data on disk; when
/// it cannot, in time or at all, the action does not run (the operator's decision).
fn run_action(action: &Action, system: &dyn System, flush: impl FnOnce() -> bool) -> ActionOutcome {
    if ends_session(action) && !flush() {
        return ActionOutcome::Failed(Failure::Unsaved);
    }
    guarded("action", || ft_actions_win::run(action, system)).unwrap_or(ActionOutcome::Failed(Failure::Refused))
}

impl Drop for App {
    fn drop(&mut self) {
        // SAFETY: GDI objects the app owns; the windows that used them are gone by now.
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(self.edit_brush.into());
            }
        }
    }
}

/// Launch and action outcomes and settings that wait in their mailboxes. Notices of this module are held while they
/// are applied, then shown together after any notice placed meanwhile, so none replaces another.
fn drain_mailboxes() {
    let held = hold_notices();
    let _ = guarded("mailboxes", drain_mailboxes_held);
    if held {
        release_notices(None);
    }
}

fn drain_mailboxes_held() {
    let Some((outcomes, acted, settings, clip, actions, prefs, kept)) = with(|a| {
        (a.launched.drain(), a.acted.drain(), a.settings_link.take(), a.clip_link.take(), a.actions_link.take(), a.prefs_link.take(), a.store.take_kept())
    }) else {
        return;
    };
    for (ticket, outcome) in outcomes {
        log(&format!("launch {ticket}: {outcome:?}"));
        dispatch(Event::LaunchFinished { ticket, outcome });
    }
    for (ticket, outcome) in acted {
        action_finished(ticket, outcome);
    }
    pasted();
    if let Some(s) = settings {
        apply_settings(s);
    }
    if let Some(s) = clip {
        apply_clip_settings(s);
    }
    if let Some(s) = actions {
        apply_action_settings(s);
    }
    if let Some(p) = prefs {
        apply_prefs(p);
    }
    for k in kept {
        hold_or_show(&kept_notice(k.holder, &k.name, k.unread, k.saved));
    }
    drain_history_ops();
}

/// 04's settings, from `preferences.json`, applied without a restart. Nothing reads them yet but the test state.
fn apply_prefs(p: Prefs) {
    with(|a| a.prefs = p);
    write_test_state();
}

/// At the end of the Windows session: only what the save needs, and nothing whose wait has no bound, until `until`.
/// Launch and action outcomes (recent entries, learning) and new launcher settings go through the session, which only
/// computes; of what it asks for, only the saves are applied ([`drain_effects`]): nothing is painted, no step is
/// reported shown, no window is shown, hidden or moved, no notice, no hotkey registration, and no focus is handed
/// back. Clipboard settings and the history's answers go through the clipboard engine, whose calls wait without a
/// limit, and action settings save nothing of the launcher's: they are left. Once `until` passes, what is left waits
/// and the flush gets what time remains, which may be none.
fn drain_for_save(until: Instant) {
    let Some((outcomes, acted, settings)) = with(|a| (a.launched.drain(), a.acted.drain(), a.settings_link.take())) else { return };
    let mut events: Vec<Event> = outcomes.into_iter().map(|(ticket, outcome)| Event::LaunchFinished { ticket, outcome }).collect();
    events.extend(acted.into_iter().map(|(ticket, outcome)| Event::ActionFinished { ticket, outcome }));
    if let Some(mut s) = settings {
        // A hotkey equal to the history's keeps the earlier one, as when the settings are applied (02's REQ-249).
        if with(|a| a.hotkeys.set_launcher(s.hotkey).is_err()).unwrap_or(false) {
            s.hotkey = with(|a| a.hotkeys.launcher()).unwrap_or(s.hotkey);
        }
        events.push(Event::SettingsChanged(s));
    }
    with(|a| {
        let now = a.start.elapsed().as_millis() as u64;
        let (saves, stopped) = drain_effects(&mut a.session, now, events, || Instant::now() >= until);
        if stopped {
            log("the Windows session ends; outcomes left unapplied at the deadline");
        }
        for e in saves {
            match e {
                Effect::SaveSettings => a.store.save_settings(a.session.settings()),
                Effect::SaveUserData => a.store.save_user_data(a.session.user()),
                _ => {}
            }
        }
    });
}

/// What the end-of-session drain does with `events`: each goes to `session` in turn, `past` is asked before each,
/// and once it says the deadline has passed the rest are left. Settings equal to the session's are not handed on.
/// Of the effects, only `SaveSettings` and `SaveUserData` are kept, each once; nothing else, a paint among them, is
/// applied. Returns the saves and whether the deadline stopped the drain. A panic in the session costs its event only.
fn drain_effects(session: &mut Session, now: u64, events: Vec<Event>, mut past: impl FnMut() -> bool) -> (Vec<Effect>, bool) {
    let mut saves = Vec::new();
    for event in events {
        if past() {
            return (saves, true);
        }
        if matches!(&event, Event::SettingsChanged(s) if s == session.settings()) {
            continue;
        }
        for e in guarded("session event", || session.handle(now, event)).unwrap_or_default() {
            if matches!(e, Effect::SaveSettings | Effect::SaveUserData) && !saves.contains(&e) {
                saves.push(e);
            }
        }
    }
    (saves, false)
}

/// An action's outcome. A failed one opened nothing, so the window in front at its summon gets the focus back
/// (REQ-306) when [`gives_focus_back`] says so. The log has the ticket and the outcome only: an address, a search
/// text or a path is the user's.
fn action_finished(ticket: u64, outcome: ActionOutcome) {
    log(&format!("action {ticket}: {outcome:?}"));
    let found = with(|a| a.running.remove(&ticket).map(|s| (s, a.showings, a.surface.shown().is_none()))).flatten();
    if let (ActionOutcome::Failed(_), Some((s, showings, hidden))) = (outcome, found) {
        // SAFETY: a plain query on a window handle.
        let exists = unsafe { IsWindow(Some(s.window)).as_bool() };
        if gives_focus_back(s.showings, showings, hidden, exists) {
            // SAFETY: handing the foreground to a window that exists.
            let back = unsafe { SetForegroundWindow(s.window).as_bool() };
            trace(|| format!("action {ticket} failed: {} given the foreground {back}", describe(s.window)));
        }
    }
    dispatch(Event::ActionFinished { ticket, outcome });
}

/// Whether a failed action gives the focus back to the window in front at its summon (amendment 4): only when the
/// surface has not been shown since the action started (`started` against `now`, counted by [`is_showing`]), it is
/// hidden, and the window still exists. Any showing since, of the launcher or the history, means the user has moved
/// on.
fn gives_focus_back(started: u64, now: u64, hidden: bool, window_exists: bool) -> bool {
    started == now && hidden && window_exists
}

/// Whether a surface event is a showing; each one cancels the focus restore of the actions started before it.
fn is_showing(event: &surface::Event<HWND>) -> bool {
    matches!(event, surface::Event::Shown { .. })
}

/// 03's settings, from the link or `actions.json`, applied without a restart (spec 2.8).
fn apply_action_settings(s: ActionSettings) {
    // The tap follows the bring-in time at once: off drops what it keeps, a shorter time drops what is now too old.
    with(|a| a.tap.want(s.bring_in.limit()));
    if with(|a| *a.session.action_settings() != s).unwrap_or(false) {
        dispatch(Event::ActionSettingsChanged(s));
    }
}

/// New settings, from the link or the settings file, applied without a restart (REQ-60). A hotkey equal to the
/// history's is refused with a notice and the earlier one stays (02's REQ-249).
fn apply_settings(mut s: ft_launcher_core::settings::Settings) {
    let Some((before, refused)) = with(|a| (a.hotkeys.history_registered(), a.hotkeys.set_launcher(s.hotkey).err())) else { return };
    if let Some(e) = refused {
        s.hotkey = with(|a| a.hotkeys.launcher()).unwrap_or(s.hotkey);
        show_notice(&equal_hotkeys_text(e, false));
    }
    let changed = with(|a| *a.session.settings() != s).unwrap_or(false);
    if changed {
        dispatch(Event::SettingsChanged(s.clone()));
    }
    // The history follows the launcher's 呼出位置 (REQ-257).
    let history = with(|a| {
        let mut h = *a.history.session.settings();
        h.position = s.summon_position;
        (h != *a.history.session.settings()).then_some(h)
    })
    .flatten();
    if let Some(h) = history {
        history_dispatch(clip::Event::SettingsChanged(h));
    }
    if with(|a| a.hotkeys.history_registered()).flatten() != before {
        register_history_hotkey();
    }
}

/// Destroys what a partial setup created, unless disarmed.
struct SetupGuard {
    instance: HINSTANCE,
    classes: Vec<HSTRING>,
    windows: Vec<HWND>,
    armed: bool,
}

impl Drop for SetupGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // SAFETY: destroying windows and unregistering classes this setup made, in reverse order.
        unsafe {
            for w in self.windows.iter().rev() {
                let _ = DestroyWindow(*w);
            }
            for c in &self.classes {
                let _ = UnregisterClassW(c, Some(self.instance));
            }
        }
    }
}

fn create_windows() -> Option<Handles> {
    // SAFETY: class registration and window creation for this thread; strings outlive the calls; a failure
    // part way is undone by the guard.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let mut guard = SetupGuard { instance, classes: Vec::new(), windows: Vec::new(), armed: true };
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let class = HSTRING::from(instance::CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            // Double clicks for the history's rows (REQ-276); the launcher still acts on each button release.
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: cursor,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return None;
        }
        guard.classes.push(class.clone());
        let notice_class = HSTRING::from(NOTICE_CLASS);
        let nc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(notice_proc),
            hInstance: instance,
            hCursor: cursor,
            lpszClassName: PCWSTR(notice_class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&nc) == 0 {
            return None;
        }
        guard.classes.push(notice_class.clone());
        // A tool window has no taskbar button and no Alt+Tab entry (REQ-09). It is created without its name;
        // `run` names it once the hotkey is registered, so nothing finds it before it can be summoned.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            &class,
            w!(""),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            640,
            56,
            None,
            None,
            Some(instance),
            None,
        )
        .ok()?;
        guard.windows.push(hwnd);
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            16,
            12,
            608,
            32,
            Some(hwnd),
            None,
            Some(instance),
            None,
        )
        .ok()?;
        let notice = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            &notice_class,
            w!("FinalTools"),
            WS_POPUP | WS_BORDER,
            0,
            0,
            100,
            40,
            None,
            None,
            Some(instance),
            None,
        )
        .ok()?;
        guard.windows.push(notice);
        guard.armed = false;
        Some(Handles { hwnd, edit, notice })
    }
}

/// Paths of the user items, for the existence check the indexer makes (REQ-32).
fn user_item_paths() -> Vec<(EntryKey, String)> {
    with(|a| a.session.user().user_items.iter().map(|u| (EntryKey::for_user_item(&u.path), u.path.clone())).collect())
        .unwrap_or_default()
}

/// One event through the session, then its effects, in order. A panic while the session handles the event,
/// or while an effect is applied, is caught and logged.
fn dispatch(event: Event) {
    let effects = with(|a| {
        let now = a.start.elapsed().as_millis() as u64;
        guarded("session event", || a.session.handle(now, event))
    })
    .flatten()
    .unwrap_or_default();
    for e in effects {
        if guarded("effect", || apply(e)).is_none() {
            break;
        }
    }
    sync_chip();
    show_step();
    write_test_state();
}

/// Lays the input box out again when the chip changed: added, removed or relabelled.
fn sync_chip() {
    let changed = with(|a| a.surface.shown() != Some(Mode::History) && a.chip_laid != chip_label(a)).unwrap_or(false);
    if changed {
        let h = handles();
        let mut rc = RECT::default();
        // SAFETY: plain queries and invalidation on our window.
        unsafe {
            let _ = GetWindowRect(h.hwnd, &mut rc);
            layout_edit(rc.right - rc.left, GetDpiForWindow(h.hwnd));
            let _ = InvalidateRect(Some(h.hwnd), None, false);
        }
    }
}

/// The chip's label for what is attached.
fn chip_label(a: &App) -> Option<String> {
    a.session.attachment().map(chip::label)
}

/// A confirm step that opened and has not been reported shown is painted now, before any more input is taken. The
/// paint reports it ([`report_shown`]) only when its frame was drawn and composed; until then it is painted again
/// every [`STEP_PAINT_MS`], and a step never drawn can never be chosen (03's REQ-311).
fn show_step() {
    let Some(step) = with(|a| a.session.confirm_unshown().filter(|s| a.reported_step != Some(*s))).flatten() else { return };
    let hwnd = handles().hwnd;
    // SAFETY: painting our own window synchronously.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd);
    }
    if with(|a| a.reported_step).flatten() != Some(step) {
        // SAFETY: a timer on our own window.
        unsafe {
            SetTimer(Some(hwnd), STEP_PAINT_TIMER, STEP_PAINT_MS, None);
        }
    }
}

/// Which step a frame reports shown: the unshown step it drew, once the whole frame was drawn and composed on the
/// screen, and only once.
fn step_to_report(drew: Option<u64>, frame_drawn: bool, composed: bool, reported: Option<u64>) -> Option<u64> {
    drew.filter(|s| frame_drawn && composed && reported != Some(*s))
}

/// Which front rows a frame reports shown: the unmarked ones it drew, once the whole frame was drawn and composed on
/// the screen, each `(generation, rows)` pair once.
fn front_to_report(drew: Option<(u64, u8)>, frame_drawn: bool, composed: bool, reported: Option<(u64, u8)>) -> Option<(u64, u8)> {
    drew.filter(|f| frame_drawn && composed && reported != Some(*f))
}

/// What one paint did: the unshown step it drew, the front rows not yet marked on the lines it drew wholly, and
/// whether the frame succeeded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Painted {
    step: Option<u64>,
    front: Option<(u64, u8)>,
    drawn: bool,
}

/// After a paint. Each report is posted, so it is taken before input already queued, and its message time is the
/// shown moment: input made before it was made against the old results. A post that fails is tried again by the
/// next paint.
fn report_shown(hwnd: HWND, painted: Painted) {
    if !painted.drawn || (painted.step.is_none() && painted.front.is_none()) {
        return;
    }
    // SAFETY: waiting for the compositor to put the frame on the screen.
    let composed = unsafe { DwmFlush() }.is_ok();
    if let Some(step) = step_to_report(painted.step, painted.drawn, composed, with(|a| a.reported_step).flatten()) {
        // SAFETY: posting to our own window.
        if unsafe { PostMessageW(Some(hwnd), WM_STEP_SHOWN, WPARAM(step as usize), LPARAM(0)) }.is_ok() {
            with(|a| a.reported_step = Some(step));
        } else {
            log("confirm step drawn; its shown message could not be posted");
        }
    }
    if let Some((generation, rows)) = front_to_report(painted.front, painted.drawn, composed, with(|a| a.reported_front).flatten()) {
        // SAFETY: posting to our own window.
        if unsafe { PostMessageW(Some(hwnd), WM_FRONT_SHOWN, WPARAM(generation as usize), LPARAM(rows as isize)) }.is_ok() {
            with(|a| a.reported_front = Some((generation, rows)));
        } else {
            log("front rows drawn; their shown message could not be posted");
        }
    }
}

/// The window in front for this showing (03's 1.2, 02's original-window rule): from hidden or from the history, the
/// window the focus goes back to; in a summon while the launcher shows, the foreground window when it is another
/// program's, else none.
fn front_of(was: Option<Mode>, fg: Foreground<HWND>, origin: Option<HWND>) -> Option<HWND> {
    match (was, fg) {
        (Some(Mode::Launcher), Foreground::Other(w)) => Some(w),
        (Some(Mode::Launcher), _) => None,
        _ => origin,
    }
}

/// The window in front at this summon: any other window is known at once; a File Explorer window's folder is read
/// on a helper thread, one read at a time ([`Reads`]).
fn front_at_summon(w: HWND) {
    let key = match classify(w) {
        Classified::Other(window) => {
            dispatch(Event::Front(Some(window)));
            return;
        }
        Classified::FileManager { key, .. } => key,
    };
    let Some(decided) = with(|a| {
        let finished = a.front_answer.lock().ok().and_then(|mut s| s.take());
        a.reads.summon(a.showings, key, Instant::now(), finished.as_ref())
    }) else {
        return;
    };
    match decided {
        OnSummon::Start => start_read(key),
        OnSummon::Wait => {}
        OnSummon::NoAnswer => dispatch(Event::Front(Some(file_manager(Err(Unread::NoAnswer))))),
    }
}

fn file_manager(folder: Result<String, Unread>) -> FrontWindow {
    FrontWindow { program: "explorer.exe".into(), kind: WindowKind::FileManager { folder } }
}

/// Starts the read of window `key`'s folder and the timer for its deadline. A read that cannot be started ends at
/// once as not answering.
fn start_read(key: crate::front::Key) {
    let hwnd = handles().hwnd;
    let Some((answer, Some(read))) = with(|a| (a.front_answer.clone(), a.reads.read_id())) else { return };
    let window = hwnd.0 as isize;
    let slot = answer.clone();
    let spawned = std::thread::Builder::new().name("front-read".into()).spawn(move || {
        let (h, pid, tid) = key;
        let folder = guarded("front read", || ft_actions_win::folder_of(h, pid, tid)).unwrap_or(Err(Unread::NoPath));
        if !crate::front::leave(&slot, read, folder, Instant::now(), || post_to(window, WM_FRONT_READ)) {
            log("front read: its message could not be posted; the answer is dropped");
        }
    });
    if spawned.is_err() {
        if let Ok(mut s) = answer.lock() {
            *s = Some(crate::front::Done { read, folder: Some(Err(Unread::NoAnswer)), at: Instant::now() });
        }
        front_read();
        return;
    }
    arm_read_timer();
}

/// The timer of the running read, armed while one runs: at its deadline, then every [`crate::front::LOOK_EVERY`], so a
/// read that ended without its message is noticed and a showing waiting behind it starts its own.
fn arm_read_timer() {
    let hwnd = handles().hwnd;
    let now = Instant::now();
    let left = with(|a| a.reads.next_look(now)).flatten().map(|d| d.saturating_duration_since(now));
    // SAFETY: a timer on our own window.
    unsafe {
        match left {
            Some(left) => {
                SetTimer(Some(hwnd), FRONT_READ_TIMER, (left.as_millis() as u32).max(1), None);
            }
            None => {
                let _ = KillTimer(Some(hwnd), FRONT_READ_TIMER);
            }
        }
    }
}

/// A read ended: its answer goes to its showing when that showing still shows and has none, and the showing waiting
/// for it starts its own read. With no finished read left (its answer was taken at a summon or a deadline), a late
/// message does nothing.
fn front_read() {
    let Some((done, ended)) = with(|a| {
        let done = a.front_answer.lock().ok().and_then(|mut s| s.take())?;
        let shown = a.surface.shown() == Some(Mode::Launcher) && a.session.visible();
        let ended = a.reads.ended(&done, a.showings, shown, Instant::now());
        Some((done, ended))
    })
    .flatten() else {
        return;
    };
    match (ended.give, done.folder) {
        (Give::Folder, Some(folder)) => dispatch(Event::Front(Some(file_manager(folder)))),
        (Give::Folder | Give::NoAnswer, _) => dispatch(Event::Front(Some(file_manager(Err(Unread::NoAnswer))))),
        (Give::Nothing, _) => {}
    }
    match ended.next {
        Some(key) => start_read(key),
        None => arm_read_timer(),
    }
}

/// The running read's timer: at its deadline its showing is told File Explorer did not answer, unless the read
/// finished and its message is still queued or lost; then it ends now, judged by the time it finished. A read that
/// took its finish time in time but had not published it yet is answered no answer here: it fails safe.
fn front_read_late() {
    if with(|a| a.front_answer.lock().is_ok_and(|s| s.is_some())).unwrap_or(false) {
        front_read();
        return;
    }
    let late = with(|a| {
        let shown = a.surface.shown() == Some(Mode::Launcher) && a.session.visible();
        a.reads.timeout(a.showings, shown, Instant::now())
    })
    .flatten();
    if late.is_some() {
        dispatch(Event::Front(Some(file_manager(Err(Unread::NoAnswer)))));
    }
    arm_read_timer();
}

/// One event through the surface, then its effects, in order. `at` is where a summon it hands to a session
/// places the window; only `Hotkey` and `Summon` hand one on.
fn surface_step(event: surface::Event<HWND>, at: Option<PlaceInput>) {
    let effects = with(|a| {
        if is_showing(&event) {
            a.showings += 1;
            SHOWINGS.store(a.showings, std::sync::atomic::Ordering::SeqCst);
        }
        a.surface.handle(event)
    })
    .unwrap_or_default();
    for e in effects {
        apply_surface(e, at);
    }
}

fn apply_surface(effect: surface::Effect<HWND>, at: Option<PlaceInput>) {
    match effect {
        surface::Effect::Deliver { mode: Mode::Launcher, input } => {
            let event = match (input, at) {
                (Input::Hotkey { focused }, Some(at)) => Event::Hotkey { focused, at },
                // A second start summons at `at` whatever the window shows, which is what `Summon` asks.
                (Input::Summon, Some(at)) => Event::SecondInstance { at },
                // The session hides without giving the focus back.
                (Input::Replaced, _) => Event::Deactivated,
                (_, None) => {
                    log("surface: a summon without a place; nothing summoned");
                    return;
                }
            };
            bring_in_then(event);
        }
        surface::Effect::Deliver { mode: Mode::History, input } => {
            let hidden = !with(|a| a.history.session.visible()).unwrap_or(false);
            let event = match (input, at) {
                (Input::Hotkey { focused }, Some(at)) => clip::Event::Hotkey { focused, at },
                // The other half of a switch (REQ-255): the history is hidden, so its hotkey summons it.
                (Input::Summon, Some(at)) => clip::Event::Hotkey { focused: false, at },
                (Input::Replaced, _) => clip::Event::Replaced,
                (_, None) => {
                    log("surface: a summon without a place; nothing summoned");
                    return;
                }
            };
            if hidden && !matches!(event, clip::Event::Replaced) {
                // A summon: what the clipboard holds now is collected first (plan 1.4), then the list is read.
                if let Some(e) = with(|a| a.history.engine.clone()).flatten() {
                    e.catch_up();
                }
                if let Some(items) = with(|a| a.history.load()) {
                    history_dispatch(clip::Event::HistoryChanged(items));
                }
            }
            history_dispatch(event);
        }
        surface::Effect::Refused { .. } => log("hotkey: the summon gate refused"),
        surface::Effect::Hide(how) => hide_window(how),
    }
}

/// 03's REQ-325: for a summon that may bring the last copy in, the copy is taken from the tap and handed to the
/// session right before the summon. The summon's moment is the time of the message being handled (`WM_HOTKEY` or
/// `WM_SECOND_INSTANCE`, both posted), on the clock the copy's update message carries.
fn bring_in_then(event: Event) {
    let summons = matches!(event, Event::Hotkey { .. } | Event::SecondInstance { .. });
    let tap = with(|a| (summons && a.session.may_bring_in()).then(|| a.tap.clone())).flatten();
    // SAFETY: a plain query about the message this thread is handling.
    let summon = unsafe { GetMessageTime() } as u32;
    if let Some(offered) = tap.and_then(|t| t.take(summon)) {
        let content = match offered.content {
            Brought::Text(t) => Attachment::text(t),
            Brought::Files(p) => Attachment::Files(p),
        };
        #[cfg(feature = "desktop-tests")]
        with(|a| a.brought_age = Some(offered.age_ms));
        dispatch(Event::LastCopy(Copied { age_ms: offered.age_ms, content }));
    }
    dispatch(event);
}

/// A paste key with files on the clipboard (03's REQ-328): the request for the clipboard number seen now. When no
/// reader is out, one starts and reads through 02's stages ② to ④; its answer comes back as `WM_PASTED`. A reader
/// already out serves this request, under the settings in force at this key, when its read ends. The window never
/// waits.
fn start_paste() {
    let number = tap::clipboard_number();
    let Some((slot, settings)) = with(|a| (a.paste.clone(), a.clip)) else { return };
    let Some(first) = slot.want(number, settings) else { return };
    let hwnd = handles().hwnd.0 as isize;
    let reader = slot.clone();
    let spawned = std::thread::Builder::new().name("paste".into()).spawn(move || {
        if reader.serve(first, tap::read_files_for_paste) && !post_to(hwnd, WM_PASTED) {
            log("paste: answer kept; its message could not be posted");
        }
    });
    if spawned.is_err() {
        slot.abandon();
        log("paste: the reader could not be started");
    }
}

fn post_to(hwnd: isize, msg: u32) -> bool {
    // SAFETY: posting to a window of this process.
    unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0)) }.is_ok()
}

/// The paste reader's answer: it attaches only while the launcher shows; taking it ends the request either way.
/// Nothing of the paths is logged.
fn pasted() {
    let files = with(|a| {
        let shows = a.surface.shown() == Some(Mode::Launcher) && a.session.visible();
        a.paste.take().filter(|_| shows)
    })
    .flatten();
    if let Some(paths) = files {
        #[cfg(feature = "desktop-tests")]
        with(|a| a.brought_age = None);
        dispatch(Event::Pasted(PastedPaths(paths)));
    }
}

/// Hands the foreground on as the surface says, then hides the window.
fn hide_window(how: surface::Hide<HWND>) {
    let h = handles();
    // SAFETY: handing the foreground on and hiding our own window; no borrow is held.
    unsafe {
        match how {
            surface::Hide::Restore(origin) => {
                let back = origin.is_some_and(|w| IsWindow(Some(w)).as_bool() && SetForegroundWindow(w).as_bool());
                trace(|| format!("hide: previous window {} given the foreground {back}", describe(origin.unwrap_or_default())));
            }
            surface::Hide::Release => {
                // The entry about to be opened may take the foreground (REQ-77).
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                trace(|| "hide: for a launch or a click elsewhere".into());
            }
        }
        let _ = ShowWindow(h.hwnd, SW_HIDE);
    }
}

/// The foreground window now, as the surface sees it.
fn foreground() -> Foreground<HWND> {
    // SAFETY: plain query.
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() {
        Foreground::None
    } else if ours(fg) {
        Foreground::Ours(fg)
    } else {
        Foreground::Other(fg)
    }
}

fn apply(effect: Effect) {
    let h = handles();
    match effect {
        Effect::Show { placement, text } => {
            let was = with(|a| a.surface.shown()).flatten();
            let fg = foreground();
            surface_step(surface::Event::Shown { mode: Mode::Launcher, foreground: fg }, None);
            let origin = with(|a| a.surface.origin()).flatten();
            set_text(&text);
            place(placement);
            if let Some(w) = front_of(was, fg, origin) {
                front_at_summon(w);
            }
            // SAFETY: showing, activating and focusing our own window; no borrow is held.
            unsafe {
                let _ = ShowWindow(h.hwnd, SW_SHOW);
                let front = SetForegroundWindow(h.hwnd).as_bool();
                let focus = SetFocus(Some(h.edit)).is_ok();
                let n = text.encode_utf16().count();
                SendMessageW(h.edit, EM_SETSEL, Some(WPARAM(n)), Some(LPARAM(n as isize)));
                trace(|| {
                    format!(
                        "show: visible {}, foreground taken {front}, foreground now {}, focus set {focus}",
                        IsWindowVisible(h.hwnd).as_bool(),
                        describe(GetForegroundWindow())
                    )
                });
            }
            ask_icons();
            let user_items = user_item_paths();
            with(|a| {
                a.indexer.send(ToIndexer::Shown(true));
                a.indexer.send(ToIndexer::Summoned { user_items });
            });
            // SAFETY: painting our own window now, so the first frame is complete when it appears.
            unsafe {
                let _ = InvalidateRect(Some(h.hwnd), None, false);
                let _ = UpdateWindow(h.hwnd);
            }
        }
        Effect::Hide { restore_previous } => {
            with(|a| {
                // A paste key's answer that comes after the hide is dropped unread, and none waits.
                a.paste.end();
                // A showing waiting for File Explorer's folder never gets a read.
                a.reads.hide();
                a.indexer.send(ToIndexer::Shown(false));
                // The hide forgets the origin; an action run right after keeps it (REQ-306).
                a.hidden_origin = a.surface.origin();
            });
            surface_step(surface::Event::Hidden { mode: Mode::Launcher, restore: restore_previous }, None);
        }
        Effect::SetText(text) => set_text(&text),
        Effect::Redraw => {
            // Only while the launcher shows the window: the history's size is its own.
            if let Some(p) = with(|a| a.session.placement().copied().filter(|_| a.surface.shown() != Some(Mode::History))).flatten() {
                resize(p);
            }
            ask_icons();
            // SAFETY: invalidating our own window.
            unsafe {
                let _ = InvalidateRect(Some(h.hwnd), None, false);
            }
        }
        Effect::Move(p) => {
            place(p);
            // SAFETY: as above.
            unsafe {
                let _ = InvalidateRect(Some(h.hwnd), None, false);
            }
        }
        Effect::Launch { ticket, request } => {
            let hwnd = h.hwnd.0 as isize;
            let Some(mailbox) = with(|a| a.launched.clone()) else { return };
            let spawned = std::thread::Builder::new().name("launch".into()).spawn(move || {
                let _apartment = Apartment::enter();
                let outcome = guarded("launch", || launch(&request)).unwrap_or(LaunchOutcome::Failed);
                // Queued first, then announced; a lost announcement is made up by the next message.
                if !mailbox.deliver(hwnd, WM_LAUNCHED, ticket, outcome) {
                    log("launch outcome queued; its message could not be posted");
                }
            });
            if spawned.is_err() {
                dispatch(Event::LaunchFinished { ticket, outcome: LaunchOutcome::Failed });
            }
        }
        Effect::Run { ticket, action } => {
            let hwnd = h.hwnd.0 as isize;
            // One deadline from here, and the showing this run belongs to: a file action starts or hands over nothing
            // once either has passed (03's 5.4).
            let deadline = Instant::now() + RUN_WITHIN;
            let Some((mailbox, system, flusher, engine, started)) = with(|a| {
                if let Some(window) = a.hidden_origin.take() {
                    a.running.insert(ticket, Summoner { window, showings: a.showings });
                }
                (a.acted.clone(), a.system.clone(), a.store.flusher(), a.engine_slot.clone(), a.showings)
            }) else {
                return;
            };
            let seen = seen_reporter(hwnd);
            let spawned = std::thread::Builder::new().name("action".into()).spawn(move || {
                let _apartment = Apartment::enter();
                let run = ThisRun { base: &*system, engine: &engine, deadline, started, seen: &*seen };
                // Sign out, restart and shut down wait for the data on this thread; the window thread never waits.
                let outcome = run_action(&action, &run, || flusher.flush(FLUSH_WITHIN));
                // Queued first, then announced; a lost announcement is made up by the next message.
                if !mailbox.deliver(hwnd, WM_ACTED, ticket, outcome) {
                    log("action outcome queued; its message could not be posted");
                }
            });
            if spawned.is_err() {
                action_finished(ticket, ActionOutcome::Failed(Failure::Refused));
            }
        }
        Effect::ShowMenu { key, items } => {
            let labels: Vec<String> = items.iter().map(item_label).collect();
            let at = menu_point();
            let chosen = show_menu(&labels, at);
            if let Some(i) = chosen {
                dispatch(Event::MenuChosen { key, item: items[i].clone() });
            }
            after_modal();
        }
        Effect::ShowWindowMenu(items) => {
            let labels: Vec<String> = items.iter().map(|i| window_label(*i).to_string()).collect();
            let at = pointer();
            if let Some(i) = show_menu(&labels, at) {
                dispatch(Event::WindowMenuChosen(items[i]));
            }
            after_modal();
        }
        Effect::AskAlias { key, name } => {
            let (dpi, font, detach) = with(|a| (a.font_dpi, a.font, a.detach_input_method)).unwrap_or((96, HFONT::default(), false));
            if let Some(alias) = ask_alias(h.hwnd, &name, dpi, font, detach) {
                dispatch(Event::Command(Command::AddAlias { key, alias }));
            }
            after_modal();
        }
        Effect::PickPath { folder } => {
            if let Some(path) = pick_path(h.hwnd, folder) {
                dispatch(Event::Command(Command::AddUserItem { path, is_dir: folder }));
            }
            after_modal();
        }
        Effect::Tool { ticket, tool } => run_tool(ticket, tool),
        // An action's notice names its target, which the log never holds.
        Effect::Notify(n @ Notice::ActionFailed { .. }) => {
            log("notice: an action failed");
            place_notice(&notice_text(&n));
        }
        // A picked colour is read from the user's screen: the log never holds it.
        Effect::Notify(n @ Notice::ColorCopied(_)) => {
            log("notice: a colour copied");
            place_notice(&notice_text(&n));
        }
        Effect::Notify(n) => show_notice(&notice_text(&n)),
        Effect::RegisterHotkey(hk) => {
            if let Err(e) = form(hk) {
                // A stored hotkey of a form that is not a hotkey (REQ-416 ③): the old one is released, this one is
                // not registered, and the notice says so.
                // SAFETY: releasing our own hotkey on our window.
                unsafe {
                    let _ = UnregisterHotKey(Some(h.hwnd), HOTKEY_ID);
                }
                log(&format!("hotkey {} cannot be registered ({e:?}); not registered", hotkey_text(hk)));
                hold_or_show(&launcher_bad_form_text(hk));
                return;
            }
            // SAFETY: (re)registering our own hotkey on our window.
            let ok = unsafe {
                let _ = UnregisterHotKey(Some(h.hwnd), HOTKEY_ID);
                RegisterHotKey(Some(h.hwnd), HOTKEY_ID, modifiers(hk), u32::from(hk.virtual_key)).is_ok()
            };
            log(&format!("hotkey {} registered: {ok}", hotkey_text(hk)));
            dispatch(Event::HotkeyRegistered { ok });
        }
        Effect::SaveSettings => {
            with(|a| a.store.save_settings(a.session.settings()));
        }
        Effect::SaveUserData => {
            with(|a| a.store.save_user_data(a.session.user()));
        }
    }
}

/// What a direct clipboard write saw, for a test build's state file; a normal build drops it.
fn seen_reporter(hwnd: isize) -> Box<dyn Fn(ft_actions_win::Seen) + Send + Sync> {
    #[cfg(feature = "desktop-tests")]
    {
        let direct = with(|a| a.direct_seen.clone());
        Box::new(move |s: ft_actions_win::Seen| {
            use std::sync::atomic::Ordering;
            if let Some(d) = &direct {
                match s {
                    ft_actions_win::Seen::OpenFailed => {
                        d.opens_failed.fetch_add(1, Ordering::SeqCst);
                    }
                    ft_actions_win::Seen::Owner(ok) => d.owner.store(if ok { 2 } else { 1 }, Ordering::SeqCst),
                }
            }
            let _ = post_to(hwnd, WM_TEST_SEEN);
        })
    }
    #[cfg(not(feature = "desktop-tests"))]
    {
        let _ = hwnd;
        Box::new(|_| {})
    }
}

// ------------------------------------------------------------------------------------------------- tools

/// 03's tools that are windows of the launcher (REQ-334, REQ-335, REQ-337). Each opens inside the run's own message,
/// while the launcher still shows, and lets it hide only once its own window has the foreground.
fn run_tool(ticket: u64, tool: Tool) {
    let h = handles();
    let (origin, showing) = with(|a| (a.surface.origin(), a.showings)).unwrap_or((None, 0));
    match tool {
        // REQ-335: the history hotkey's switch. A refusal by the summon gate is silent (02's CW-14).
        Tool::ClipboardHistory => {
            on_hotkey(HISTORY_HOTKEY_ID);
            let shown = with(|a| a.surface.shown() == Some(Mode::History)).unwrap_or(false);
            action_finished(ticket, if shown { ActionOutcome::Done } else { ActionOutcome::Cancelled });
        }
        // REQ-334: the facts are read before anything shows; the start's answer completes the ticket.
        Tool::WindowInfo => {
            let look = with(info_look).flatten();
            let started = match (info::read(origin), look) {
                (Err(f), _) => Started::Failed(f),
                (Ok(_), None) => Started::Failed(Failure::Refused),
                (Ok(facts), Some(look)) => info::start(&facts, origin, h.hwnd, look, || tool_opened(showing, false)),
            };
            log(&format!("window info: {started:?}"));
            match started {
                Started::Up => action_finished(ticket, ActionOutcome::Done),
                other => tool_not_started(ticket, other),
            }
        }
        // REQ-337: once up, the pick owns its ticket until it ends.
        Tool::ColorPicker => {
            // SAFETY: plain queries: the time of the run's own input, and the system's double-click time.
            let guard_until = unsafe { (GetMessageTime() as u32).wrapping_add(GetDoubleClickTime()) };
            let started = picker::start(ticket, origin, h.hwnd, guard_until, picker_done, || tool_opened(showing, true));
            log(&format!("picker: {started:?}"));
            if started != Started::Up {
                tool_not_started(ticket, started);
            }
        }
    }
}

/// Where window info goes: on the launcher's place, at its width, in its palette.
fn info_look(a: &mut App) -> Option<info::Look> {
    let p = a.session.placement()?;
    Some(info::Look { palette: a.palette, dpi: p.dpi.0, x: p.x, y: p.y, width: p.width, bottom: p.y + p.max_height })
}

/// A tool's window has the foreground and the focus: the launcher hides without handing the foreground on, unless
/// a new showing began since the run (it cannot, inside the run's message; the check says so). For the pick, a
/// notice showing now ends first, as its own timeout ends it.
fn tool_opened(showing: u64, end_notice: bool) {
    if with(|a| a.showings == showing) != Some(true) {
        return;
    }
    let notice = handles().notice;
    // SAFETY: a plain query on our own window.
    if end_notice && unsafe { IsWindowVisible(notice).as_bool() } {
        hide_notice(notice);
    }
    dispatch(Event::ToolOpened { hand_back: false });
}

/// A tool that did not open: a failure hands the foreground back with the launcher's hide, if it still shows, and
/// gives its notice; a user who went elsewhere keeps the foreground where they put it, and nothing is said.
fn tool_not_started(ticket: u64, started: Started) {
    match started {
        Started::Up => {}
        Started::Failed(f) => {
            dispatch(Event::ToolOpened { hand_back: true });
            action_finished(ticket, ActionOutcome::Failed(f));
        }
        Started::WentElsewhere => {
            dispatch(Event::ToolOpened { hand_back: false });
            action_finished(ticket, ActionOutcome::Cancelled);
        }
    }
}

/// How a pick ended, from its window procedure. A picked colour is copied on an action thread; every cancel
/// completes the ticket through the mailbox; exit completes nothing.
fn picker_done(ticket: u64, origin: Option<HWND>, why: picker::Why) {
    match why {
        picker::Why::Picked(c) => copy_colour(ticket, origin, c),
        picker::Why::Exit => {}
        _ => {
            let hwnd = handles().hwnd.0 as isize;
            if let Some(mailbox) = with(|a| a.acted.clone()) {
                if !mailbox.deliver(hwnd, WM_ACTED, ticket, ActionOutcome::Cancelled) {
                    log("pick outcome queued; its message could not be posted");
                }
            }
        }
    }
}

/// The picked colour onto the clipboard, as copy path writes (03's REQ-331, SAFE-305): one deadline from the pick,
/// in the showing it ended in. A failure gives the foreground to the window in front at summon when nothing was
/// shown since, as for every failed action.
fn copy_colour(ticket: u64, origin: Option<HWND>, c: Rgb) {
    let hwnd = handles().hwnd.0 as isize;
    let deadline = Instant::now() + RUN_WITHIN;
    let Some((mailbox, system, engine, started)) = with(|a| {
        if let Some(window) = origin {
            a.running.insert(ticket, Summoner { window, showings: a.showings });
        }
        (a.acted.clone(), a.system.clone(), a.engine_slot.clone(), a.showings)
    }) else {
        return;
    };
    let seen = seen_reporter(hwnd);
    let spawned = std::thread::Builder::new().name("action".into()).spawn(move || {
        let _apartment = Apartment::enter();
        let run = ThisRun { base: &*system, engine: &engine, deadline, started, seen: &*seen };
        let outcome = match guarded("colour copy", || run.copy_text(&c.hex())).unwrap_or(ActionOutcome::Failed(Failure::Refused)) {
            ActionOutcome::Done => ActionOutcome::Picked(c),
            other => other,
        };
        if !mailbox.deliver(hwnd, WM_ACTED, ticket, outcome) {
            log("pick outcome queued; its message could not be posted");
        }
    });
    if spawned.is_err() {
        action_finished(ticket, ActionOutcome::Failed(Failure::Refused));
    }
}

// ------------------------------------------------------------------------------------------------ history

/// Test builds only: every monitor's work area cut to this size (CM-05).
#[cfg(feature = "desktop-tests")]
static WORK_AREA: std::sync::OnceLock<(i32, i32)> = std::sync::OnceLock::new();

/// The monitors now; in test builds with their work areas cut when the tests ask for it.
fn enumerate_monitors() -> Monitors {
    #[cfg_attr(not(feature = "desktop-tests"), allow(unused_mut))]
    let mut m = monitors::enumerate();
    #[cfg(feature = "desktop-tests")]
    if let Some((w, h)) = WORK_AREA.get() {
        for i in &mut m.infos {
            i.work.right = i.work.right.min(i.work.left + w);
            i.work.bottom = i.work.bottom.min(i.work.top + h);
        }
    }
    m
}

/// The history window's settings: its own hotkey and take, and the launcher's 呼出位置 (REQ-257).
fn history_settings(launcher: &ft_launcher_core::settings::Settings, clip: &ClipSettings) -> clip::Settings {
    clip::Settings { take: clip.default_take, position: launcher.summon_position, hotkey: clip.hotkey }
}

/// The history's session. Its gate always allows: the surface asks the program's gate for every press (WIN-204).
fn history_session(
    launcher: &ft_launcher_core::settings::Settings,
    clip: &ClipSettings,
    monitors: &Monitors,
    remembered: Option<PointPx>,
) -> clip::Session {
    clip::Session::new(history_settings(launcher, clip), monitors.infos.clone(), remembered, Box::new(AllowAll))
}

/// The clipboard history's engine while it starts: the store is opened and the clipboard thread started on a
/// thread of their own, so neither the launcher's start nor a summon right after it waits for them.
struct EngineStart {
    thread: std::thread::JoinHandle<()>,
    answer: Receiver<Result<Arc<Engine>, String>>,
    /// The settings it was started with.
    settings: ClipSettings,
    /// Its answer has arrived.
    ready: bool,
}

/// Starts the clipboard history's engine and clipboard threads (plan 1.1) on a thread of their own; the window is
/// told when they are ready. Copy path's slot learns the outcome before the window can attach the engine.
fn start_engine(data_dir: &std::path::Path, settings: ClipSettings, hwnd: HWND) {
    let Some(slot) = with(|a| a.engine_slot.clone()) else { return };
    // Test builds only: the engine never starts, as when its start thread cannot be made (K-18's direct write).
    #[cfg(feature = "desktop-tests")]
    if std::env::var_os("FT_TEST_ENGINE_FAIL").is_some() {
        slot.publish(Slot::Failed);
        log("clipboard history: the engine could not be started (test switch); the history stays empty");
        return;
    }
    let started = slot.clone();
    let dir = data_dir.to_path_buf();
    let window = hwnd.0 as isize;
    let (tx, answer) = std::sync::mpsc::channel();
    #[cfg(feature = "desktop-tests")]
    let fault = with(|a| a.write_fault.clone());
    // 03's tap: the clipboard thread hands it each copy it reads, with recording on or off (03's REQ-327).
    let tap = with(|a| a.tap.clone());
    let thread = std::thread::Builder::new().name("clip-start".into()).spawn(move || {
        #[cfg_attr(not(feature = "desktop-tests"), allow(unused_mut))]
        let mut options = EngineOptions { settings, tap, ..EngineOptions::default() };
        #[cfg(feature = "desktop-tests")]
        {
            options.io.write_fault = fault;
        }
        let answer = Engine::start(&dir, options).map(Arc::new);
        started.publish(match &answer {
            Ok(e) => Slot::Ready(e.clone()),
            Err(_) => Slot::Failed,
        });
        let _ = tx.send(answer);
        // SAFETY: posting a message with no pointers in it; a window that is gone makes the call fail.
        unsafe {
            let _ = PostMessageW(Some(HWND(window as *mut _)), WM_ENGINE_STARTED, WPARAM(0), LPARAM(0));
        }
    });
    match thread {
        Ok(thread) => {
            with(|a| a.engine_start = Some(EngineStart { thread, answer, settings, ready: false }));
        }
        Err(e) => {
            slot.publish(Slot::Failed);
            log(&format!("clipboard history: the engine could not be started ({e}); the history stays empty"));
        }
    }
}

/// Takes the started engine into the history mode: when its answer has arrived and the history is not shown (a
/// shown history takes it at its next hide).
fn attach_engine() {
    if history_shown() {
        return;
    }
    let Some(start) = with(|a| if a.engine_start.as_ref().is_some_and(|s| s.ready) { a.engine_start.take() } else { None }).flatten() else {
        return;
    };
    let _ = start.thread.join();
    let engine = match start.answer.try_recv() {
        Ok(Ok(e)) => e,
        Ok(Err(e)) => {
            log(&format!("clipboard history: the engine could not start ({e}); the history stays empty"));
            return;
        }
        Err(_) => {
            log("clipboard history: the engine's start gave no answer; the history stays empty");
            return;
        }
    };
    let Some(now) = with(|a| a.clip) else { return };
    if now != start.settings {
        if let Err(r) = engine.set_settings(now) {
            log(&format!("clipboard settings not applied: {r:?}"));
        }
    }
    engine.notify(handles().hwnd.0 as isize, WM_HISTORY_CHANGED);
    let remembered = engine.remembered();
    let ops = Ops::start(engine.clone(), (handles().hwnd.0 as isize, WM_HISTORY_OPS));
    if ops.is_none() {
        log("clipboard history: the command thread could not be started; takes and changes are refused");
    }
    with(|a| {
        a.history.session = history_session(a.session.settings(), &a.clip, &a.monitors, remembered);
        a.history.engine = Some(engine);
        a.ops = ops;
    });
}

/// Both hotkeys, registered at start in this one place (REQ-05, REQ-249). Equal ones: the launcher keeps its
/// hotkey and the history's is not registered (the code owner's ruling of 2026-12-06).
fn register_hotkeys() {
    let Some(launcher) = with(|a| a.hotkeys.launcher()) else { return };
    apply(Effect::RegisterHotkey(launcher));
    register_history_hotkey();
}

/// (Re)registers the history hotkey as the two hotkeys now allow.
fn register_history_hotkey() {
    let h = handles();
    let Some((wanted, history)) = with(|a| (a.hotkeys.history_registered(), a.hotkeys.history())) else { return };
    // SAFETY: (re)registering our own hotkey on our window.
    unsafe {
        let _ = UnregisterHotKey(Some(h.hwnd), HISTORY_HOTKEY_ID);
    }
    match wanted {
        Some(hk) if form(hk).is_err() => {
            let e = form(hk).err();
            log(&format!("history hotkey {} cannot be registered ({e:?}); not registered", hotkey_text(hk)));
            hold_or_show(&history_bad_form_text(hk));
        }
        Some(hk) => {
            // SAFETY: as above.
            let ok = unsafe { RegisterHotKey(Some(h.hwnd), HISTORY_HOTKEY_ID, modifiers(hk), u32::from(hk.virtual_key)) }.is_ok();
            log(&format!("history hotkey {} registered: {ok}", hotkey_text(hk)));
            history_dispatch(clip::Event::HotkeyRegistered { ok });
        }
        None => {
            log(&format!("history hotkey {} equals the launcher's; not registered", hotkey_text(history)));
            show_notice(&format!(
                "FinalTools：剪贴板历史的快捷键 {} 与输入窗的呼出快捷键相同，暂时无法用它呼出剪贴板历史。请在设置中把它换成另一个快捷键。",
                hotkey_text(history)
            ));
        }
    }
}

/// A stored launcher hotkey of a form that is not a hotkey (REQ-416 ③).
fn launcher_bad_form_text(hk: Hotkey) -> String {
    format!(
        "FinalTools：保存的呼出快捷键 {} 不是可用的组合，没有启用。请在设置中更换快捷键；在此之前，再次启动 FinalTools 即可呼出输入窗。",
        hotkey_text(hk)
    )
}

/// A stored history hotkey of a form that is not a hotkey (REQ-416 ③).
fn history_bad_form_text(hk: Hotkey) -> String {
    format!("FinalTools：保存的剪贴板历史快捷键 {} 不是可用的组合，没有启用。请在设置中更换剪贴板历史的快捷键。", hotkey_text(hk))
}

fn equal_hotkeys_text(EqualHotkeys(hk): EqualHotkeys, of_history: bool) -> String {
    let (mine, other) = if of_history { ("剪贴板历史", "输入窗的呼出") } else { ("输入窗的呼出", "剪贴板历史") };
    format!("FinalTools：快捷键 {} 已用作{other}快捷键，{mine}快捷键的这次更改没有生效，仍使用原来的快捷键。", hotkey_text(hk))
}

/// New clipboard history settings, from the link or `clipboard.json`, applied without a restart (REQ-297). A
/// history hotkey equal to the launcher's is refused with a notice and the earlier one stays (REQ-249).
fn apply_clip_settings(mut s: ClipSettings) {
    let Some((before, refused)) = with(|a| {
        let before = a.hotkeys.history_registered();
        let refused = a.hotkeys.set_history(s.hotkey).err();
        (before, refused)
    }) else {
        return;
    };
    if let Some(e) = refused {
        s.hotkey = with(|a| a.hotkeys.history()).unwrap_or(s.hotkey);
        show_notice(&equal_hotkeys_text(e, true));
    }
    with(|a| a.clip = s);
    let engine = with(|a| a.history.engine.clone()).flatten();
    if let Some(engine) = engine {
        if let Err(r) = engine.set_settings(s) {
            log(&format!("clipboard settings not applied: {r:?}"));
        }
    }
    let Some(settings) = with(|a| history_settings(a.session.settings(), &s)) else { return };
    history_dispatch(clip::Event::SettingsChanged(settings));
    if with(|a| a.hotkeys.history_registered()).flatten() != before {
        register_history_hotkey();
    }
}

/// One event through the history's session, then its effects, in order; then the preview follows the highlight.
fn history_dispatch(event: clip::Event) {
    let effects = with(|a| guarded("history event", || a.history.session.handle(event))).flatten().unwrap_or_default();
    for e in effects {
        if guarded("history effect", || apply_history(e)).is_none() {
            break;
        }
    }
    follow_highlight();
    write_test_state();
}

/// The preview pane's size in pixels at the history's layout, when it has one.
fn preview_pane(l: &HistoryLayout) -> Option<(u32, u32)> {
    let p = l.preview?;
    let pad = l.dpi.px(ft_clip_core::session::layout::PREVIEW_PAD_DIP);
    let info = l.dpi.px(crate::render::PREVIEW_INFO as u32);
    Some(((p.width() - 2 * pad).max(1) as u32, (p.height() - info - pad).max(1) as u32))
}

/// Asks the worker for the preview of the highlighted item when it changed (REQ-250, REQ-263).
fn follow_highlight() {
    with(|a| {
        if !a.history.session.visible() {
            return;
        }
        let pane = a.history.session.layout().as_ref().and_then(preview_pane);
        if let Some((id, pane)) = a.history.preview_wanted(pane) {
            a.history.send(Job::Preview { id, pane });
        }
    });
}

fn apply_history(effect: clip::Effect) {
    let h = handles();
    match effect {
        clip::Effect::Show { placement, .. } => {
            // A take of an earlier showing that is still unanswered is no longer this window's (REQ-282).
            with(|a| a.pending_take = None);
            // A press before this showing was not in the history: its double-click takes nothing.
            with(|a| a.history_pressed = false);
            surface_step(surface::Event::Shown { mode: Mode::History, foreground: foreground() }, None);
            with(|a| a.history.start_worker(h.hwnd.0 as isize, WM_HISTORY_WORKER));
            set_text("");
            place_history(placement);
            // SAFETY: showing, activating and focusing our own window; no borrow is held.
            unsafe {
                let _ = ShowWindow(h.hwnd, SW_SHOW);
                let front = SetForegroundWindow(h.hwnd).as_bool();
                let focus = SetFocus(Some(h.edit)).is_ok();
                trace(|| format!("history shown: foreground taken {front}, focus set {focus}"));
                let _ = InvalidateRect(Some(h.hwnd), None, false);
                let _ = UpdateWindow(h.hwnd);
            }
        }
        clip::Effect::Focus => {
            // Back to the front as it is; the origin becomes the window in front now (REQ-248, REQ-287).
            surface_step(surface::Event::Shown { mode: Mode::History, foreground: foreground() }, None);
            with(|a| a.history.hold = false);
            // SAFETY: activating and focusing our own window; no borrow is held.
            unsafe {
                let front = SetForegroundWindow(h.hwnd).as_bool();
                let focus = SetFocus(Some(h.edit)).is_ok();
                let n = text_of(h.edit).encode_utf16().count();
                SendMessageW(h.edit, EM_SETSEL, Some(WPARAM(n)), Some(LPARAM(n as isize)));
                trace(|| format!("history focused again: foreground taken {front}, focus set {focus}"));
            }
        }
        clip::Effect::Hide { restore_origin } => {
            // The surface forgets the origin as it hides; a paste that follows goes to it (REQ-280, REQ-287).
            with(|a| {
                a.handed = if restore_origin { a.surface.origin() } else { None };
                a.history.release();
            });
            surface_step(surface::Event::Hidden { mode: Mode::History, restore: restore_origin }, None);
            // Hidden, not switched: the renderer lets go of what the history's frames used (PERF-208).
            if with(|a| a.surface.shown().is_none()).unwrap_or(false) {
                with(|a| {
                    if let Some(r) = a.renderer.as_mut() {
                        r.release_at_history_hide();
                    }
                });
                // An engine that started while the history was shown is taken now.
                attach_engine();
            }
        }
        clip::Effect::Move { placement, .. } => {
            place_history(placement);
            // SAFETY: invalidating our own window.
            unsafe {
                let _ = InvalidateRect(Some(h.hwnd), None, false);
            }
        }
        clip::Effect::SetText(text) => set_text(&text),
        clip::Effect::Redraw => {
            // SAFETY: invalidating our own window.
            unsafe {
                let _ = InvalidateRect(Some(h.hwnd), None, false);
            }
        }
        clip::Effect::Search(r) => with(|a| a.history.send(Job::Search(r))).unwrap_or(()),
        clip::Effect::SaveRemembered(at) => {
            if let Some(e) = with(|a| a.history.engine.clone()).flatten() {
                e.remember(at);
            }
        }
        clip::Effect::Notify(n) => show_notice(&history_notice_text(&n)),
        clip::Effect::Take { id, mode } => {
            let queued = with(|a| {
                a.take_ticket += 1;
                let ticket = a.take_ticket;
                a.pending_take = Some(ticket);
                a.ops.as_ref().is_some_and(|o| o.send(Op::Take { ticket, id, mode }))
            })
            .unwrap_or(false);
            if !queued {
                with(|a| a.pending_take = None);
                history_dispatch(clip::Event::TakeDone(Err(Refusal::StoreFailed)));
            }
        }
        clip::Effect::Paste | clip::Effect::Settle => {
            let paste = matches!(effect, clip::Effect::Paste);
            let origin = with(|a| a.handed.take()).flatten().map(|w| w.0 as isize);
            trace(|| format!("take written: {} toward the origin {}", if paste { "paste" } else { "settle" }, origin.unwrap_or(0)));
            if !send_op(Op::Deliver { origin, paste }) && paste {
                history_dispatch(clip::Event::Pasted { sent: false });
            }
        }
        clip::Effect::Pin(id) => change(Op::Pin(id)),
        clip::Effect::Unpin(id) => change(Op::Unpin(id)),
        clip::Effect::Delete(id) => change(Op::Delete(id)),
        clip::Effect::Clear(c) => change(Op::Clear(c)),
        clip::Effect::ShowItemMenu { id, items } => {
            let labels: Vec<String> = items.iter().map(|i| history_item_label(*i)).collect();
            let at = history_menu_point();
            match show_menu(&labels, at) {
                Some(i) => history_dispatch(clip::Event::MenuChosen { id, item: items[i] }),
                None => history_dispatch(clip::Event::MenuClosed),
            }
            after_history_modal();
        }
        clip::Effect::ShowWindowMenu(scopes) => {
            let labels: Vec<String> = scopes.iter().map(|k| clear_label(*k).to_string()).collect();
            let at = history_menu_point();
            match show_menu(&labels, at) {
                Some(i) => history_dispatch(clip::Event::WindowMenuChosen(scopes[i])),
                None => history_dispatch(clip::Event::MenuClosed),
            }
            after_history_modal();
        }
        clip::Effect::AskClear(scope) => {
            let (dpi, font) = with(|a| (a.font_dpi, a.font)).unwrap_or((96, HFONT::default()));
            let what = clear_question(scope);
            #[cfg(feature = "desktop-tests")]
            {
                with(|a| a.dialog_open = Some(clear_label(scope).to_string()));
                write_test_state();
            }
            let answer = ask_clear(h.hwnd, what, dpi, font);
            #[cfg(feature = "desktop-tests")]
            with(|a| a.dialog_open = None);
            history_dispatch(clip::Event::ClearAnswered(answer.map(|pinned_too| Clear { kind: scope, pinned_too })));
            after_history_modal();
        }
    }
}

/// Queues a command for the history's command thread; false when there is none.
fn send_op(op: Op) -> bool {
    with(|a| a.ops.as_ref().is_some_and(|o| o.send(op))).unwrap_or(false)
}

/// A pin, unpin, delete or clear; refused at once when it cannot be queued.
fn change(op: Op) {
    if !send_op(op) {
        history_dispatch(clip::Event::Refused(Refusal::StoreFailed));
    }
}

/// The command thread's answers: a take's outcome, a refused change, the paste's fate.
fn drain_history_ops() {
    let Some(answers) = with(|a| a.ops.as_ref().map(Ops::answers).unwrap_or_default()) else { return };
    for answer in answers {
        match answer {
            Done::Take { ticket, id, reply } => {
                let current = with(|a| {
                    if let Err(r) = reply.result {
                        a.history.take_refused(id, r);
                    }
                    let current = a.pending_take == Some(ticket);
                    if current {
                        a.pending_take = None;
                    }
                    current
                })
                .unwrap_or(false);
                trace(|| format!("take {ticket} answered: written {}, current {current}", reply.result.is_ok()));
                if current {
                    history_dispatch(clip::Event::TakeDone(reply.result));
                }
            }
            Done::Changed(Ok(())) => {}
            Done::Changed(Err(r)) => history_dispatch(clip::Event::Refused(r)),
            Done::Delivered { paste, outcome } => {
                trace(|| format!("delivered: paste {paste}, {outcome:?}"));
                if paste {
                    history_dispatch(clip::Event::Pasted { sent: outcome == Delivered::Sent });
                }
            }
        }
    }
}

/// After a menu or the clear dialog of the history: back to the search box, or hidden when the user went to
/// another application meanwhile (REQ-252).
fn after_history_modal() {
    let h = handles();
    if !history_shown() || !with(|a| a.history.session.visible()).unwrap_or(false) {
        return;
    }
    // SAFETY: plain queries and focusing our own control.
    unsafe {
        if ours(GetForegroundWindow()) {
            let _ = SetFocus(Some(h.edit));
        } else {
            history_dispatch(clip::Event::Deactivated);
        }
    }
}

/// An item menu entry with the key that does the same beside it (REQ-276, REQ-277).
fn history_item_label(item: clip::MenuItem) -> String {
    let name = match item {
        clip::MenuItem::Paste => "粘贴",
        clip::MenuItem::CopyOnly => "仅复制",
        clip::MenuItem::Pin => "置顶",
        clip::MenuItem::Unpin => "取消置顶",
        clip::MenuItem::Delete => "删除",
    };
    format!("{name}\t{}", item.key_label())
}

/// The window menu's clear commands (REQ-292).
fn clear_label(scope: Option<Kind>) -> &'static str {
    match scope {
        None => "清空全部",
        Some(Kind::Text) => "清空文本",
        Some(Kind::Image) => "清空图片",
        Some(Kind::Files) => "清空文件",
    }
}

/// What the clear dialog asks (REQ-292, REQ-293).
fn clear_question(scope: Option<Kind>) -> &'static str {
    match scope {
        None => "清空全部历史项",
        Some(Kind::Text) => "清空全部文本项",
        Some(Kind::Image) => "清空全部图片项",
        Some(Kind::Files) => "清空全部文件项",
    }
}

/// Where a history menu opens: at the pointer after a right-click, else under the highlighted row, or under the
/// search box when no row is highlighted.
fn history_menu_point() -> POINT {
    let h = handles();
    let (at_pointer, spot) = with(|a| {
        let l = a.history.session.layout()?;
        let v = a.history.session.view();
        let spot = match v.selected.filter(|s| *s >= v.top && *s < v.top + l.rows as usize) {
            Some(s) => {
                let r = l.row((s - v.top) as u32);
                POINT { x: r.left + l.dpi.px(48), y: r.bottom }
            }
            None => POINT { x: l.search_box.left, y: l.search_box.bottom },
        };
        Some((a.menu_at_pointer, spot))
    })
    .flatten()
    .unwrap_or((true, POINT::default()));
    if at_pointer {
        return pointer();
    }
    let mut pt = spot;
    // SAFETY: converting a point of our own window.
    unsafe {
        let _ = ClientToScreen(h.hwnd, &mut pt);
    }
    pt
}

fn history_notice_text(n: &clip::Notice) -> String {
    match n {
        clip::Notice::HotkeyUnavailable(hk) => format!(
            "FinalTools：快捷键 {} 已被其他程序占用，暂时无法用它呼出剪贴板历史。请在设置中更换剪贴板历史的快捷键。",
            hotkey_text(*hk)
        ),
        clip::Notice::Refused(r) => refusal_text(r),
        clip::Notice::SkippedPaths(n) => format!("FinalTools：已复制，略过了 {n} 项已不存在的路径。"),
        clip::Notice::PasteByHand => "FinalTools：内容已复制到剪贴板，但没能自动粘贴，请手动粘贴（Ctrl+V）。".to_owned(),
    }
}

/// The notice for a refused history command (REQ-236, REQ-243, REQ-245, REQ-286). The wording is the
/// implementation's choice; each says what failed and what was left unchanged.
fn refusal_text(r: &Refusal) -> String {
    let text = match r {
        Refusal::Gone => "这一条已不在历史里。",
        Refusal::PinnedFull => "置顶的条目已达上限，请先取消一些置顶。",
        Refusal::ImageUnavailable => "这张图片不可用，没有复制。可以删除这一条。",
        Refusal::TextDamaged => "这一条的内容已损坏，无法使用，已从历史里移除。",
        Refusal::AllPathsGone => "这一条里的文件都已不存在，没有复制。可以删除这一条。",
        Refusal::ClipboardBusy => "剪贴板正被其他程序占用，没有复制。请稍后再试。",
        Refusal::ClipboardEmptied => "写入剪贴板失败：剪贴板已被清空，这一条没能写入。请再试一次。",
        Refusal::OutOfRange(_) => "设置的值超出了允许的范围。",
        Refusal::StoreFailed => "没能保存这次更改，请稍后再试。",
    };
    format!("FinalTools：{text}")
}

/// Moves the window to the history's placement at its full size, and the search box into the input row.
fn place_history(p: ft_launcher_core::placement::Placement) {
    let h = handles();
    POSITIONING.with(|c| c.set(true));
    // SAFETY: moving our own window; no borrow is held.
    unsafe {
        let _ = SetWindowPos(h.hwnd, Some(HWND_TOPMOST), p.x, p.y, p.width, p.max_height, SWP_NOACTIVATE);
    }
    POSITIONING.with(|c| c.set(false));
    set_edit_font(p.dpi.0);
    layout_history_edit(&ft_clip_core::session::layout::layout(&p));
}

/// The search box inside the history's input row, left of the filter chips.
fn layout_history_edit(l: &HistoryLayout) {
    let h = handles();
    let dpi = l.dpi.0;
    let right = l.search_box.right - px(dpi, 8);
    // SAFETY: moving our own control.
    unsafe {
        let _ = SetWindowPos(
            h.edit,
            None,
            px(dpi, EDIT_LEFT),
            px(dpi, EDIT_TOP),
            (right - px(dpi, EDIT_LEFT)).max(1),
            px(dpi, EDIT_HEIGHT),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn history_shown() -> bool {
    with(|a| a.surface.shown() == Some(Mode::History)).unwrap_or(false)
}

/// The engine says the history changed (REQ-258, CW-10): the list follows while the window is shown.
fn on_history_changed() {
    let Some(items) = with(|a| a.history.session.visible().then(|| a.history.load())).flatten() else { return };
    history_dispatch(clip::Event::HistoryChanged(items));
}

/// The worker's answers: search results and previews.
fn drain_history_worker() {
    let Some(answers) = with(|a| a.history.answers()) else { return };
    let mut redraw = false;
    for answer in answers {
        match answer {
            Answer::Found { generation, hits } => history_dispatch(clip::Event::Found { generation, hits }),
            Answer::Preview { id, preview } => {
                if with(|a| a.history.preview_read(id, preview)) == Some(true) {
                    history_dispatch(clip::Event::Refused(Refusal::TextDamaged));
                }
                redraw = true;
            }
        }
    }
    if redraw {
        write_test_state();
        // SAFETY: invalidating our own window.
        unsafe {
            let _ = InvalidateRect(Some(handles().hwnd), None, false);
        }
    }
}

/// The keys the history window acts on (plan 1.6; REQ-253, REQ-269, REQ-272, REQ-274 to REQ-278). None of them
/// is a single key that edits the search box (REQ-277). Alt is not part of a chord: Enter with Alt still held
/// from the summon takes as Enter does (REQ-284), so the session sees it without Alt.
fn pre_translate_history(msg: &MSG) -> bool {
    let h = handles();
    let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
    let mods = clip::Mods { ctrl: key_down(VK_CONTROL.0), shift: key_down(VK_SHIFT.0), alt: false };
    let key = match (msg.message, vk) {
        (WM_KEYDOWN, VK_UP) => Some(clip::Key::Up),
        (WM_KEYDOWN, VK_DOWN) => Some(clip::Key::Down),
        (WM_KEYDOWN, VK_ESCAPE) => Some(clip::Key::Escape),
        (WM_KEYDOWN, VK_TAB) => Some(clip::Key::Tab),
        // A held Enter's repeat never takes, as from the launcher's entry (03); during a composition it goes on.
        (WM_KEYDOWN | WM_SYSKEYDOWN, VK_RETURN) if held(msg.lParam) && !composing(h.edit) => return true,
        (WM_KEYDOWN | WM_SYSKEYDOWN, VK_RETURN) => Some(clip::Key::Enter),
        (WM_KEYDOWN, VK_APPS) => Some(clip::Key::Apps),
        (WM_SYSKEYDOWN, VK_F10) => Some(clip::Key::F10),
        (WM_KEYDOWN, _) if mods.ctrl && vk.0 == u16::from(b'P') => Some(clip::Key::P),
        (WM_KEYDOWN, _) if mods.ctrl && vk.0 == u16::from(b'D') => Some(clip::Key::D),
        (WM_KEYDOWN, _) if mods.ctrl && vk.0 == u16::from(b'M') => Some(clip::Key::M),
        // Tab's character, and the releases that would open the system menu or a context menu.
        (WM_CHAR, _) => return msg.wParam.0 == 0x09,
        (WM_KEYUP, VK_APPS) | (WM_SYSKEYUP, VK_F10) => return true,
        _ => None,
    };
    let Some(key) = key else { return false };
    let composing = composing(h.edit);
    if matches!(key, clip::Key::Apps | clip::Key::F10 | clip::Key::M) {
        with(|a| a.menu_at_pointer = false);
    }
    history_dispatch(clip::Event::Key { key, mods, composing });
    // During composition the input method keeps its keys (REQ-272).
    !composing
}

/// A click in the history window: a filter chip, or a row (REQ-269, REQ-273).
fn history_click(lp: LPARAM) {
    let (x, y) = ((lp.0 & 0xFFFF) as u16 as i16 as i32, client_y(lp));
    let Some((chip, row)) = with(|a| {
        let l = a.history.session.layout()?;
        let v = a.history.session.view();
        let row = l.row_at(x, y).map(|s| v.top + s as usize).filter(|r| *r < v.rows.len());
        Some((l.chip_at(x, y), row))
    })
    .flatten() else {
        return;
    };
    if let Some(c) = chip {
        history_dispatch(clip::Event::FilterChosen(ft_clip_core::search::Filter::ORDER[c]));
    } else if let Some(r) = row {
        history_dispatch(clip::Event::RowClicked(r));
    }
}

/// The row under a mouse message's point, if any.
fn history_row_at(lp: LPARAM) -> Option<usize> {
    let (x, y) = ((lp.0 & 0xFFFF) as u16 as i16 as i32, client_y(lp));
    with(|a| {
        let l = a.history.session.layout()?;
        let v = a.history.session.view();
        l.row_at(x, y).map(|s| v.top + s as usize).filter(|r| *r < v.rows.len())
    })
    .flatten()
}

/// The window menu, as Ctrl+M opens it.
fn history_window_menu() {
    let composing = composing(handles().edit);
    history_dispatch(clip::Event::Key { key: clip::WINDOW_MENU_KEY.0, mods: clip::WINDOW_MENU_KEY.1, composing });
}

/// The wheel over the preview pane scrolls its text or path list (REQ-263).
fn history_wheel(wp: WPARAM, lp: LPARAM) {
    let h = handles();
    let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
    let mut pt = POINT { x: (lp.0 & 0xFFFF) as u16 as i16 as i32, y: client_y(lp) };
    // SAFETY: plain conversion on our window.
    unsafe {
        let _ = ScreenToClient(h.hwnd, &mut pt);
    }
    let moved = with(|a| {
        let l = a.history.session.layout()?;
        let p = l.preview?;
        if pt.x < p.left || pt.x >= p.right || pt.y < p.top || pt.y >= p.bottom {
            return None;
        }
        let (w, height) = HistoryMode::preview_text_area(&l, l.dpi.0)?;
        let r = a.renderer.take()?;
        let moved = a.history.scroll_preview(&r, w, height, -delta / 120.0 * WHEEL_DIP);
        a.renderer = Some(r);
        Some(moved)
    })
    .flatten()
    .unwrap_or(false);
    if moved {
        // SAFETY: invalidating our own window.
        unsafe {
            let _ = InvalidateRect(Some(h.hwnd), None, false);
        }
        write_test_state();
    }
}

#[cfg(feature = "desktop-tests")]
const TEST_FRONT_CLASS: &str = "FinalTools.TestFront";

#[cfg(feature = "desktop-tests")]
unsafe extern "system" fn test_front_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: default handling of a message for our window.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Test builds only: a plain window of FinalTools taken to the front, so the history is shown without the focus
/// while no other program's window is in front (CW-13).
#[cfg(feature = "desktop-tests")]
fn test_front(close: bool) {
    let old = with(|a| std::mem::take(&mut a.test_front)).unwrap_or_default();
    // SAFETY: creating, activating and destroying a window of our own.
    unsafe {
        if !old.is_invalid() {
            let _ = DestroyWindow(old);
        }
        if close {
            return;
        }
        let Ok(module) = GetModuleHandleW(None) else { return };
        let instance: HINSTANCE = module.into();
        let class = HSTRING::from(TEST_FRONT_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_front_proc),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        let Ok(w) = CreateWindowExW(WS_EX_TOOLWINDOW, &class, w!("FinalTools test"), WS_POPUP | WS_VISIBLE, 0, 0, 120, 60, None, None, Some(instance), None)
        else {
            return;
        };
        let front = SetForegroundWindow(w).as_bool();
        trace(|| format!("test front window: foreground taken {front}"));
        with(|a| a.test_front = w);
    }
}

fn show_menu(labels: &[String], at: POINT) -> Option<usize> {
    #[cfg(feature = "desktop-tests")]
    {
        // A label's key, after a tab, is written after two spaces: a tab separates the labels.
        with(|a| a.menu_open = Some(labels.iter().map(|l| l.replace('\t', "  ")).collect()));
        write_test_state();
    }
    let chosen = track_menu(handles().hwnd, labels, at);
    #[cfg(feature = "desktop-tests")]
    with(|a| a.menu_open = None);
    chosen
}

/// After a menu, prompt or dialog: back to the input box, or hidden when the user went to another application
/// meanwhile (REQ-03).
fn after_modal() {
    let h = handles();
    if with(|a| a.surface.shown().is_none()).unwrap_or(true) {
        return;
    }
    // SAFETY: plain queries and focusing our own control.
    unsafe {
        if ours(GetForegroundWindow()) {
            let _ = SetFocus(Some(h.edit));
        } else {
            dispatch(Event::Deactivated);
        }
    }
}

fn modifiers(hk: Hotkey) -> HOT_KEY_MODIFIERS {
    let mut m = MOD_NOREPEAT;
    if hk.ctrl {
        m |= MOD_CONTROL;
    }
    if hk.alt {
        m |= MOD_ALT;
    }
    if hk.shift {
        m |= MOD_SHIFT;
    }
    if hk.win {
        m |= MOD_WIN;
    }
    m
}

pub fn hotkey_text(hk: Hotkey) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (on, name) in [(hk.ctrl, "Ctrl"), (hk.alt, "Alt"), (hk.shift, "Shift"), (hk.win, "Win")] {
        if on {
            parts.push(name.into());
        }
    }
    let vk = hk.virtual_key;
    parts.push(match vk {
        0x20 => "Space".into(),
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => format!("0x{vk:02X}"),
    });
    parts.join("+")
}

fn notice_text(n: &Notice) -> String {
    match n {
        Notice::HotkeyUnavailable(hk) => format!(
            "FinalTools：快捷键 {} 已被其他程序占用，暂时无法用它呼出输入窗。请在设置中更换快捷键；在此之前，再次启动 FinalTools 即可呼出输入窗。",
            hotkey_text(*hk)
        ),
        Notice::LaunchFailed { name } => format!("无法打开「{name}」：目标不存在、没有权限，或系统拒绝了启动。"),
        Notice::ActionFailed { action, failure } => action_failed_text(action, *failure),
        Notice::NoRoomToConfirm(n) => format!(
            "没有执行「{}」：这里放不下它的确认步骤。请把输入窗移到更高的屏幕上，或缩小显示比例，再试一次。",
            n.row().display
        ),
        Notice::AttachedFailed { kind, engine, failure } => attached_failed_text(*kind, engine.as_deref(), *failure),
        Notice::ColorCopied(c) => format!("已复制颜色值 {}", c.hex()),
    }
}

/// 03's REQ-307 for an action run on what was attached: the kind, the engine, and why; never the attached text,
/// address or path, which the session no longer holds.
fn attached_failed_text(kind: ContentKind, engine: Option<&str>, failure: Failure) -> String {
    const NO_BROWSER: &str = "系统没有可用的默认浏览器，或拒绝了打开。";
    match (kind, failure) {
        (ContentKind::WebSearch, _) => format!("无法用{}搜索附带的文字：{NO_BROWSER}", engine.unwrap_or("网页")),
        (ContentKind::OpenUrl, _) => format!("无法打开附带的网址：{NO_BROWSER}"),
        (ContentKind::GoToPath, Failure::Missing) => "无法前往附带的路径：路径不存在，或没有访问权限。".to_string(),
        (ContentKind::GoToPath, _) => "无法前往附带的路径：系统拒绝了打开这个位置。".to_string(),
        (ContentKind::CopyPath | ContentKind::OpenInTerminal, _) => file_failed_text(kind, failure),
    }
}

/// Why copy path or open in terminal failed (03's REQ-307): one text per failure, never the path or the command.
fn file_failed_text(kind: ContentKind, failure: Failure) -> String {
    let name = kind.row().display;
    match failure {
        Failure::NoFolder => format!("无法{name}：这个文件资源管理器窗口显示的位置没有文件夹路径。"),
        Failure::SeveralTabs => format!("无法{name}：这个文件资源管理器窗口打开了多个标签页，无法识别当前是哪一个。"),
        Failure::NoAnswer => format!("无法{name}：文件资源管理器没有及时响应。"),
        Failure::Gone => format!("无法{name}：文件资源管理器窗口已关闭。"),
        Failure::Missing => format!("无法{name}：文件或文件夹不存在，或没有访问权限。"),
        Failure::NotInstalled => "无法在终端打开：所选的终端没有安装。".to_string(),
        Failure::CommandRefused => "没有执行自定义终端命令：它在运行时被拒绝（命令无效，或程序、{path} 的位置不安全）。请在设置中检查这条命令。".to_string(),
        Failure::TooLong => "无法在终端打开：文件夹路径太长。".to_string(),
        Failure::Semicolon => "文件夹名含有「;」，Windows Terminal 无法在此打开。".to_string(),
        Failure::Unsupported => "无法在终端打开：不在网络文件夹中打开终端。".to_string(),
        Failure::ClipboardBusy => "剪贴板被其他程序占用，没有复制。".to_string(),
        Failure::ClipboardEmptied => "复制路径没有完成，剪贴板已被清空。".to_string(),
        Failure::ClipboardLate => "复制路径没有及时完成，剪贴板可能稍后改变。".to_string(),
        Failure::TooLate => format!("没有执行「{name}」：已超时或已重新呼出。"),
        // The last three belong to the tools; a file action never fails with them.
        Failure::Refused | Failure::NoWindow | Failure::Disabled | Failure::NoFocus => format!("无法{name}：系统拒绝了这个操作。"),
        Failure::Unsaved | Failure::DevelopmentBuild => format!("无法执行「{name}」。"),
    }
}

/// The second line of a copy path or open in terminal row: the path, or why the file manager gave none.
fn file_target(target: Result<&str, Unread>) -> String {
    match target {
        Ok(path) => path.to_owned(),
        Err(Unread::NoPath) => "此位置没有文件夹路径".to_string(),
        Err(Unread::SeveralTabs) => "打开了多个标签页".to_string(),
        Err(Unread::NoAnswer) => "文件资源管理器没有响应".to_string(),
        Err(Unread::Gone) => "窗口已关闭".to_string(),
    }
}

/// 03's REQ-307: what failed, by the kind of action and why. A browser is named only where one was asked for.
fn action_failed_text(action: &Action, failure: Failure) -> String {
    let c = match action {
        Action::Content(c) => c,
        Action::Named(n) => return named_failed_text(*n, failure),
    };
    const NO_BROWSER: &str = "系统没有可用的默认浏览器，或拒绝了打开。";
    match (c, failure) {
        (ContentAction::GoToPath(p), Failure::Missing) => format!("无法前往「{}」：路径不存在，或没有访问权限。", clipped(p.text())),
        (ContentAction::GoToPath(p), _) => format!("无法前往「{}」：系统拒绝了打开这个位置。", clipped(p.text())),
        (ContentAction::OpenUrl(u), _) => format!("无法打开「{}」：{NO_BROWSER}", clipped(u.address())),
        (ContentAction::WebSearch(_), _) => format!("无法打开「{}」：{NO_BROWSER}", clipped(&c.display())),
        (ContentAction::CopyPath(_) | ContentAction::OpenInTerminal(_), _) => file_failed_text(c.kind(), failure),
    }
}

/// A named action's failure (REQ-307, REQ-313): the action and why.
fn named_failed_text(n: Named, failure: Failure) -> String {
    let name = n.row().display;
    if let Some(text) = tool_failed_text(n, failure) {
        return text;
    }
    match failure {
        Failure::Unsupported => format!("无法{name}：这台电脑不支持{name}。"),
        Failure::Unsaved => format!("FinalTools 的数据没能及时保存到磁盘，所以没有执行「{name}」。请稍后再试，或从开始菜单操作。"),
        Failure::DevelopmentBuild => {
            format!("这份 FinalTools 是开发版本（在构建文件夹中，或由 cargo 启动），不执行「{name}」等电源操作。请使用复制到单独文件夹或安装的版本。")
        }
        // The others belong to the file actions; a named action never fails with them.
        Failure::Missing
        | Failure::Refused
        | Failure::NoFolder
        | Failure::SeveralTabs
        | Failure::NoAnswer
        | Failure::Gone
        | Failure::NotInstalled
        | Failure::CommandRefused
        | Failure::TooLong
        | Failure::Semicolon
        | Failure::ClipboardBusy
        | Failure::ClipboardEmptied
        | Failure::ClipboardLate
        | Failure::TooLate
        | Failure::NoWindow
        | Failure::Disabled
        | Failure::NoFocus => format!("无法执行「{name}」：系统拒绝了这个操作。"),
    }
}

/// A tool's own failures (03's REQ-307, REQ-334, REQ-336, REQ-337); `None` for the ones it shares with every named
/// action. The colour's copy fails as copy path's does, said for the colour.
fn tool_failed_text(n: Named, failure: Failure) -> Option<String> {
    let name = n.row().display;
    Some(match (n, failure) {
        (Named::Screenshot, Failure::NotInstalled) => "无法截图：系统截图工具不可用。".to_string(),
        (Named::Screenshot, Failure::Disabled) => "无法截图：系统截图工具已被策略禁用。".to_string(),
        (Named::WindowInfo, Failure::NoWindow) => "无法显示窗口信息：呼出输入窗之前没有窗口在前台，或那个窗口已关闭。".to_string(),
        (Named::ColorPicker, Failure::Unsupported) => "无法取色：无法确定屏幕的实际像素位置。".to_string(),
        (Named::ColorPicker, Failure::ClipboardBusy) => "剪贴板被其他程序占用，没有复制颜色值。".to_string(),
        (Named::ColorPicker, Failure::ClipboardEmptied) => "复制颜色值没有完成，剪贴板已被清空。".to_string(),
        (Named::ColorPicker, Failure::ClipboardLate) => "复制颜色值没有及时完成，剪贴板可能稍后改变。".to_string(),
        (Named::ColorPicker, Failure::TooLate) => "没有复制颜色值：已超时或已重新呼出。".to_string(),
        (Named::WindowInfo | Named::ColorPicker, Failure::NoFocus) => {
            format!("无法打开「{name}」：它的窗口没能取得键盘焦点。请再试一次。")
        }
        _ => return None,
    })
}

/// A user's text in a notice: its first 60 characters, and an ellipsis when it is longer.
fn clipped(text: &str) -> String {
    const MAX: usize = 60;
    match text.char_indices().nth(MAX) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// What an action row shows under its name, and its glyph from Segoe MDL2 Assets (the operator's decision 7.1):
/// the address, the path as typed, or the searched text.
fn action_face(action: &Action) -> (String, char) {
    let c = match action {
        Action::Content(c) => c,
        Action::Named(n) => return (n.row().english().to_owned(), named_glyph(*n)),
    };
    match c {
        ContentAction::OpenUrl(u) => (u.address().to_owned(), '\u{E774}'),
        ContentAction::GoToPath(p) => (p.text().to_owned(), '\u{E838}'),
        ContentAction::WebSearch(s) => (s.query().to_owned(), '\u{E721}'),
        ContentAction::CopyPath(p) => (file_target(p.text()), '\u{E8C8}'),
        ContentAction::OpenInTerminal(t) => {
            let at = t.at().map(|a| match a {
                StartAt::Folder(p) | StartAt::Item(p) => p.as_str(),
            });
            (file_target(at), '\u{E756}')
        }
    }
}

/// How many characters of an attached target the second line shows.
const TARGET_CHARS: usize = 200;

/// The target as its line shows it: an attached one on one line and cut at [`TARGET_CHARS`]; a typed one as typed.
fn shown_target(target: String, one_line: bool) -> String {
    if !one_line {
        return target;
    }
    let line = chip::one_line(&target);
    match line.char_indices().nth(TARGET_CHARS) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line,
    }
}

/// A named action's glyph from Segoe MDL2 Assets.
fn named_glyph(n: Named) -> char {
    match n {
        Named::Lock => '\u{E72E}',
        Named::Sleep => '\u{E708}',
        Named::SignOut => '\u{E748}',
        Named::Restart => '\u{E777}',
        Named::ShutDown => '\u{E7E8}',
        Named::ClearUsageHistory => '\u{E74D}',
        Named::WindowInfo => '\u{E946}',
        Named::ClipboardHistory => '\u{E77F}',
        Named::Screenshot => '\u{E722}',
        Named::ColorPicker => '\u{E790}',
    }
}

fn item_label(item: &MenuItem) -> String {
    match item {
        MenuItem::OpenLocation => "打开所在位置".into(),
        MenuItem::RunAsAdmin => "以管理员身份运行".into(),
        MenuItem::Pin => "固定".into(),
        MenuItem::Unpin => "取消固定".into(),
        MenuItem::RemoveFromRecents => "从最近区移除".into(),
        MenuItem::RemoveUserItem => "移除条目".into(),
        MenuItem::AddAlias => "添加别名…".into(),
        MenuItem::RemoveAlias(a) => format!("移除别名「{a}」"),
    }
}

fn window_label(item: WindowItem) -> &'static str {
    match item {
        WindowItem::AddFile => "添加文件…",
        WindowItem::AddFolder => "添加文件夹…",
        WindowItem::ClearHistory => "清空使用历史",
    }
}

fn pointer() -> POINT {
    let mut pt = POINT::default();
    // SAFETY: plain query.
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    pt
}

/// At the pointer after a right-click; under the selected row after the keyboard.
fn menu_point() -> POINT {
    let h = handles();
    let (at_pointer, slot, placement) = with(|a| {
        let v = a.session.view();
        let slot = v.selected.and_then(|n| v.line_of_pick(n)).map(|l| l.saturating_sub(v.top));
        (a.menu_at_pointer, slot, a.session.placement().copied())
    })
    .unwrap_or((true, None, None));
    match (at_pointer, slot, placement) {
        (false, Some(s), Some(p)) => {
            let (_, bottom) = slot_rect(&p, s);
            let mut pt = POINT { x: px(p.dpi.0, 60), y: bottom };
            // SAFETY: converting a point of our own window.
            unsafe {
                let _ = ClientToScreen(h.hwnd, &mut pt);
            }
            pt
        }
        _ => pointer(),
    }
}

fn set_text(text: &str) {
    let h = handles();
    if text_of(h.edit) == text {
        return;
    }
    SUPPRESS.with(|s| s.set(true));
    // SAFETY: setting the text of our own control; the change notification is suppressed.
    unsafe {
        let _ = SetWindowTextW(h.edit, &HSTRING::from(text));
        let n = text.encode_utf16().count();
        SendMessageW(h.edit, EM_SETSEL, Some(WPARAM(n)), Some(LPARAM(n as isize)));
    }
    SUPPRESS.with(|s| s.set(false));
}

/// Result lines shown now: from the first visible one, at most as many as the placement allows.
fn shown_lines(a: &App) -> usize {
    if a.session.confirm().is_some() {
        return CONFIRM_LINES;
    }
    let v = a.session.view();
    let max = a.session.placement().map_or(1, |p| p.max_lines as usize);
    v.lines.len().saturating_sub(v.top).min(max)
}

fn place(p: ft_launcher_core::placement::Placement) {
    let h = handles();
    let n = with(|a| shown_lines(a)).unwrap_or(1);
    let height = window_height(&p, n);
    POSITIONING.with(|c| c.set(true));
    // SAFETY: moving our own windows; no borrow is held.
    unsafe {
        let _ = SetWindowPos(h.hwnd, Some(HWND_TOPMOST), p.x, p.y, p.width, height, SWP_NOACTIVATE);
    }
    POSITIONING.with(|c| c.set(false));
    set_edit_font(p.dpi.0);
    layout_edit(p.width, p.dpi.0);
}

fn resize(p: ft_launcher_core::placement::Placement) {
    let h = handles();
    let n = with(|a| shown_lines(a)).unwrap_or(1);
    let mut rc = RECT::default();
    // SAFETY: plain query and resizing our own window.
    unsafe {
        let _ = GetWindowRect(h.hwnd, &mut rc);
        let height = window_height(&p, n);
        if rc.bottom - rc.top != height {
            let _ = SetWindowPos(h.hwnd, None, 0, 0, rc.right - rc.left, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

fn layout_edit(width: i32, dpi: u32) {
    let h = handles();
    let room = with(|a| {
        let label = chip_label(a);
        let room = chip_px(a, label.as_deref(), width, dpi).map_or(0, |c| c.room);
        a.chip_laid = label;
        room
    })
    .unwrap_or(0);
    let (x, y, w, ht) = edit_rect(width, dpi, room);
    // SAFETY: moving our own control.
    unsafe {
        let _ = SetWindowPos(h.edit, None, x, y, w, ht, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// The input box's rectangle in the input row: `room` pixels on its left hold the chip.
fn edit_rect(width: i32, dpi: u32, room: i32) -> (i32, i32, i32, i32) {
    (px(dpi, EDIT_LEFT) + room, px(dpi, EDIT_TOP), width - 2 * px(dpi, EDIT_LEFT) - room, px(dpi, EDIT_HEIGHT))
}

/// The chip's widest box, in DIP (the operator's item 12).
const CHIP_MAX_DIP: f32 = 160.0;
/// The gap between the chip and the input box, in DIP.
const CHIP_GAP_DIP: f32 = 8.0;

/// The room the chip takes in an input row `row_dip` wide, gap included, for a label `label_dip` wide: the label
/// and its margins, at most [`CHIP_MAX_DIP`], and never more than half the row, so the input box keeps at least the
/// other half (REQ-329: the chip does not get in the way of typing).
fn chip_room(label_dip: f32, row_dip: f32) -> f32 {
    let chip = (label_dip + 2.0 * CHIP_PAD).min(CHIP_MAX_DIP).min(row_dip / 2.0 - CHIP_GAP_DIP);
    if chip <= 2.0 * CHIP_PAD {
        return 0.0;
    }
    chip + CHIP_GAP_DIP
}

/// The chip in a window `width` pixels wide: its box in DIP, and the room it takes in pixels.
struct ChipBox {
    chip: Chip,
    room: i32,
}

fn chip_px(a: &App, label: Option<&str>, width: i32, dpi: u32) -> Option<ChipBox> {
    let label = label?;
    let scale = dpi as f32 / 96.0;
    let row_dip = (width - 2 * px(dpi, EDIT_LEFT)) as f32 / scale;
    let label_dip = a.renderer.as_ref().map_or(label.chars().count() as f32 * 12.0, |r| r.label_width(label));
    let room_dip = chip_room(label_dip, row_dip);
    if room_dip <= 0.0 {
        return None;
    }
    let chip = Chip {
        label: label.to_string(),
        left: EDIT_LEFT as f32,
        top: EDIT_TOP as f32 + 4.0,
        width: room_dip - CHIP_GAP_DIP,
        height: EDIT_HEIGHT as f32 - 8.0,
    };
    Some(ChipBox { chip, room: (room_dip * scale).round() as i32 })
}

/// The input box font for this DPI, made again only when the DPI changes.
fn set_edit_font(dpi: u32) {
    let h = handles();
    let made = with(|a| {
        if a.font_dpi == dpi && !a.font.is_invalid() {
            return None;
        }
        // SAFETY: a font owned by the app; the old one is deleted after the control lets go of it.
        let font = unsafe {
            CreateFontW(
                -px(dpi, EDIT_FONT_DIP),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                FONT,
            )
        };
        let old = std::mem::replace(&mut a.font, font);
        a.font_dpi = dpi;
        Some((font, old))
    })
    .flatten();
    if let Some((font, old)) = made {
        // SAFETY: handing our control the new font, then deleting the old one.
        unsafe {
            SendMessageW(h.edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            if !old.is_invalid() {
                let _ = DeleteObject(old.into());
            }
        }
    }
}

/// Asks the icon thread for the icons of the rows on screen that are not known yet.
fn ask_icons() {
    let h = handles();
    // SAFETY: plain query.
    let dpi = unsafe { GetDpiForWindow(h.hwnd) }.max(96);
    let size = px(dpi, ICON_DIP) as u32;
    with(|a| {
        let v = a.session.view();
        let n = shown_lines(a);
        for line in v.lines.iter().skip(v.top).take(n) {
            if let Line::Row(r) = line {
                let e = &v.rows[*r].entry;
                let k = (e.key.clone(), size);
                if !a.icons.contains_key(&k) && a.icons_asked.insert(k.clone()) {
                    let _ = a.icon_tx.send(IconRequest { key: k.0, source: icons::source_of(e), px: size });
                }
            }
        }
    });
}

/// The confirm step's lines (03's REQ-311): what will happen, then Cancel, then the action.
use ft_launcher_core::session::confirm::{CANCEL_LINE, LINES as CONFIRM_LINES, PROCEED_LINE};

/// What the confirm step says will happen.
fn confirm_prompt(n: Named) -> &'static str {
    match n {
        Named::SignOut => "注销：关闭所有程序并注销当前用户。确定吗？",
        Named::Restart => "重启：关闭所有程序并重新启动电脑。确定吗？",
        Named::ShutDown => "关机：关闭所有程序并关闭电脑。确定吗？",
        Named::ClearUsageHistory => "清空使用历史：清除最近使用和学到的排序，固定的条目保留。确定吗？",
        Named::Lock | Named::Sleep | Named::WindowInfo | Named::ClipboardHistory | Named::Screenshot | Named::ColorPicker => {
            "确定吗？"
        }
    }
}

fn confirm_scene(c: Confirm) -> Vec<SceneLine> {
    let line = |text: &str, glyph: char, selected: bool| SceneLine::Action {
        selected,
        name: Marked { text: text.to_string(), marks: Vec::new() },
        second: None,
        glyph,
    };
    vec![
        SceneLine::Status(confirm_prompt(c.action).to_string()),
        line("取消", '\u{E711}', c.choice == Choice::Cancel),
        line(c.action.row().display, named_glyph(c.action), c.choice == Choice::Proceed),
    ]
}

/// Where a point of the client area falls while the confirm step shows: a choice only inside the rectangle its
/// line is drawn in, the full width of the window (render.rs draws an action line's selection that wide). `x` and
/// `y` are signed: with the capture held, a release can come from outside the window.
fn confirm_spot(p: &ft_launcher_core::placement::Placement, width: i32, x: i32, y: i32) -> Spot {
    if x < 0 || x >= width {
        return Spot::Elsewhere;
    }
    let within = |slot: usize| {
        let (top, bottom) = slot_rect(p, slot);
        y >= top && y < bottom
    };
    if within(CANCEL_LINE) {
        Spot::Choice(Choice::Cancel)
    } else if within(PROCEED_LINE) {
        Spot::Choice(Choice::Proceed)
    } else {
        Spot::Elsewhere
    }
}

/// An action line's name, second line and glyph. The marks go where the match was: a named action found by another
/// of its lookup names shows that name on the second line, marked; otherwise the name is marked and the second line
/// is the target, or a named action's English name.
fn action_text(row: &ActionRow) -> (Marked, Marked, char) {
    let (target, glyph) = action_face(&row.action);
    let name = row.action.display().into_owned();
    match &row.matched {
        Some(m) => (Marked { text: name, marks: Vec::new() }, Marked { text: m.to_string(), marks: row.highlights.clone() }, glyph),
        None => (Marked { text: name, marks: row.highlights.clone() }, Marked { text: target, marks: Vec::new() }, glyph),
    }
}

fn scene(a: &App, dpi: u32) -> Scene {
    let chip = {
        let h = handles();
        let mut rc = RECT::default();
        // SAFETY: plain query on our window.
        unsafe {
            let _ = GetWindowRect(h.hwnd, &mut rc);
        }
        chip_px(a, chip_label(a).as_deref(), rc.right - rc.left, dpi).map(|c| c.chip)
    };
    if let Some(c) = a.session.confirm() {
        return Scene { palette: a.palette, dpi, lines: confirm_scene(c), chip };
    }
    let one_line = a.session.attachment().is_some();
    let v = a.session.view();
    let icon_px = px(dpi, ICON_DIP) as u32;
    let n = shown_lines(a);
    let mut lines = Vec::with_capacity(n);
    // The pick each visible row or action line is: picks above the first visible line come first.
    let mut pick = v.picks().take_while(|(l, _)| *l < v.top).count();
    for line in v.lines.iter().skip(v.top).take(n) {
        let selected = matches!(line, Line::Row(_) | Line::Action(_)) && v.selected == Some(pick);
        if matches!(line, Line::Row(_) | Line::Action(_)) {
            pick += 1;
        }
        lines.push(match line {
            Line::Header(Section::Pinned) => SceneLine::Header("固定".into()),
            Line::Header(Section::Recent) => SceneLine::Header("最近".into()),
            Line::Header(Section::Results | Section::Recognized | Section::WebSearch | Section::Front) => SceneLine::Header(String::new()),
            Line::Status(s) => SceneLine::Status(status_text(*s)),
            Line::Action(j) => {
                let row = &v.actions[*j];
                let (name, mut second, glyph) = action_text(row);
                // A target from what was attached, or a folder, may hold line breaks and run long: one line, cut short.
                if row.matched.is_none() {
                    let file = matches!(row.action, Action::Content(ContentAction::CopyPath(_) | ContentAction::OpenInTerminal(_)));
                    second.text = shown_target(second.text, one_line || file);
                }
                SceneLine::Action { selected, name, second: Some(second), glyph }
            }
            Line::Row(r) => {
                let row = &v.rows[*r];
                let e = &row.entry;
                let detail = e.detail.clone();
                let (name, second) = match &row.alias {
                    Some(alias) => {
                        let mut text = format!("别名：{alias}");
                        let shift = "别名：".chars().count() as u32;
                        if let Some(d) = &detail {
                            text.push_str("  ·  ");
                            text.push_str(d);
                        }
                        let marks = row.highlights.iter().map(|m| m + shift).collect();
                        (Marked { text: e.name.display.to_string(), marks: Vec::new() }, Some(Marked { text, marks }))
                    }
                    None => (
                        Marked { text: e.name.display.to_string(), marks: row.highlights.clone() },
                        detail.map(|d| Marked { text: d, marks: Vec::new() }),
                    ),
                };
                SceneLine::Row {
                    selected,
                    name,
                    second,
                    flag: e.broken.then(|| "（已失效）".to_string()),
                    icon: a.icons.get(&(e.key.clone(), icon_px)).cloned().flatten(),
                    icon_px,
                }
            }
        });
    }
    Scene { palette: a.palette, dpi, lines, chip }
}

pub fn status_text(s: Status) -> String {
    let loading = |l: bool| if l { "（部分条目仍在加载）" } else { "" };
    match s {
        Status::NoMatch { loading: l } => format!("没有匹配的条目{}", loading(l)),
        Status::Guide { loading: l } => format!("输入名称、拼音或首字母来搜索{}", loading(l)),
        Status::NoActions => "没有适用于附带内容的动作；输入名称可照常搜索".to_string(),
    }
}

/// Whether an input method holds uncommitted text in the input box (REQ-54).
fn composing(edit: HWND) -> bool {
    // SAFETY: the input context is released right after the query.
    unsafe {
        let imc = ImmGetContext(edit);
        if imc.is_invalid() {
            return false;
        }
        let n = ImmGetCompositionStringW(imc, GCS_COMPSTR, None, 0);
        let _ = ImmReleaseContext(edit, imc);
        n > 0
    }
}

fn key_down(vk: u16) -> bool {
    // SAFETY: plain query.
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

/// The item menu of the selected row from the keyboard.
fn row_menu_from_keyboard() {
    let selected = with(|a| {
        a.menu_at_pointer = false;
        a.session.view().selected
    })
    .flatten();
    if let Some(r) = selected {
        dispatch(Event::RowMenu(r));
    }
}

/// Keys the launcher takes before the input box sees them. During composition the input method gets the
/// keys: the system then reports them as the process key, and the composition check covers the rest.
fn pre_translate(msg: &MSG) -> bool {
    let h = handles();
    if !history_shown() {
        press(msg, h);
    }
    if msg.hwnd != h.edit {
        return false;
    }
    if history_shown() {
        return pre_translate_history(msg);
    }
    let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
    let (shift, ctrl, alt) = (key_down(VK_SHIFT.0), key_down(VK_CONTROL.0), key_down(VK_MENU.0));
    // 03's REQ-328: a paste key with files on the clipboard attaches them; anything else is the box's, as before.
    // During a composition the input method has the key, untouched. A paste key ends a paste read still out.
    if paste_key(msg.message, msg.wParam.0, shift, ctrl, alt, || composing(h.edit)) {
        if tap::offers_files() {
            start_paste();
            return true;
        }
        with(|a| a.paste.end());
    }
    if msg.message == WM_KEYDOWN && vk == VK_BACK {
        // 03's REQ-330: on an empty box, a fresh Backspace removes what is attached; otherwise the box has it.
        let attached = with(|a| a.session.attachment().is_some()).unwrap_or(false);
        // SAFETY: a plain query on our own control.
        let len = unsafe { GetWindowTextLengthW(h.edit) };
        if backspace_removes(len, attached, composing(h.edit), ctrl || alt, held(msg.lParam)) {
            dispatch(Event::KeyMade { key: Key::Backspace, composing: false, held: false, made: msg.time });
            return true;
        }
        return false;
    }
    match msg.message {
        WM_KEYDOWN => {
            let key = match vk {
                VK_UP => Some(Key::Up),
                VK_DOWN => Some(Key::Down),
                VK_RETURN => Some(Key::Enter),
                VK_ESCAPE => Some(Key::Escape),
                _ => None,
            };
            if let Some(key) = key {
                let composing = composing(h.edit);
                // A repeat of a key held down is never a fresh press; the message's time is when the key was made
                // (03's REQ-311).
                dispatch(Event::KeyMade { key, composing, held: held(msg.lParam), made: msg.time });
                return !composing;
            }
            if vk == VK_APPS {
                row_menu_from_keyboard();
                return true;
            }
            if vk.0 == u16::from(b'M') && key_down(VK_CONTROL.0) && !key_down(VK_SHIFT.0) {
                dispatch(Event::WindowMenu);
                return true;
            }
            false
        }
        WM_KEYUP => vk == VK_APPS,
        WM_SYSKEYDOWN if vk == VK_F10 && key_down(VK_SHIFT.0) => {
            row_menu_from_keyboard();
            true
        }
        WM_SYSKEYUP => vk == VK_F10,
        _ => false,
    }
}

/// Whether a message is a paste key in the box: Ctrl+V, as the character it becomes, or Shift+Insert. The box's
/// menu 粘贴 and a `WM_PASTE` from elsewhere paste text only, as before (the operator's item 8).
fn paste_key(message: u32, wparam: usize, shift: bool, ctrl: bool, alt: bool, composing: impl FnOnce() -> bool) -> bool {
    const CTRL_V: usize = 0x16;
    let key = match message {
        WM_CHAR => wparam == CTRL_V,
        WM_KEYDOWN => wparam == usize::from(VK_INSERT.0) && shift && !ctrl && !alt,
        _ => false,
    };
    // During a composition the input method has the key (01's REQ-54); asked only for a paste key.
    key && !composing()
}

/// Whether a Backspace removes what is attached instead of reaching the box: the box is empty, something is
/// attached, no input method composes, no Ctrl or Alt is down, and the key is a fresh press (the operator's item 5).
fn backspace_removes(len: i32, attached: bool, composing: bool, ctrl_or_alt: bool, held: bool) -> bool {
    len == 0 && attached && !composing && !ctrl_or_alt && !held
}

/// Whether a key-down message repeats a key already down: bit 30 of its `lParam`, the key's previous state.
fn held(lp: LPARAM) -> bool {
    lp.0 & (1 << 30) != 0
}

/// Which of our windows a left press is on, as [`press_of`] tells them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PressedOn {
    /// The launcher window's client area, at this point.
    Client { x: i32, y: i32 },
    /// Anywhere else of ours: the input row outside the input box, the input box, the notice.
    Other,
}

/// A left press on one of our windows, and whether Windows made it a double-click. `None` for any other message.
fn press_of(message: u32, hwnd: HWND, lp: LPARAM, h: Handles) -> Option<(PressedOn, bool)> {
    let double = matches!(message, WM_LBUTTONDBLCLK | WM_NCLBUTTONDBLCLK);
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if hwnd == h.hwnd => {
            Some((PressedOn::Client { x: (lp.0 & 0xFFFF) as u16 as i16 as i32, y: client_y(lp) }, double))
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if hwnd == h.edit || hwnd == h.notice => Some((PressedOn::Other, double)),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if hwnd == h.hwnd => Some((PressedOn::Other, double)),
        _ => None,
    }
}

/// Every left press reaches the session, which voids a confirm step on any press but a fresh one on a choice. A
/// press on a choice takes the capture, so its release comes back here wherever it lands. The message is still
/// delivered.
fn press(msg: &MSG, h: Handles) {
    let Some((on, double)) = press_of(msg.message, msg.hwnd, msg.lParam, h) else { return };
    let spot = match on {
        PressedOn::Client { x, y } => {
            with(|a| a.session.confirm().and(a.session.placement().copied())).flatten().map_or(Spot::Elsewhere, |p| confirm_spot(&p, p.width, x, y))
        }
        PressedOn::Other => Spot::Elsewhere,
    };
    if matches!(spot, Spot::Choice(_)) {
        // SAFETY: capturing the mouse for our own window.
        unsafe {
            let _ = SetCapture(h.hwnd);
        }
    }
    // SAFETY: plain query.
    let double_click_ms = unsafe { GetDoubleClickTime() };
    // The message's time is when the press was made, not when it is handled.
    dispatch(Event::Pressed { spot, double, double_click_ms, made: msg.time });
}

fn refresh_monitors() {
    let now = enumerate_monitors();
    let changed = with(|a| {
        if a.monitors != now {
            a.monitors = now.clone();
            true
        } else {
            false
        }
    })
    .unwrap_or(false);
    if changed {
        let work: Vec<String> = now.infos.iter().map(|m| format!("{:?}", m.work)).collect();
        log(&format!("monitors: changed, work areas {}", work.join(", ")));
        history_dispatch(clip::Event::MonitorsChanged(now.infos.clone()));
        dispatch(Event::MonitorsChanged(now.infos));
    }
}

fn on_hotkey(id: i32) {
    refresh_monitors();
    let mode = if id == HISTORY_HOTKEY_ID { Mode::History } else { Mode::Launcher };
    let shown = with(|a| a.surface.shown()).flatten();
    let visible = shown.is_some();
    // SAFETY: plain query.
    let fg = unsafe { GetForegroundWindow() };
    let focused = match mode {
        // The launcher as 01 built it: any window of FinalTools in front.
        Mode::Launcher => visible && ours(fg),
        // The history: the window itself in front. Another window of FinalTools in front leaves it without the
        // focus, so its hotkey brings it back (CW-13).
        Mode::History => shown == Some(Mode::History) && fg == handles().hwnd,
    };
    trace(|| format!("hotkey: {mode:?} received, window visible {visible}, foreground {}", describe(fg)));
    // The pointer where it was when the hotkey was pressed, not where it is now (WIN-09).
    let pointer = Monitors::pointer_of_message();
    let Some((at, allowed, known)) = with(|a| (a.monitors.place_input(pointer), a.gate.allows_summon(), !a.monitors.infos.is_empty())) else { return };
    if !known {
        log("hotkey: no monitor is known; the window is not shown");
        return;
    }
    // 03: an allowed summon ends a tool; its window goes once the launcher or the history took the foreground.
    let ending = if allowed { (picker::take_for_summon(), info::take_for_summon()) } else { (None, None) };
    surface_step(surface::Event::Hotkey { mode, focused, allowed }, Some(at));
    surface_step(surface::Event::StepEnded, Some(at));
    drop(ending);
}

/// The visible result line under a point of the client area.
fn row_at(y: i32) -> Option<usize> {
    with(|a| {
        let p = a.session.placement()?;
        let v = a.session.view();
        let slot = slot_at(p, y)?;
        if slot >= shown_lines(a) {
            return None;
        }
        v.pick_at_line(v.top + slot)
    })
    .flatten()
}

fn client_y(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32
}

/// Paints the window: the unshown confirm step the frame drew, if any, and whether the whole frame was drawn.
fn paint(hwnd: HWND) -> Painted {
    // SAFETY: plain query.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    if history_shown() {
        let Some((scene, renderer)) = with(|a| (a.history.scene(a.palette, dpi), a.renderer.take())) else { return Painted::default() };
        if let Some(mut r) = renderer {
            if let Some(s) = &scene {
                r.paint_history(hwnd, s);
            }
            with(|a| a.renderer = Some(r));
        }
        return Painted::default();
    }
    let mut rc = RECT::default();
    // SAFETY: plain query on our window; the renderer draws in the same client area.
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let Some((scene, renderer, step, front)) = with(|a| {
        let lines = lines_inside(rc.bottom - rc.top, dpi, shown_lines(a));
        (scene(a, dpi), a.renderer.take(), a.session.confirm_unshown(), a.session.front_unshown(lines))
    }) else {
        return Painted::default();
    };
    let Some(mut r) = renderer else { return Painted { step, front, drawn: false } };
    let drawn = r.paint(hwnd, &scene);
    with(|a| a.renderer = Some(r));
    Painted { step, front, drawn }
}

/// Of the first `shown` result lines, how many lie wholly inside a client area `height_px` high at `dpi`: line k
/// takes `INPUT_HEIGHT_DIP + k * LINE_HEIGHT_DIP` to the next line's top.
fn lines_inside(height_px: i32, dpi: u32, shown: usize) -> usize {
    let height = height_px.max(0) as f32 * 96.0 / dpi.max(1) as f32;
    (0..shown).take_while(|k| (INPUT_HEIGHT_DIP + (*k as u32 + 1) * LINE_HEIGHT_DIP) as f32 <= height).count()
}

fn drain_indexer() {
    let (catalog, checked) = with(|a| {
        let mut catalog = None;
        let mut checked = Vec::new();
        while let Ok(m) = a.from_indexer.try_recv() {
            match m {
                FromIndexer::Catalog(c) => catalog = Some(c),
                FromIndexer::UserItems(list) => checked.push(list),
            }
        }
        (catalog, checked)
    })
    .unwrap_or_default();
    if let Some(c) = catalog {
        with(|a| {
            let keep = icon_keep(&c, &a.session.user().user_items);
            prune_icons(&mut a.icons, &mut a.icons_asked, keep);
        });
        dispatch(Event::CatalogReady(c));
    }
    for list in checked {
        dispatch(Event::UserItemsChecked(list));
    }
}

/// Which entries keep their icons after a catalog replacement: the catalog's entries and the user items. The
/// user items' keys are made once here, so each cached icon is one lookup; this runs on the UI thread.
pub fn icon_keep<'a>(catalog: &'a CatalogSnapshot, user_items: &[UserItem]) -> impl Fn(&EntryKey) -> bool + 'a {
    let users: HashSet<EntryKey> = user_items.iter().map(|u| EntryKey::for_user_item(&u.path)).collect();
    move |k: &EntryKey| catalog.get(k).is_some() || users.contains(k)
}

/// After a catalog replacement: icons of entries that are gone are dropped, and icons that failed are asked
/// for again when next shown.
pub fn prune_icons<V>(icons: &mut HashMap<(EntryKey, u32), Option<V>>, asked: &mut HashSet<(EntryKey, u32)>, keep: impl Fn(&EntryKey) -> bool) {
    let failed: HashSet<(EntryKey, u32)> = icons.iter().filter(|(_, v)| v.is_none()).map(|(k, _)| k.clone()).collect();
    icons.retain(|(k, _), v| v.is_some() && keep(k));
    asked.retain(|k| keep(&k.0) && !failed.contains(k));
}

fn drain_icons() {
    with(|a| {
        while let Ok(r) = a.icon_rx.try_recv() {
            a.icons.insert((r.key, r.px), r.pixels.map(Arc::new));
        }
    });
    // SAFETY: invalidating our own window.
    unsafe {
        let _ = InvalidateRect(Some(handles().hwnd), None, false);
    }
}

fn refresh_palette() {
    let palette = theme::current();
    let changed = with(|a| {
        if a.palette == palette {
            return false;
        }
        a.palette = palette;
        // SAFETY: replacing a brush the app owns.
        unsafe {
            let old = std::mem::replace(&mut a.edit_brush, CreateSolidBrush(palette.background.colorref()));
            let _ = DeleteObject(old.into());
        }
        true
    })
    .unwrap_or(false);
    if changed {
        let h = handles();
        // SAFETY: invalidating our own windows.
        unsafe {
            let _ = InvalidateRect(Some(h.hwnd), None, false);
            let _ = InvalidateRect(Some(h.edit), None, true);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = guarded("window message", || on_message(hwnd, msg, wp, lp)).flatten();
    match handled {
        Some(r) => r,
        // SAFETY: default handling of a message for our window.
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// `Some` when the launcher handled the message itself.
fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let h = handles();
    match msg {
        #[cfg(feature = "desktop-tests")]
        crate::memprobe::WM_MEMPROBE => {
            if let Some(dir) = with(|a| a.store.dir().to_path_buf()) {
                crate::memprobe::write(&dir.join("memprobe.txt"));
            }
            Some(LRESULT(1))
        }
        WM_HOTKEY => {
            on_hotkey(wp.0 as i32);
            Some(LRESULT(0))
        }
        WM_SECOND_INSTANCE => {
            refresh_monitors();
            let pointer = Monitors::pointer_now();
            match with(|a| (!a.monitors.infos.is_empty()).then(|| a.monitors.place_input(pointer))).flatten() {
                Some(at) => {
                    let ending = (picker::take_for_summon(), info::take_for_summon());
                    surface_step(surface::Event::Summon { mode: Mode::Launcher }, Some(at));
                    surface_step(surface::Event::StepEnded, Some(at));
                    drop(ending);
                }
                None => log("second start: no monitor is known; the window is not shown"),
            }
            Some(LRESULT(0))
        }
        WM_ACTIVATE => {
            let inactive = (wp.0 & 0xFFFF) as u32 == WA_INACTIVE;
            let other = HWND(lp.0 as *mut _);
            if inactive {
                trace(|| format!("deactivated: to {}", describe(other)));
            }
            if inactive && !modal_open() && !ours(other) {
                if !history_shown() {
                    dispatch(Event::Deactivated);
                } else if !with(|a| std::mem::take(&mut a.history.hold)).unwrap_or(false) {
                    history_dispatch(clip::Event::Deactivated);
                }
            }
            None
        }
        WM_COMMAND => {
            let code = ((wp.0 >> 16) & 0xFFFF) as u32;
            if code == EN_CHANGE && lp.0 == h.edit.0 as isize && !SUPPRESS.with(|s| s.get()) {
                if history_shown() {
                    history_dispatch(clip::Event::TextChanged(text_of(h.edit)));
                } else {
                    dispatch(Event::TextChanged(text_of(h.edit)));
                }
            }
            Some(LRESULT(0))
        }
        WM_CTLCOLOREDIT => {
            let (palette, brush) = with(|a| (a.palette, a.edit_brush))?;
            let hdc = HDC(wp.0 as *mut _);
            // SAFETY: colouring the device context the control hands us.
            unsafe {
                SetTextColor(hdc, palette.text.colorref());
                SetBkColor(hdc, palette.background.colorref());
            }
            Some(LRESULT(brush.0 as isize))
        }
        WM_NCHITTEST => {
            // The input row outside the input box moves the window (REQ-11).
            let mut pt = POINT { x: (lp.0 & 0xFFFF) as u16 as i16 as i32, y: client_y(lp) };
            // SAFETY: plain conversions on our window.
            let dpi = unsafe {
                let _ = ScreenToClient(hwnd, &mut pt);
                GetDpiForWindow(hwnd).max(96)
            };
            if history_shown() {
                // The input row outside the search box and the chips moves the history window (REQ-257).
                let caption = with(|a| a.history.session.layout().is_some_and(|l| pt.y < l.search_box.bottom && l.chip_at(pt.x, pt.y).is_none()))
                    .unwrap_or(false);
                return Some(LRESULT(if caption { HTCAPTION as isize } else { HTCLIENT as isize }));
            }
            Some(LRESULT(if pt.y < px(dpi, INPUT_HEIGHT_DIP) { HTCAPTION as isize } else { HTCLIENT as isize }))
        }
        WM_NCLBUTTONDBLCLK | WM_NCRBUTTONDOWN | WM_CONTEXTMENU | WM_RBUTTONDOWN => Some(LRESULT(0)),
        // A right-click on a row opens its item menu (REQ-276); anywhere else in the window, the window menu.
        WM_RBUTTONUP if history_shown() => {
            with(|a| a.menu_at_pointer = true);
            match history_row_at(lp) {
                Some(r) => history_dispatch(clip::Event::RowMenu(r)),
                None => history_window_menu(),
            }
            Some(LRESULT(0))
        }
        WM_NCRBUTTONUP if history_shown() => {
            with(|a| a.menu_at_pointer = true);
            history_window_menu();
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN if history_shown() => {
            with(|a| a.history_pressed = true);
            None
        }
        // A double click on a row takes it as Enter does (REQ-276), when its first press was in the history.
        WM_LBUTTONDBLCLK if history_shown() => {
            if with(|a| std::mem::take(&mut a.history_pressed)).unwrap_or(false) {
                if let Some(r) = history_row_at(lp) {
                    history_dispatch(clip::Event::RowDoubleClicked(r));
                }
            }
            Some(LRESULT(0))
        }
        WM_NCRBUTTONUP => {
            with(|a| a.menu_at_pointer = true);
            dispatch(Event::WindowMenu);
            Some(LRESULT(0))
        }
        WM_LBUTTONUP if history_shown() => {
            history_click(lp);
            Some(LRESULT(0))
        }
        WM_MOUSEWHEEL if history_shown() => {
            history_wheel(wp, lp);
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            // SAFETY: releasing a capture a press on a choice took; harmless without one.
            unsafe {
                let _ = ReleaseCapture();
            }
            let confirm = with(|a| a.session.confirm().and(a.session.placement().copied())).flatten();
            match confirm {
                Some(p) => {
                    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
                    dispatch(Event::Released { spot: confirm_spot(&p, p.width, x, client_y(lp)) });
                }
                None => match row_at(client_y(lp)) {
                    Some(r) => dispatch(Event::RowClicked(r)),
                    // The press this release ends opens nothing later.
                    None => dispatch(Event::Released { spot: Spot::Elsewhere }),
                },
            }
            Some(LRESULT(0))
        }
        WM_RBUTTONUP => {
            with(|a| a.menu_at_pointer = true);
            match row_at(client_y(lp)) {
                Some(r) => dispatch(Event::RowMenu(r)),
                None => dispatch(Event::WindowMenu),
            }
            Some(LRESULT(0))
        }
        WM_EXITSIZEMOVE => {
            let mut rc = RECT::default();
            // SAFETY: plain query.
            unsafe {
                let _ = GetWindowRect(hwnd, &mut rc);
            }
            refresh_monitors();
            if let Some(monitor) = with(|a| a.monitors.of_window(hwnd)) {
                let top_left = PointPx { x: rc.left, y: rc.top };
                if history_shown() {
                    history_dispatch(clip::Event::DragEnded { top_left, monitor });
                } else {
                    dispatch(Event::DragEnded { top_left, monitor });
                }
            }
            Some(LRESULT(0))
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xFFFF) as u32;
            if !POSITIONING.with(|c| c.get()) {
                // Dragged onto a monitor with another scale: take the system's size until the drag ends (WIN-03).
                // SAFETY: the system passes a rectangle valid for this message.
                unsafe {
                    let r = *(lp.0 as *const RECT);
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
            set_edit_font(dpi);
            let mut rc = RECT::default();
            // SAFETY: plain query and invalidation on our window.
            unsafe {
                let _ = GetWindowRect(hwnd, &mut rc);
                if history_shown() {
                    if let Some(l) = with(|a| a.history.session.layout()).flatten() {
                        layout_history_edit(&l);
                    }
                } else {
                    layout_edit(rc.right - rc.left, dpi);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            Some(LRESULT(0))
        }
        WM_DISPLAYCHANGE => {
            log("display: changed");
            refresh_monitors();
            None
        }
        WM_SETTINGCHANGE => {
            refresh_monitors();
            refresh_palette();
            None
        }
        WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
            refresh_palette();
            None
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: the paint cycle of our window.
            let painted = unsafe {
                BeginPaint(hwnd, &mut ps);
                let painted = paint(hwnd);
                let _ = EndPaint(hwnd, &ps);
                painted
            };
            report_shown(hwnd, painted);
            Some(LRESULT(0))
        }
        WM_TIMER if wp.0 == FRONT_READ_TIMER => {
            front_read_late();
            Some(LRESULT(0))
        }
        WM_TIMER if wp.0 == STEP_PAINT_TIMER => {
            // SAFETY: our own timer.
            unsafe {
                let _ = KillTimer(Some(hwnd), STEP_PAINT_TIMER);
            }
            show_step();
            Some(LRESULT(0))
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_INDEXER => {
            drain_indexer();
            Some(LRESULT(0))
        }
        WM_ICON => {
            drain_icons();
            Some(LRESULT(0))
        }
        WM_LAUNCHED | WM_SETTINGS | WM_CLIP_SETTINGS | WM_ACTED | WM_ACTION_SETTINGS | WM_PASTED | WM_PREFS | WM_STORE => {
            drain_mailboxes();
            Some(LRESULT(0))
        }
        WM_HISTORY_CHANGED => {
            on_history_changed();
            Some(LRESULT(0))
        }
        WM_HISTORY_WORKER => {
            drain_history_worker();
            Some(LRESULT(0))
        }
        WM_HISTORY_OPS => {
            drain_history_ops();
            Some(LRESULT(0))
        }
        WM_ENGINE_STARTED => {
            with(|a| {
                if let Some(start) = a.engine_start.as_mut() {
                    start.ready = true;
                }
            });
            attach_engine();
            Some(LRESULT(0))
        }
        #[cfg(feature = "desktop-tests")]
        WM_TEST_HOLD => {
            with(|a| a.history.hold = true);
            Some(LRESULT(1))
        }
        #[cfg(feature = "desktop-tests")]
        WM_TEST_FRONT => {
            test_front(wp.0 == 1);
            Some(LRESULT(1))
        }
        #[cfg(feature = "desktop-tests")]
        WM_TEST_WRITE_FAULT => {
            with(|a| a.write_fault.fail_next_at(0));
            Some(LRESULT(1))
        }
        WM_STEP_SHOWN => {
            // SAFETY: plain query; the time of the message being handled.
            let at = unsafe { GetMessageTime() } as u32;
            dispatch(Event::StepShown { step: wp.0 as u64, at });
            Some(LRESULT(0))
        }
        WM_FRONT_SHOWN => {
            // SAFETY: plain query; the time of the message being handled.
            let at = unsafe { GetMessageTime() } as u32;
            dispatch(Event::FrontShown { front: wp.0 as u64, rows: lp.0 as u8, at });
            Some(LRESULT(0))
        }
        WM_FRONT_READ => {
            front_read();
            Some(LRESULT(0))
        }
        #[cfg(feature = "desktop-tests")]
        WM_TEST_SEEN => {
            write_test_state();
            Some(LRESULT(0))
        }
        // The Windows session may end: FinalTools never holds it up.
        WM_QUERYENDSESSION => Some(LRESULT(1)),
        // It ends: the process may be stopped once this returns, so what waits is written now.
        WM_ENDSESSION => {
            if wp.0 != 0 {
                // One wait in all: the data, then the log, within the one limit; nothing before them waits.
                let until = Instant::now() + FLUSH_WITHIN;
                guarded("mailboxes", || drain_for_save(until));
                let flusher = with(|a| a.store.flusher());
                let written = flusher.is_some_and(|f: Flusher| f.flush(until.saturating_duration_since(Instant::now())));
                log(&format!("the Windows session ends; data written: {written}"));
                flush_log(until.saturating_duration_since(Instant::now()));
            }
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            // SAFETY: destroying our own windows on request.
            unsafe {
                let _ = DestroyWindow(h.notice);
                let _ = DestroyWindow(hwnd);
            }
            Some(LRESULT(0))
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            Some(LRESULT(0))
        }
        _ => None,
    }
}

// ------------------------------------------------------------------------------------------------ notice

/// A notice (REQ-05, REQ-74): a small window that does not take the focus, near the bottom of the monitor
/// under the pointer, gone after a few seconds or on a click.
fn show_notice(text: &str) {
    log(&format!("notice: {text}"));
    place_notice(text);
}

/// Shows a notice without logging it.
fn place_notice(text: &str) {
    let h = handles();
    let (mons, font) = match with(|a| {
        a.notice = text.to_string();
        a.placed += 1;
        (a.monitors.clone(), a.font)
    }) {
        Some(v) => v,
        None => return,
    };
    let at = mons.place_input(Monitors::pointer_now());
    let Some(m) = mons.infos.get(at.pointer_monitor).or(mons.infos.first()) else { return };
    let dpi = m.dpi.0;
    let width = px(dpi, 480).min(m.work.width());
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT { left: 0, top: 0, right: width - 2 * px(dpi, 16), bottom: 0 };
    // SAFETY: measuring and showing our own notice window.
    unsafe {
        let hdc = windows::Win32::Graphics::Gdi::GetDC(Some(h.notice));
        let old = SelectObject(hdc, font.into());
        let mut buf = wide.clone();
        DrawTextW(hdc, &mut buf, &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(hdc, old);
        windows::Win32::Graphics::Gdi::ReleaseDC(Some(h.notice), hdc);
        let height = rc.bottom + 2 * px(dpi, 12);
        let x = m.work.left + (m.work.width() - width) / 2;
        let y = m.work.bottom - height - px(dpi, 24);
        // During a pick the notice goes right under the overlay: it never covers it or takes its clicks (03).
        let after = picker::overlay().unwrap_or(HWND_TOPMOST);
        let _ = SetWindowPos(h.notice, Some(after), x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(h.notice), None, true);
        SetTimer(Some(h.notice), NOTICE_TIMER, NOTICE_MS, None);
    }
    write_test_state();
}

/// Begins a hold of notices; false when one is already on, and then the caller releases nothing.
fn hold_notices() -> bool {
    with(|a| {
        if a.held.is_some() {
            return false;
        }
        a.held = Some(Held::new(a.placed));
        true
    })
    .unwrap_or(false)
}

/// Logs a notice as [`show_notice`] does; holds it while a hold is on, and shows it otherwise.
fn hold_or_show(text: &str) {
    log(&format!("notice: {text}"));
    let held = with(|a| match &mut a.held {
        Some(h) => {
            h.push(text.to_string());
            true
        }
        None => false,
    })
    .unwrap_or(false);
    if !held {
        place_notice(text);
    }
}

/// Ends the hold: the notice placed during it, the held ones and `report`, joined on one line, are placed once.
/// Nothing held and no report: nothing new is placed.
fn release_notices(report: Option<&str>) {
    if let Some(text) = with(|a| a.held.take().and_then(|h| h.release(a.placed, &a.notice, report))).flatten() {
        place_notice(&text);
    }
}

unsafe extern "system" fn notice_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = guarded("notice message", || on_notice(hwnd, msg)).flatten();
    match handled {
        Some(r) => r,
        // SAFETY: default handling of a message for our window.
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn hide_notice(hwnd: HWND) {
    log("notice: closed");
    with(|a| a.notice.clear());
    // SAFETY: hiding our own window and stopping its timer.
    unsafe {
        let _ = KillTimer(Some(hwnd), NOTICE_TIMER);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    write_test_state();
}

fn on_notice(hwnd: HWND, msg: u32) -> Option<LRESULT> {
    match msg {
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_TIMER | WM_LBUTTONUP => {
            hide_notice(hwnd);
            Some(LRESULT(0))
        }
        WM_PAINT => {
            let (text, palette, font) = with(|a| (a.notice.clone(), a.palette, a.font))?;
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: the paint cycle of our window with objects the app owns.
            unsafe {
                let dpi = GetDpiForWindow(hwnd).max(96);
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let brush = CreateSolidBrush(palette.background.colorref());
                FillRect(hdc, &rc, brush);
                let _ = DeleteObject(brush.into());
                let old = SelectObject(hdc, font.into());
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, palette.text.colorref());
                let mut r = RECT { left: px(dpi, 16), top: px(dpi, 12), right: rc.right - px(dpi, 16), bottom: rc.bottom - px(dpi, 12) };
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                DrawTextW(hdc, &mut wide, &mut r, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
                SelectObject(hdc, old);
                let _ = EndPaint(hwnd, &ps);
            }
            Some(LRESULT(0))
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        _ => None,
    }
}

// ------------------------------------------------------------------------------------------- test state

/// Test builds only: what the window shows, one fact per line, for the desktop tests to read.
#[cfg(feature = "desktop-tests")]
fn write_test_state() {
    let h = handles();
    // SAFETY: plain queries on our windows.
    let (visible, rect) = unsafe {
        let mut rc = RECT::default();
        let _ = GetWindowRect(h.hwnd, &mut rc);
        (IsWindowVisible(h.hwnd).as_bool(), rc)
    };
    let Some((path, text)) = with(|a| {
        let path = a.state_file.clone()?;
        let v = a.session.view();
        let mut out = String::new();
        // Written only by a desktop-tests build: the desktop tests check it before any input.
        out.push_str("build\tdesktop-tests\n");
        out.push_str(&format!("visible\t{}\n", u8::from(visible)));
        out.push_str(&format!("text\t{}\n", a.session.text()));
        out.push_str(&format!("rect\t{}\t{}\t{}\t{}\n", rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top));
        if let Some(p) = a.session.placement() {
            out.push_str(&format!("placement\t{}\t{}\t{}\t{}\n", p.monitor, p.x, p.y, p.width));
        }
        // 03: what is attached, its count (characters or files), the chip's label, and the age the tap gave it at
        // its summon (`-` for a paste).
        if let Some(at) = a.session.attachment() {
            let (kind, n) = match at {
                Attachment::Text(_) => ("text", at.as_text().map_or(0, |t| t.chars().count())),
                Attachment::Files(p) => ("files", p.len()),
            };
            let age = a.brought_age.map_or("-".to_string(), |ms| ms.to_string());
            out.push_str(&format!("attached\t{kind}\t{n}\t{}\t{age}\n", chip::label(at)));
        }
        // 03: the window in front, its folder or why there is none, and which of its rows a frame displayed.
        if let Some(w) = a.session.front() {
            let folder = match &w.kind {
                WindowKind::FileManager { folder } => file_target(folder.as_deref().map_err(|e| *e)),
                WindowKind::Other => "-".to_string(),
            };
            out.push_str(&format!("front\t{}\t{folder}\n", w.program));
        }
        let [copy, terminal] = a.session.front_shown();
        out.push_str(&format!("front_shown\t{}\t{}\n", u8::from(copy), u8::from(terminal)));
        {
            use std::sync::atomic::Ordering;
            out.push_str(&format!("direct_opens_failed\t{}\n", a.direct_seen.opens_failed.load(Ordering::SeqCst)));
            let owner = match a.direct_seen.owner.load(Ordering::SeqCst) {
                2 => "1",
                1 => "0",
                _ => "-",
            };
            out.push_str(&format!("direct_owner_ok\t{owner}\n"));
        }
        out.push_str(&format!("selected\t{}\n", v.selected.map_or("-".to_string(), |s| s.to_string())));
        out.push_str(&format!("top\t{}\n", v.top));
        for line in &v.lines {
            match line {
                Line::Header(s) => out.push_str(&format!("header\t{s:?}\n")),
                Line::Status(s) => out.push_str(&format!("status\t{s:?}\t{}\n", status_text(*s))),
                Line::Row(r) => {
                    let row = &v.rows[*r];
                    out.push_str(&format!(
                        "row\t{:?}\t{}\t{}\t{}\t{}\n",
                        row.section,
                        row.entry.name.display,
                        row.alias.as_deref().unwrap_or(""),
                        u8::from(row.entry.broken),
                        row.entry.key.as_str()
                    ));
                }
                // 03: one line per action, the second line it shows as its target.
                Line::Action(j) => {
                    let row = &v.actions[*j];
                    let id = match &row.action {
                        Action::Content(c) => c.kind().row().id,
                        Action::Named(n) => n.row().id,
                    };
                    let (target, _) = action_face(&row.action);
                    let target = shown_target(target, a.session.attachment().is_some());
                    out.push_str(&format!("action\t{:?}\t{}\t{id}\t{target}\n", row.section, row.action.display()));
                }
            }
        }
        // The selected pick: which list, and its index there.
        out.push_str(&match v.selected.and_then(|n| v.line_of_pick(n)).map(|l| v.lines[l]) {
            Some(Line::Row(r)) => format!("pick\trow\t{r}\n"),
            Some(Line::Action(j)) => format!("pick\taction\t{j}\n"),
            _ => "pick\t-\n".to_string(),
        });
        for handed in a.recorder.handed() {
            out.push_str(&match handed {
                ft_actions_win::Handed::Address(x) => format!("opened\t{x}\n"),
                ft_actions_win::Handed::Explorer(x) => format!("explorer\t{x}\n"),
                // What a normal build would have locked, slept, signed out, restarted or shut down, by action id.
                ft_actions_win::Handed::Power(p) => {
                    let id = ft_actions_core::registry::NAMED.iter().find(|r| r.action.power() == Some(p)).map_or("?", |r| r.id);
                    format!("ran\t{id}\n")
                }
                // A terminal start that was recorded, not made: preset or custom, the file, the start folder, then
                // each argument.
                ft_actions_win::Handed::Start { exe, args, dir, custom } => {
                    let from = if custom { "custom" } else { "preset" };
                    format!("started\t{from}\t{exe}\t{dir}\t{}\n", args.join("\t"))
                }
                // A screenshot that would have started the snipping tool.
                ft_actions_win::Handed::Snip => "snipped\n".to_string(),
            });
        }
        // 03's tools: window info's values while it is up, and the pick's phase.
        out.push_str(&info::test_lines());
        if let Some(phase) = picker::test_phase() {
            out.push_str(&format!("picker\t{phase}\n"));
        }
        if let Some(c) = a.session.confirm() {
            let choice = match c.choice {
                Choice::Cancel => "cancel",
                Choice::Proceed => "proceed",
            };
            let shown = if a.session.confirm_unshown().is_some() { "unshown" } else { "shown" };
            out.push_str(&format!("confirm\t{}\t{choice}\t{shown}\n", c.action.row().id));
        }
        if let Some(m) = &a.menu_open {
            out.push_str(&format!("menu\t{}\n", m.join("\t")));
        }
        if let Some(d) = &a.dialog_open {
            out.push_str(&format!("dialog\tclear\t{d}\n"));
        }
        if !a.notice.is_empty() {
            out.push_str(&format!("notice\t{}\n", a.notice));
        }
        // The history mode, and the window the focus goes back to (02's REQ-287), so the tests can tell it from
        // the window the system would choose.
        let mode = match a.surface.shown() {
            None => "hidden",
            Some(Mode::Launcher) => "launcher",
            Some(Mode::History) => "history",
        };
        out.push_str(&format!("mode\t{mode}\n"));
        out.push_str(&format!("origin\t{}\n", a.surface.origin().map_or("-".to_string(), |w| (w.0 as isize).to_string())));
        if a.history.session.visible() {
            out.push_str(&a.history.test_lines());
        }
        // What the program runs for each settings group, one line each.
        for (name, v) in [
            ("launcher", ft_prefs_core::groups::Value::Launcher(a.session.settings().clone())),
            ("clipboard", ft_prefs_core::groups::Value::Clipboard(a.clip)),
            ("actions", ft_prefs_core::groups::Value::Actions(a.session.action_settings().clone())),
            ("preferences", ft_prefs_core::groups::Value::Preferences(a.prefs.clone())),
        ] {
            out.push_str(&format!("settings\t{name}\t{}\n", v.compact()));
        }
        out.push_str(&format!("catalog\t{}\t{}\n", a.session.catalog().entries.len(), u8::from(a.session.catalog().all_scanned())));
        Some((path, out))
    })
    .flatten() else {
        return;
    };
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

#[cfg(not(feature = "desktop-tests"))]
fn write_test_state() {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// What the action thread asked for, in order.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Asked {
        Flush,
        Power(Power),
    }

    /// A system that records what it is asked and does nothing.
    struct Ledger(Arc<Mutex<Vec<Asked>>>);

    impl System for Ledger {
        fn home(&self) -> Option<String> {
            None
        }
        fn variable(&self, _: &str) -> Option<String> {
            None
        }
        fn kind(&self, _: &std::path::Path) -> Option<ft_actions_win::Kind> {
            None
        }
        fn open_address(&self, _: &str) -> ActionOutcome {
            ActionOutcome::Done
        }
        fn open_folder(&self, _: &std::path::Path) -> ActionOutcome {
            ActionOutcome::Done
        }
        fn select_in_folder(&self, _: &std::path::Path) -> ActionOutcome {
            ActionOutcome::Done
        }
        fn select_in_explorer(&self, _: &std::path::Path) -> ActionOutcome {
            ActionOutcome::Done
        }
        fn power(&self, p: Power) -> ActionOutcome {
            self.0.lock().unwrap().push(Asked::Power(p));
            ActionOutcome::Done
        }
    }

    /// Runs `n` with a flush that answers `written`, and what was asked, in order.
    fn run_logged(n: Named, written: bool) -> (ActionOutcome, Vec<Asked>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let system = Ledger(asked.clone());
        let outcome = run_action(&Action::Named(n), &system, || {
            asked.lock().unwrap().push(Asked::Flush);
            written
        });
        let asked = asked.lock().unwrap().clone();
        (outcome, asked)
    }

    /// Review note: sign out, restart and shut down put the data on disk before the power request; lock and sleep
    /// do not wait for it.
    #[test]
    fn a_session_ending_action_flushes_before_it_asks_for_power() {
        for (n, p) in [(Named::SignOut, Power::SignOut), (Named::Restart, Power::Restart), (Named::ShutDown, Power::ShutDown)] {
            assert_eq!(run_logged(n, true), (ActionOutcome::Done, vec![Asked::Flush, Asked::Power(p)]), "{n:?}");
        }
        for (n, p) in [(Named::Lock, Power::Lock), (Named::Sleep, Power::Sleep)] {
            assert_eq!(run_logged(n, true), (ActionOutcome::Done, vec![Asked::Power(p)]), "{n:?}");
        }
    }

    /// Review note: a flush that fails, in time or at all, stops the action before any power request.
    #[test]
    fn a_failed_flush_asks_for_no_power() {
        for n in [Named::SignOut, Named::Restart, Named::ShutDown] {
            assert_eq!(run_logged(n, false), (ActionOutcome::Failed(Failure::Unsaved), vec![Asked::Flush]), "{n:?}");
        }
    }

    /// Review B2: a step is reported shown only after a frame that drew it was drawn whole and composed, and only
    /// once; a failed frame reports nothing, so the step stays unshown and cannot be chosen.
    #[test]
    fn only_a_drawn_frame_reports_the_step_shown() {
        assert_eq!(step_to_report(Some(4), true, true, None), Some(4), "drawn and composed");
        assert_eq!(step_to_report(Some(4), true, true, Some(3)), Some(4), "an earlier step was reported");
        assert_eq!(step_to_report(Some(4), false, true, None), None, "the frame failed");
        assert_eq!(step_to_report(Some(4), true, false, None), None, "not composed");
        assert_eq!(step_to_report(Some(4), true, true, Some(4)), None, "reported already");
        assert_eq!(step_to_report(None, true, true, None), None, "no step drawn");
    }

    /// The step's lines come from the one rule that decides whether it fits.
    #[test]
    fn the_step_draws_the_lines_the_room_rule_counts() {
        assert_eq!((CONFIRM_LINES, CANCEL_LINE, PROCEED_LINE), (3, 1, 2));
    }

    #[test]
    fn the_no_room_notice_names_the_action() {
        for n in [Named::SignOut, Named::Restart, Named::ShutDown, Named::ClearUsageHistory] {
            let text = notice_text(&Notice::NoRoomToConfirm(n));
            assert!(text.contains(&format!("「{}」", n.row().display)) && text.contains("没有执行"), "{text}");
        }
    }

    /// Amendment 4's guards, one at a time: each alone keeps the focus where it is.
    #[test]
    fn a_failed_action_gives_the_focus_back_only_when_every_guard_holds() {
        assert!(gives_focus_back(3, 3, true, true), "nothing shown since, hidden, the window exists");
        assert!(!gives_focus_back(3, 4, true, true), "the surface was shown since");
        assert!(!gives_focus_back(3, 3, false, true), "the surface shows now");
        assert!(!gives_focus_back(3, 3, true, false), "the window is gone");
    }

    /// Finding 3: a showing of the history counts as one of the launcher does, so an action that started before
    /// either gives no focus back once it has hidden again. Hiding and the hotkey count for nothing.
    #[test]
    fn every_showing_of_the_surface_counts_in_either_mode() {
        for mode in [Mode::Launcher, Mode::History] {
            assert!(is_showing(&surface::Event::Shown { mode, foreground: Foreground::None }), "{mode:?} shown");
            assert!(!is_showing(&surface::Event::Hidden { mode, restore: true }), "{mode:?} hidden");
            assert!(!is_showing(&surface::Event::Hotkey { mode, focused: false, allowed: true }), "{mode:?} hotkey");
            assert!(!is_showing(&surface::Event::Summon { mode }), "{mode:?} summon");
        }
        assert!(!is_showing(&surface::Event::StepEnded));
    }

    /// Bit 30 of a key-down's `lParam` is the key's previous state: set on every auto-repeat, clear on a fresh press.
    #[test]
    fn held_reads_the_previous_state_bit() {
        assert!(!held(LPARAM(0x001C_0001)), "a fresh Enter");
        assert!(held(LPARAM(0x401C_0001)), "its repeat");
        assert!(held(LPARAM(0x4000_0000)));
        assert!(!held(LPARAM(0x8000_0000_u32 as i32 as isize)), "the transition bit alone");
    }

    fn handles_for_test() -> Handles {
        Handles { hwnd: HWND(0x10 as *mut _), edit: HWND(0x20 as *mut _), notice: HWND(0x30 as *mut _) }
    }

    /// Every left press on one of our windows is a press, flagged double when Windows made it a double-click; the
    /// client area keeps its signed point; anything else is not a press.
    #[test]
    fn press_of_maps_every_window_and_button() {
        let h = handles_for_test();
        let other = HWND(0x90 as *mut _);
        let at = LPARAM(((-3i16 as u16 as isize) << 16) | (-5i16 as u16 as isize));
        assert_eq!(press_of(WM_LBUTTONDOWN, h.hwnd, at, h), Some((PressedOn::Client { x: -5, y: -3 }, false)));
        assert_eq!(press_of(WM_LBUTTONDBLCLK, h.hwnd, LPARAM((70 << 16) | 20), h), Some((PressedOn::Client { x: 20, y: 70 }, true)));
        for (message, double) in [(WM_LBUTTONDOWN, false), (WM_LBUTTONDBLCLK, true)] {
            assert_eq!(press_of(message, h.edit, LPARAM(0), h), Some((PressedOn::Other, double)), "the input box");
            assert_eq!(press_of(message, h.notice, LPARAM(0), h), Some((PressedOn::Other, double)), "the notice");
            assert_eq!(press_of(message, other, LPARAM(0), h), None, "not ours");
        }
        assert_eq!(press_of(WM_NCLBUTTONDOWN, h.hwnd, LPARAM(0), h), Some((PressedOn::Other, false)), "the input row");
        assert_eq!(press_of(WM_NCLBUTTONDBLCLK, h.hwnd, LPARAM(0), h), Some((PressedOn::Other, true)));
        assert_eq!(press_of(WM_NCLBUTTONDOWN, h.edit, LPARAM(0), h), None);
        for message in [WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONDBLCLK, WM_MBUTTONDOWN, WM_NCRBUTTONDOWN, WM_KEYDOWN, WM_MOUSEMOVE] {
            assert_eq!(press_of(message, h.hwnd, LPARAM(0), h), None, "{message:#x}");
        }
    }

    /// A choice is exactly the rectangle its line is drawn in: one pixel outside any edge is elsewhere.
    #[test]
    fn a_choice_is_its_drawn_rectangle() {
        use ft_launcher_core::placement::{Dpi, Placement, SURFACE};
        for dpi in [96, 144] {
            let width = Dpi(dpi).px(SURFACE.width_dip);
            let p = Placement { surface: SURFACE, monitor: 0, dpi: Dpi(dpi), x: 0, y: 0, width, max_height: 2_000, max_lines: SURFACE.max_lines, new_remembered: None };
            for (line, choice) in [(CANCEL_LINE, Choice::Cancel), (PROCEED_LINE, Choice::Proceed)] {
                let (top, bottom) = slot_rect(&p, line);
                let mid = (top + bottom) / 2;
                let inside = Spot::Choice(choice);
                for (x, y) in [(0, top), (width - 1, top), (0, bottom - 1), (width - 1, bottom - 1), (width / 2, mid)] {
                    assert_eq!(confirm_spot(&p, width, x, y), inside, "{dpi} {choice:?} ({x}, {y})");
                }
                for (x, y) in [(-1, mid), (width, mid)] {
                    assert_eq!(confirm_spot(&p, width, x, y), Spot::Elsewhere, "{dpi} {choice:?} ({x}, {y})");
                }
                let above = if line == CANCEL_LINE { Spot::Elsewhere } else { Spot::Choice(Choice::Cancel) };
                let below = if line == PROCEED_LINE { Spot::Elsewhere } else { Spot::Choice(Choice::Proceed) };
                assert_eq!(confirm_spot(&p, width, width / 2, top - 1), above, "{dpi} {choice:?} above");
                assert_eq!(confirm_spot(&p, width, width / 2, bottom), below, "{dpi} {choice:?} below");
            }
            assert_eq!(confirm_spot(&p, width, 10, -1), Spot::Elsewhere, "above the window");
            assert_eq!(confirm_spot(&p, width, i32::MIN, i32::MIN), Spot::Elsewhere);
        }
    }

    /// Every way a named action can fail has its own notice, naming the action.
    #[test]
    fn every_named_failure_has_a_notice() {
        use ft_actions_core::registry::NAMED;
        for r in NAMED.iter() {
            let texts: Vec<String> =
                [Failure::Unsupported, Failure::Unsaved, Failure::DevelopmentBuild, Failure::Refused].iter().map(|f| action_failed_text(&Action::Named(r.action), *f)).collect();
            for t in &texts {
                assert!(t.contains(r.display), "{t}");
            }
            let mut unique = texts.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), texts.len(), "{texts:?}");
            assert_eq!(action_failed_text(&Action::Named(r.action), Failure::Missing), texts[3], "missing reads as refused");
        }
    }

    /// 03's REQ-307 for the tools: each failure of its own has its own text, naming the tool, and the colour's
    /// notice holds the value picked.
    #[test]
    fn each_tool_failure_has_its_own_text() {
        let cases = [
            (Named::Screenshot, Failure::NotInstalled),
            (Named::Screenshot, Failure::Disabled),
            (Named::WindowInfo, Failure::NoWindow),
            (Named::WindowInfo, Failure::NoFocus),
            (Named::ColorPicker, Failure::Unsupported),
            (Named::ColorPicker, Failure::NoFocus),
            (Named::ColorPicker, Failure::ClipboardBusy),
            (Named::ColorPicker, Failure::ClipboardEmptied),
            (Named::ColorPicker, Failure::ClipboardLate),
            (Named::ColorPicker, Failure::TooLate),
        ];
        let texts: Vec<String> = cases.iter().map(|(n, f)| action_failed_text(&Action::Named(*n), *f)).collect();
        let refused: Vec<String> = cases.iter().map(|(n, _)| action_failed_text(&Action::Named(*n), Failure::Refused)).collect();
        for (((n, f), t), r) in cases.iter().zip(&texts).zip(&refused) {
            assert_ne!(t, r, "{n:?} {f:?} has a text of its own");
        }
        let mut unique = texts.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), texts.len(), "{texts:?}");
        for (t, n) in texts.iter().zip(cases.iter().map(|(n, _)| n)) {
            let named = match n {
                Named::Screenshot => "截图",
                Named::WindowInfo => "窗口信息",
                _ => "颜色值",
            };
            assert!(t.contains(named) || t.contains(n.row().display), "{t}");
        }
        assert_eq!(notice_text(&Notice::ColorCopied(Rgb(0x1E, 0x90, 0xFF))), "已复制颜色值 #1E90FF");
    }

    /// The confirm step says what will happen for each of the four that ask, and draws Cancel, then the action.
    #[test]
    fn the_confirm_step_names_what_will_happen() {
        use ft_actions_core::registry::NAMED;
        for r in NAMED.iter().filter(|r| r.confirm) {
            let prompt = confirm_prompt(r.action);
            assert!(prompt.starts_with(r.display), "{prompt}");
            for (choice, selected) in [(Choice::Cancel, [true, false]), (Choice::Proceed, [false, true])] {
                let lines = confirm_scene(Confirm { action: r.action, choice });
                assert_eq!(lines.len(), CONFIRM_LINES);
                assert_eq!(lines[0], SceneLine::Status(prompt.to_string()));
                let SceneLine::Action { selected: cancel, name, .. } = &lines[CANCEL_LINE] else { panic!("{lines:?}") };
                assert_eq!((name.text.as_str(), *cancel), ("取消", selected[0]));
                let SceneLine::Action { selected: proceed, name, .. } = &lines[PROCEED_LINE] else { panic!("{lines:?}") };
                assert_eq!((name.text.as_str(), *proceed), (r.display, selected[1]));
            }
        }
    }

    /// A named row found by another lookup name shows that name under it, marked; found by its own name, its English
    /// name, unmarked.
    #[test]
    fn a_named_row_shows_the_name_it_was_found_by() {
        let row = |matched: Option<&str>, highlights: Vec<u32>| ActionRow {
            action: Action::Named(Named::Restart),
            section: Section::Results,
            highlights,
            matched: matched.map(Into::into),
        };
        let (name, second, glyph) = action_text(&row(Some("Reboot"), vec![0, 1]));
        assert_eq!((name.text.as_str(), name.marks.as_slice()), ("重启", &[][..]));
        assert_eq!((second.text.as_str(), second.marks.as_slice()), ("Reboot", &[0, 1][..]));
        assert_eq!(glyph, named_glyph(Named::Restart));
        let (name, second, _) = action_text(&row(None, vec![0]));
        assert_eq!((name.text.as_str(), name.marks.as_slice()), ("重启", &[0][..]));
        assert_eq!((second.text.as_str(), second.marks.as_slice()), ("Restart", &[][..]));
    }

    /// A configured engine's name is the user's text too: the failure notice clips it as it clips an address.
    #[test]
    fn a_web_search_failure_clips_the_engine_name() {
        use ft_actions_core::content::Context;
        use ft_actions_core::offer::{offer, Offer};
        let search = |name: &str| {
            let json = format!(r#"{{ "v": 1, "data": {{ "engines": [ {{ "name": "{name}", "template": "https://example.com/?q={{q}}", "enabled": true }} ] }} }}"#);
            let settings = ft_actions_core::settings::decode(&json).expect("valid settings");
            let Offer::Query { after, .. } = offer(&Context { attached: None, typed: "abc", window: None }, &settings) else { panic!("a query") };
            Action::Content(after.into_iter().next().expect("one web search"))
        };
        assert_eq!(action_failed_text(&search("必应"), Failure::Refused), "无法打开「用必应搜索」：系统没有可用的默认浏览器，或拒绝了打开。");
        let text = action_failed_text(&search(&"长".repeat(100)), Failure::Refused);
        let quoted = text.split(['「', '」']).nth(1).expect("a quoted name");
        assert_eq!(quoted.chars().count(), 61, "60 characters and the ellipsis: {text}");
        assert!(quoted.starts_with("用长长") && quoted.ends_with("长…"), "{text}");
    }

    /// A shown session, as at a summon, and two settings changes, each of which a shown window would be redrawn for.
    fn shown_session() -> (Session, Vec<Event>) {
        use ft_launcher_core::catalog::{CatalogBuilder, ScanOutcome, SOURCES};
        use ft_launcher_core::placement::{Dpi, MonitorInfo, RectPx};
        let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
        let monitors = vec![MonitorInfo { primary: true, bounds: b, work: RectPx { bottom: 1032, ..b }, dpi: Dpi(96) }];
        let mut s = Session::with_actions(Default::default(), Default::default(), monitors, ActionSettings::default());
        let mut catalog = CatalogBuilder::new();
        for src in SOURCES {
            catalog.apply(src, ScanOutcome::Ok(Vec::new()));
        }
        s.handle(1, Event::CatalogReady(Arc::new(catalog.build())));
        s.handle(2, Event::Hotkey { focused: false, at: PlaceInput { pointer_monitor: 0, foreground_monitor: 0 } });
        let changed = |limit: u16, show_recents: bool| {
            let mut settings = s.settings().clone();
            settings.recents_limit = limit;
            settings.show_recents = show_recents;
            Event::SettingsChanged(settings)
        };
        let events = vec![changed(3, !s.settings().show_recents), changed(4, s.settings().show_recents)];
        (s, events)
    }

    /// Review B4: the end-of-session drain applies the saves only. The same events handed to the session as
    /// `dispatch` hands them ask for more, a paint among it; the drain keeps none of it.
    #[test]
    fn the_end_of_session_drain_requests_no_paint() {
        let (mut raw, events) = shown_session();
        let asked: Vec<Effect> = events.iter().flat_map(|e| raw.handle(10, e.clone())).collect();
        assert!(asked.iter().any(|e| !matches!(e, Effect::SaveSettings | Effect::SaveUserData)), "the events ask for more than saves: {asked:?}");
        let (mut s, events) = shown_session();
        let (saves, stopped) = drain_effects(&mut s, 10, events, || false);
        assert_eq!(saves, vec![Effect::SaveSettings]);
        assert!(!stopped);
        assert_eq!(s.settings().recents_limit, 4, "every event applied");
    }

    /// Review B4: the deadline is asked before each event; once it has passed, the rest are left and the drain says
    /// it stopped. Passed at the start, nothing is applied.
    #[test]
    fn the_end_of_session_drain_stops_at_the_deadline() {
        let (mut s, events) = shown_session();
        let before = s.settings().recents_limit;
        let mut asked = 0;
        let (saves, stopped) = drain_effects(&mut s, 10, events, || {
            asked += 1;
            asked > 1
        });
        assert!(stopped);
        assert_eq!((saves, s.settings().recents_limit), (vec![Effect::SaveSettings], 3), "the first only");
        let (mut s, events) = shown_session();
        let (saves, stopped) = drain_effects(&mut s, 10, events, || true);
        assert!(stopped && saves.is_empty());
        assert_eq!(s.settings().recents_limit, before, "nothing applied");
    }

    /// Settings equal to the session's are not handed on: nothing to save.
    #[test]
    fn the_end_of_session_drain_skips_equal_settings() {
        let (mut s, _) = shown_session();
        let same = Event::SettingsChanged(s.settings().clone());
        assert_eq!(drain_effects(&mut s, 10, vec![same], || false), (vec![], false));
    }

    // ---- 03's attached content (PR 4) ------------------------------------------------------------------------

    /// REQ-328: Ctrl+V (as the character it becomes) and Shift+Insert are paste keys; nothing else is.
    #[test]
    fn paste_keys_are_ctrl_v_and_shift_insert_only() {
        let no = || false;
        let ins = usize::from(VK_INSERT.0);
        assert!(paste_key(WM_CHAR, 0x16, false, true, false, no));
        assert!(paste_key(WM_KEYDOWN, ins, true, false, false, no));
        assert!(!paste_key(WM_KEYDOWN, ins, false, false, false, no), "Insert alone");
        assert!(!paste_key(WM_KEYDOWN, ins, true, true, false, no), "Ctrl+Shift+Insert");
        assert!(!paste_key(WM_KEYDOWN, ins, true, false, true, no), "Alt+Shift+Insert");
        assert!(!paste_key(WM_CHAR, usize::from(b'v'), false, false, false, no));
        assert!(!paste_key(WM_KEYDOWN, usize::from(b'V'), false, true, false, no), "the key-down: its character is the paste");
        assert!(!paste_key(WM_PASTE, 0, false, false, false, no), "a WM_PASTE pastes text only");
    }

    /// 01's REQ-54 for 03's REQ-328: a paste key while an input method composes goes to the box untouched, as on
    /// `main`; the composition is asked only for a paste key.
    #[test]
    fn a_paste_key_during_a_composition_is_the_input_methods() {
        let ins = usize::from(VK_INSERT.0);
        assert!(!paste_key(WM_CHAR, 0x16, false, true, false, || true));
        assert!(!paste_key(WM_KEYDOWN, ins, true, false, false, || true));
        assert!(paste_key(WM_KEYDOWN, ins, true, false, false, || false));
        assert!(!paste_key(WM_CHAR, usize::from(b'a'), false, false, false, || panic!("asked for a key that is no paste key")));
    }

    /// SAFE-303: the chip, cut from what is attached, prints its label's length, never the label.
    #[test]
    fn the_chips_debug_names_no_content() {
        let chip = Chip { label: "s3cret label".into(), left: 1.0, top: 2.0, width: 3.0, height: 4.0 };
        let printed = format!("{chip:?}");
        assert!(!printed.contains("s3cret") && printed.contains("label_chars: 12"), "{printed}");
    }

    /// REQ-330 and the operator's item 5: only a fresh, plain Backspace on an empty box with something attached.
    #[test]
    fn backspace_removes_only_on_an_empty_box() {
        assert!(backspace_removes(0, true, false, false, false));
        assert!(!backspace_removes(1, true, false, false, false), "text in the box");
        assert!(!backspace_removes(0, false, false, false, false), "nothing attached");
        assert!(!backspace_removes(0, true, true, false, false), "an input method composes");
        assert!(!backspace_removes(0, true, false, true, false), "Ctrl or Alt");
        assert!(!backspace_removes(0, true, false, false, true), "held");
    }

    /// REQ-329: the chip never takes more than half the input row, nor more than its widest; a label that leaves it
    /// no room for itself gives no chip.
    #[test]
    fn chip_room_leaves_the_edit_at_least_half_the_row() {
        for row in [100.0, 300.0, 568.0, 1200.0] {
            for label in [0.0, 20.0, 90.0, 400.0] {
                let room = chip_room(label, row);
                assert!(room <= row / 2.0, "row {row}, label {label}: {room}");
                assert!(room <= CHIP_MAX_DIP + CHIP_GAP_DIP);
            }
        }
        assert_eq!(chip_room(40.0, 568.0), 40.0 + 2.0 * CHIP_PAD + CHIP_GAP_DIP);
        assert_eq!(chip_room(400.0, 568.0), CHIP_MAX_DIP + CHIP_GAP_DIP);
        assert_eq!(chip_room(40.0, 2.0 * (2.0 * CHIP_PAD + CHIP_GAP_DIP)), 0.0, "no room for the chip itself");
    }

    /// With no chip the input box is where it was before PR 4, at every scale.
    #[test]
    fn without_a_chip_the_edit_rect_is_mains() {
        for dpi in [96, 120, 144, 192] {
            let width = 600 * dpi as i32 / 96;
            let main = (px(dpi, EDIT_LEFT), px(dpi, EDIT_TOP), width - 2 * px(dpi, EDIT_LEFT), px(dpi, EDIT_HEIGHT));
            assert_eq!(edit_rect(width, dpi, 0), main, "dpi {dpi}");
            let (x, _, w, _) = edit_rect(width, dpi, 50);
            assert_eq!((x, w), (main.0 + 50, main.2 - 50));
        }
    }

    /// An attached text with line breaks shows on one line, cut short; a typed target shows as typed.
    #[test]
    fn an_attached_web_search_shows_one_line() {
        assert_eq!(shown_target("first
 second	third".into(), true), "first second third");
        let long = "x".repeat(TARGET_CHARS + 5);
        let shown = shown_target(long.clone(), true);
        assert_eq!(shown.chars().count(), TARGET_CHARS + 1);
        assert!(shown.ends_with('…'));
        assert_eq!(shown_target("a  b".into(), false), "a  b", "typed text unchanged");
        assert_eq!(shown_target(long.clone(), false), long);
    }

    /// The failure notice of an action run on what was attached names its kind and engine, never a target.
    #[test]
    fn attached_failure_text_names_no_target() {
        let t = notice_text(&Notice::AttachedFailed { kind: ContentKind::WebSearch, engine: Some("必应".into()), failure: Failure::Refused });
        assert_eq!(t, "无法用必应搜索附带的文字：系统没有可用的默认浏览器，或拒绝了打开。");
        for kind in [ContentKind::OpenUrl, ContentKind::GoToPath, ContentKind::WebSearch, ContentKind::CopyPath, ContentKind::OpenInTerminal] {
            for failure in [Failure::Missing, Failure::Refused] {
                let t = attached_failed_text(kind, None, failure);
                assert!(t.contains("附带") || t.contains(kind.row().display), "{t}");
                assert!(!t.contains("「」"), "{t}");
            }
        }
        assert_eq!(status_text(Status::NoActions), "没有适用于附带内容的动作；输入名称可照常搜索");
    }

    /// Front rows are reported shown only after a frame that drew them was drawn whole and composed, and each
    /// `(generation, rows)` pair only once.
    #[test]
    fn front_to_report_needs_a_drawn_composed_frame() {
        assert_eq!(front_to_report(Some((2, 0b11)), true, true, None), Some((2, 0b11)), "drawn and composed");
        assert_eq!(front_to_report(Some((2, 0b11)), false, true, None), None, "the frame failed");
        assert_eq!(front_to_report(Some((2, 0b11)), true, false, None), None, "not composed");
        assert_eq!(front_to_report(Some((2, 0b11)), true, true, Some((2, 0b11))), None, "reported already");
        assert_eq!(front_to_report(Some((2, 0b10)), true, true, Some((2, 0b01))), Some((2, 0b10)), "another row");
        assert_eq!(front_to_report(Some((3, 0b01)), true, true, Some((2, 0b01))), Some((3, 0b01)), "a new generation");
        assert_eq!(front_to_report(None, true, true, None), None, "no front row drawn");
    }

    /// Only lines wholly inside the client area count as shown: a short area lowers the count.
    #[test]
    fn lines_inside_the_client_height() {
        let full = (INPUT_HEIGHT_DIP + 3 * LINE_HEIGHT_DIP) as i32;
        assert_eq!(lines_inside(full, 96, 3), 3);
        assert_eq!(lines_inside(full, 96, 2), 2, "never more than the scene's lines");
        assert_eq!(lines_inside(full - 1, 96, 3), 2, "the last line cut by one pixel");
        assert_eq!(lines_inside(full * 2, 192, 3), 3, "the same height at 200 %");
        assert_eq!(lines_inside(full * 2 - 1, 192, 3), 2);
        assert_eq!(lines_inside(INPUT_HEIGHT_DIP as i32, 96, 3), 0);
        assert_eq!(lines_inside(0, 96, 3), 0);
    }

    /// Every way copy path or open in terminal can fail has its own notice, with none of the path in it.
    #[test]
    fn every_file_action_failure_has_its_own_notice() {
        let failures = [
            Failure::NoFolder,
            Failure::SeveralTabs,
            Failure::NoAnswer,
            Failure::Gone,
            Failure::Missing,
            Failure::NotInstalled,
            Failure::CommandRefused,
            Failure::TooLong,
            Failure::Semicolon,
            Failure::Unsupported,
            Failure::ClipboardBusy,
            Failure::ClipboardEmptied,
            Failure::ClipboardLate,
            Failure::TooLate,
            Failure::Refused,
        ];
        let texts: Vec<String> = failures.iter().map(|f| file_failed_text(ContentKind::OpenInTerminal, *f)).collect();
        let mut unique = texts.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), texts.len(), "{texts:?}");
        let copy = |f| file_failed_text(ContentKind::CopyPath, f);
        assert_eq!(copy(Failure::TooLate), "没有执行「复制路径」：已超时或已重新呼出。");
        assert_eq!(copy(Failure::ClipboardBusy), "剪贴板被其他程序占用，没有复制。");
        assert_eq!(copy(Failure::ClipboardLate), "复制路径没有及时完成，剪贴板可能稍后改变。");
        assert_eq!(copy(Failure::ClipboardEmptied), "复制路径没有完成，剪贴板已被清空。");
        assert_eq!(file_failed_text(ContentKind::OpenInTerminal, Failure::Semicolon), "文件夹名含有「;」，Windows Terminal 无法在此打开。");
        assert_eq!(copy(Failure::SeveralTabs), "无法复制路径：这个文件资源管理器窗口打开了多个标签页，无法识别当前是哪一个。");
        assert_eq!(
            file_failed_text(ContentKind::OpenInTerminal, Failure::SeveralTabs),
            "无法在终端打开：这个文件资源管理器窗口打开了多个标签页，无法识别当前是哪一个。"
        );
        assert_eq!(file_target(Err(Unread::NoPath)), "此位置没有文件夹路径");
        assert_eq!(file_target(Err(Unread::SeveralTabs)), "打开了多个标签页");
        assert_eq!(file_target(Err(Unread::NoAnswer)), "文件资源管理器没有响应");
        assert_eq!(file_target(Err(Unread::Gone)), "窗口已关闭");
        let long: String = "长".repeat(300);
        assert_eq!(shown_target(long, true).chars().count(), TARGET_CHARS + 1, "cut at 200, with an ellipsis");
    }

    /// Every hotkey the bad-form guard can name, over every code and modifier set: both texts stay on one line, so the
    /// notice line of the test state holds them whole (sketch 5.4).
    #[test]
    fn bad_form_texts_are_one_line() {
        for virtual_key in 0..=u16::MAX {
            for m in 0..16u8 {
                let hk = Hotkey { ctrl: m & 1 != 0, alt: m & 2 != 0, shift: m & 4 != 0, win: m & 8 != 0, virtual_key };
                for text in [launcher_bad_form_text(hk), history_bad_form_text(hk)] {
                    assert!(!text.contains(['\n', '\r', '\t']), "{text:?}");
                    assert!(text.contains(&hotkey_text(hk)));
                }
            }
        }
    }
}
