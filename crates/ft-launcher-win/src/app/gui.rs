//! The input window drawn by GPUI (`ft-ui`), as the app sees it.
//!
//! GPUI owns the thread's message loop, and it takes key presses for its windows in that loop only, before they
//! are dispatched. This program's own windows (the hidden one that receives hotkeys, the tray and the mailboxes,
//! and the Win32 windows not yet redrawn) need their own loop's steps before a dispatch. So two loops share the
//! thread: GPUI's runs while a GPUI window has the keyboard focus, and this program's own loop runs inside one
//! message of it at every other time ([`WM_OWN_LOOP`]). No hook is installed and no second thread runs.
//!
//! GPUI's state is never touched from inside one of its own callbacks: what the window tells the app is queued and
//! handled in a message of the app's own window ([`WM_UI`]), and what the app tells the window is left for its next
//! frame.

use std::collections::VecDeque;
use std::rc::Rc;

use ft_ui::input_window::{self as ui, InputEvent, InputHandle, InputHost};
use ft_ui::picture::Picture;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;

use super::*;

/// The input window told the app something: the events wait in this thread's queue.
pub(super) const WM_UI: u32 = WM_APP + 27;
/// Run this program's own message loop until a GPUI window has the keyboard focus.
pub(super) const WM_OWN_LOOP: u32 = WM_APP + 28;
/// The class GPUI registers for its windows (`gpui_platform_windows` 0.3.0, `window.rs`).
const GPUI_CLASS: &str = "Zed::Window";

/// A summon kept for later: the message, and when and where it was made.
#[derive(Clone, Copy)]
struct Held {
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    time: u32,
    at: POINT,
}

thread_local! {
    static INPUT: RefCell<Option<InputHandle>> = const { RefCell::new(None) };
    /// What the window told, with the time of the message it was told in.
    static EVENTS: RefCell<VecDeque<(InputEvent, u32)>> = const { RefCell::new(VecDeque::new()) };
    /// The scene drawn last: drawn again when a frame is asked for while the app state is in use.
    static LAST_SCENE: RefCell<ui::Scene> = RefCell::new(ui::Scene::default());
    /// The palette for the window, kept until the window exists.
    static PALETTE: Cell<Option<ft_prefs_core::palette::Palette>> = const { Cell::new(None) };
    /// GPUI's own procedure of the input window, which ours stands in front of.
    static GPUI_PROC: Cell<WNDPROC> = const { Cell::new(None) };
    /// The own loop runs; one was asked for and its message is still queued.
    static OWN_LOOP: Cell<bool> = const { Cell::new(false) };
    static OWN_LOOP_ASKED: Cell<bool> = const { Cell::new(false) };
    /// While the app itself places the window: the rectangle it asked for, which a DPI change then takes instead of
    /// the system's suggestion.
    static PLACING: Cell<Option<RECT>> = const { Cell::new(None) };
    /// A summon being timed: its number, the time of its message (when the key was pressed, to the system's tick), and
    /// the moment its message was taken.
    static SUMMON: Cell<Option<(u64, u32, Instant)>> = const { Cell::new(None) };
    /// When the message being handled was taken, if it may summon.
    static TAKEN: Cell<Option<Instant>> = const { Cell::new(None) };
    static SUMMONS: Cell<u64> = const { Cell::new(0) };
    /// The result line the left button went down on, while it is down and no confirm step shows.
    static PRESSED: Cell<Option<usize>> = const { Cell::new(None) };
    /// Summons that came before the window existed: the message, and when and where it was made.
    static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
    /// While a held summon is handled: its own time and pointer, in place of those of the message being handled.
    static REPLAYED: Cell<Option<(u32, POINT)>> = const { Cell::new(None) };
}

struct Host;

impl InputHost for Host {
    fn scene(&self, _width_px: i32, height_px: i32, _scale: f32) -> ui::Scene {
        let input = handles().input;
        // SAFETY: a plain query on our window.
        let dpi = unsafe { GetDpiForWindow(input) }.max(96);
        let timed = SUMMON.with(|s| s.get()).map(|(n, _, _)| n);
        match with(|a| input_scene(a, height_px, dpi)) {
            Some(mut scene) => {
                scene.shown.showing = timed;
                LAST_SCENE.with(|l| *l.borrow_mut() = scene.clone());
                scene
            }
            None => LAST_SCENE.with(|l| l.borrow().clone()),
        }
    }

    fn event(&self, event: InputEvent) {
        // A frame's report is stamped now: no input made before this moment saw the frame. Anything else carries
        // the time of the input message being handled, which is when the key or button was made.
        // SAFETY: plain queries.
        let at = unsafe {
            match event {
                InputEvent::Presented(_) => GetTickCount(),
                _ => GetMessageTime() as u32,
            }
        };
        EVENTS.with(|q| q.borrow_mut().push_back((event, at)));
        // SAFETY: posting to our own window.
        if unsafe { PostMessageW(Some(handles().hwnd), WM_UI, WPARAM(0), LPARAM(0)) }.is_err() {
            log("input window: an event is queued; its message could not be posted");
        }
    }

    fn clipboard_offers_files(&self) -> bool {
        tap::offers_files()
    }

    fn logo(&self, side_px: u32) -> Option<Picture> {
        // The pre-rendered size at or above the box, so the picture is never stretched up.
        let (pixels, side) = crate::logo::for_side(side_px);
        Picture::from_premultiplied_bgra(side, side, pixels)
    }
}

/// Runs GPUI and, inside it, this program's own loop, until the program ends. `false` when GPUI could not start.
pub(super) fn run() -> bool {
    ft_ui::run(|cx| {
        ui::open(cx, Rc::new(Host), |opened| match opened {
            Ok(handle) => ready(handle),
            Err(e) => {
                log(&format!("input window: not made ({e:#}); the program ends"));
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
            }
        });
        // The management centre, hidden until it is asked for.
        settings::make(cx, ask_own_loop);
        hgui::open(cx);
        // Until the window exists, the messages already waiting are handled by the own loop, as before.
        ask_own_loop();
    })
}

/// The window exists, hidden: the app's procedure goes in front of GPUI's, and the window gets the palette.
fn ready(handle: InputHandle) {
    let hwnd = HWND(handle.hwnd() as *mut _);
    // SAFETY: our own window on this thread; the procedure it had is kept and called for everything not taken here.
    unsafe {
        let ours: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = input_proc;
        let old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, ours as *const () as isize);
        GPUI_PROC.with(|p| p.set(std::mem::transmute::<isize, WNDPROC>(old)));
        // The frame is worked out again, now that `WM_NCCALCSIZE` is ours.
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        // Rounded corners where the system draws them (Windows 11); elsewhere the call fails and the corners are square.
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, std::ptr::from_ref(&round).cast(), std::mem::size_of_val(&round) as u32);
        if with(|a| a.detach_input_method).unwrap_or(false) {
            windows::Win32::UI::Input::Ime::ImmAssociateContext(hwnd, windows::Win32::UI::Input::Ime::HIMC::default());
        }
    }
    H.with(|c| c.set(Handles { input: hwnd, ..c.get() }));
    if let Some(p) = PALETTE.with(|p| p.take()) {
        handle.set_palette(p);
    }
    INPUT.with(|i| *i.borrow_mut() = Some(handle));
    log("input window: made");
    if HELD.with(|h| !h.borrow().is_empty()) {
        // SAFETY: posting to our own window. The held summon is handled from that message, not from inside GPUI.
        if unsafe { PostMessageW(Some(handles().hwnd), WM_UI, WPARAM(0), LPARAM(0)) }.is_err() {
            log("input window: a summon is held; its message could not be posted");
        }
    }
}

/// A summon (the hotkey's message or a second start's) that came before the window existed: kept with the time
/// and the pointer of its own message, and handled once the window is there (WIN-09 and 03's REQ-325 go by them).
pub(super) fn hold_summon(msg: u32, wp: WPARAM, lp: LPARAM) {
    // SAFETY: plain queries about the message this thread is handling.
    let time = unsafe { GetMessageTime() } as u32;
    let at = Monitors::pointer_of_message();
    HELD.with(|h| h.borrow_mut().push(Held { msg, wp, lp, time, at }));
    log("input window: a summon came before the window was made; it waits");
}

/// The held summons: the first is handled as the message it was, the rest are dropped (a second press would only
/// hide what the first showed). They stay held until the history window exists too: a summon may be for it.
fn replay_held() {
    if !(is_ready() && hgui::is_ready()) {
        return;
    }
    let held = HELD.with(|h| std::mem::take(&mut *h.borrow_mut()));
    let Some(&Held { msg, wp, lp, time, at }) = held.first() else { return };
    if held.len() > 1 {
        log(&format!("input window: {} more held summons dropped", held.len() - 1));
    }
    REPLAYED.with(|r| r.set(Some((time, at))));
    // The launcher's own handler, by its path: `on_message` alone is this module's, the input window's.
    let _ = guarded("held summon", || super::on_message(handles().hwnd, msg, wp, lp));
    REPLAYED.with(|r| r.set(None));
}

/// When the summon being handled was made: its message's time, on the message clock.
pub(super) fn message_time() -> u32 {
    // SAFETY: a plain query about the message this thread is handling.
    REPLAYED.with(|r| r.get()).map_or_else(|| unsafe { GetMessageTime() } as u32, |(time, _)| time)
}

/// Where the pointer was when the summon being handled was made (WIN-09).
pub(super) fn message_pointer() -> POINT {
    REPLAYED.with(|r| r.get()).map_or_else(Monitors::pointer_of_message, |(_, at)| at)
}

fn input() -> Option<InputHandle> {
    INPUT.with(|i| i.borrow().clone())
}

/// A message that may summon was taken now: the summon's time is counted from here.
pub(super) fn message_taken() {
    TAKEN.with(|t| t.set(Some(Instant::now())));
}

/// The window exists and can be shown.
pub(super) fn is_ready() -> bool {
    !handles().input.is_invalid()
}

/// The text of the input box as committed (an input method's uncommitted text is not part of it).
pub(super) fn set_text(text: &str) {
    if let Some(i) = input() {
        if i.text() != text {
            i.set_text(text);
        }
    }
}

/// Test builds: what the input box shows, for the state file.
#[cfg(feature = "desktop-tests")]
pub(super) fn box_text() -> String {
    input().map(|i| i.text()).unwrap_or_default()
}

/// The text of the input box at a showing: the caret goes to its end and nothing stays selected, also when the
/// text is the one the box already has (a kept input, REQ-06).
pub(super) fn set_text_at_show(text: &str) {
    if let Some(i) = input() {
        i.set_text(text);
    }
}

/// The session's picture changed: the next frame asks for it.
pub(super) fn refresh() {
    if let Some(i) = input() {
        i.refresh();
    }
}

pub(super) fn set_palette(palette: ft_prefs_core::palette::Palette) {
    match input() {
        Some(i) => i.set_palette(palette),
        None => PALETTE.with(|p| p.set(Some(palette))),
    }
}

/// Moves and sizes the window, on top, without activating it. A DPI change this causes keeps the rectangle asked
/// for (WIN-03 is about a drag, where the system's suggestion is taken).
pub(super) fn place_at(x: i32, y: i32, width: i32, height: i32) {
    let input = handles().input;
    PLACING.with(|p| p.set(Some(RECT { left: x, top: y, right: x + width, bottom: y + height })));
    // SAFETY: moving our own window; no borrow is held.
    unsafe {
        let _ = SetWindowPos(input, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE);
    }
    PLACING.with(|p| p.set(None));
}

/// The window's height, in place.
pub(super) fn set_height(height: i32) {
    let input = handles().input;
    let mut rc = RECT::default();
    // SAFETY: plain query and resizing our own window.
    unsafe {
        let _ = GetWindowRect(input, &mut rc);
        if rc.bottom - rc.top != height {
            let _ = SetWindowPos(input, None, 0, 0, rc.right - rc.left, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// Shows the window and gives it the foreground and the keyboard: the summon's own step (REQ-01). The time from the
/// summon's message to the first frame on screen is logged.
pub(super) fn show() {
    let h = handles();
    let n = SUMMONS.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    let taken = TAKEN.with(|t| t.take()).unwrap_or_else(Instant::now);
    SUMMON.with(|s| s.set(Some((n, message_time(), taken))));
    refresh();
    // SAFETY: showing and activating our own window; no borrow is held.
    unsafe {
        let _ = ShowWindow(h.input, SW_SHOW);
        let front = SetForegroundWindow(h.input).as_bool();
        // The history's window, when this is the other half of a switch (REQ-255).
        if IsWindowVisible(h.history).as_bool() {
            let _ = ShowWindow(h.history, SW_HIDE);
        }
        // The first frame is drawn now, not at the next refresh of the screen.
        let _ = UpdateWindow(h.input);
        trace(|| {
            format!(
                "show: visible {}, foreground taken {front}, foreground now {}, focus set {}",
                IsWindowVisible(h.input).as_bool(),
                describe(GetForegroundWindow()),
                GetFocus() == h.input
            )
        });
    }
}

/// Whether a GPUI window has the keyboard focus on this thread: then GPUI's loop must take the messages.
fn holds_focus() -> bool {
    let mut class = [0u16; 32];
    // SAFETY: plain queries; the buffer outlives the call.
    let n = unsafe {
        let focus = GetFocus();
        if focus.is_invalid() {
            return false;
        }
        GetClassNameW(focus, &mut class)
    };
    String::from_utf16_lossy(&class[..n.max(0) as usize]) == GPUI_CLASS
}

/// Asks for the own loop, once, unless it runs.
pub(super) fn ask_own_loop() {
    if OWN_LOOP.with(|c| c.get()) || OWN_LOOP_ASKED.with(|c| c.get()) {
        return;
    }
    // The launcher's window is not known yet while it is being made, and its first messages come then. A post to
    // no window goes to the thread, where nobody takes it: the ask would stand for good and no later one be posted.
    let hwnd = handles().hwnd;
    if hwnd.is_invalid() {
        return;
    }
    // SAFETY: posting to our own window.
    if unsafe { PostMessageW(Some(hwnd), WM_OWN_LOOP, WPARAM(0), LPARAM(0)) }.is_ok() {
        OWN_LOOP_ASKED.with(|c| c.set(true));
    }
}

/// A menu, a prompt or a dialog of the launcher's is up, or the system runs a menu or a move loop on this thread:
/// that loop takes the messages now, with its own steps before a dispatch (a prompt's Enter and Esc, a dialog's
/// keys). The own loop must not start inside it: it would take those messages away from it.
fn in_nested_loop() -> bool {
    nested_loop_running(handles().hwnd)
}

/// After a message of one of our own windows, handled while GPUI's loop runs: the own loop is due unless a GPUI
/// window has the focus. Also called when a menu, prompt or dialog of the launcher's has ended.
pub(super) fn settle_loop() {
    if !OWN_LOOP.with(|c| c.get()) && !in_nested_loop() && !holds_focus() {
        ask_own_loop();
    }
}

/// [`WM_OWN_LOOP`]: the own loop, inside this one message of GPUI's loop. It returns when a GPUI window has the
/// focus; when it took the quit message, the quit is posted again for GPUI's loop. Dispatched by another loop (a
/// prompt's, a dialog's, a menu's), it does nothing: [`settle_loop`] asks again when that one has ended.
pub(super) fn enter_own_loop() {
    OWN_LOOP_ASKED.with(|c| c.set(false));
    if in_nested_loop() {
        return;
    }
    if OWN_LOOP.with(|c| c.replace(true)) {
        return;
    }
    struct Left;
    impl Drop for Left {
        fn drop(&mut self) {
            OWN_LOOP.with(|c| c.set(false));
        }
    }
    let _left = Left;
    if !own_loop() {
        // SAFETY: ends this thread's message loop.
        unsafe { PostQuitMessage(0) };
    }
}

/// This program's own message loop, as it was before GPUI: `false` once the quit message was taken.
fn own_loop() -> bool {
    let mut msg = MSG::default();
    loop {
        // While a hotkey field of the management centre records, its keys are taken here, before GPUI sees them.
        if holds_focus() && !settings::swallowing() {
            return true;
        }
        // SAFETY: the standard message loop of this thread.
        unsafe {
            if GetMessageW(&mut msg, None, 0, 0).0 <= 0 {
                return false;
            }
        }
        // A key message for the hotkey field in hand, for a hand edit the mailboxes bring (V2).
        let _ = guarded("settings keys", || settings::key_retrieved(&msg));
        // Outcomes and settings whose announcement could not be posted arrive with the next message.
        guarded("mailboxes", drain_mailboxes);
        // 03's window info takes its own keys first; anything not for it goes on as before.
        if guarded("window info keys", || info::pre_translate(&msg)).unwrap_or(false) {
            continue;
        }
        if guarded("settings keys", || settings::pre_translate(&msg)).unwrap_or(false) {
            continue;
        }
        // SAFETY: as above.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The choice a line of the confirm step is (03's REQ-311): the line itself as it was drawn, nothing else.
fn spot_of(line: Option<usize>) -> Spot {
    match line {
        Some(CANCEL_LINE) => Spot::Choice(Choice::Cancel),
        Some(PROCEED_LINE) => Spot::Choice(Choice::Proceed),
        _ => Spot::Elsewhere,
    }
}

/// The line a press and its release clicked: both on the same line. A press in the input box or on another line
/// that is let go over a line clicks nothing.
fn clicked(pressed: Option<usize>, released: Option<usize>) -> Option<usize> {
    pressed.filter(|p| released == Some(*p))
}

/// The pick drawn on the `line`-th result line of the window: the session's lines come after the plug-in rows.
fn pick_on(line: usize) -> Option<usize> {
    with(|a| {
        let v = a.session.view();
        let k = plugin_lines(a);
        (line >= k && line < shown_lines(a)).then(|| v.pick_at_line(v.top + line - k)).flatten()
    })
    .flatten()
}

/// The plug-in row drawn on the `line`-th result line, if that line is one.
fn plugin_row_on(line: usize) -> Option<usize> {
    with(|a| (line < plugin_lines(a)).then_some(line)).flatten()
}

/// What Alt+F4, or a close asked of the window, does (D10: it acts as Esc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseAs {
    /// A repeat held down while a confirm step shows: no fresh close (K-410), counted.
    Repeat,
    /// A repeat held down while a panel is open: nothing, as for a held Esc.
    Nothing,
    /// The panel closes, as Esc closes it (the plug-in is told); the window stays.
    Panel,
    /// Esc for the session.
    Escape,
}

/// A confirm step comes first (it takes every key, and closes a panel the moment it opens); then an open panel,
/// which Esc closes before anything of the session's.
fn close_as(held: bool, confirm: bool, panel_open: bool) -> CloseAs {
    match (confirm, panel_open, held) {
        (true, _, true) => CloseAs::Repeat,
        (true, _, false) => CloseAs::Escape,
        (false, true, true) => CloseAs::Nothing,
        (false, true, false) => CloseAs::Panel,
        (false, false, _) => CloseAs::Escape,
    }
}

/// Alt+F4 or a close asked of the input window (`SC_CLOSE`, `WM_CLOSE`): Esc's effect, the panel's first.
fn close_asked(held: bool, how: &str) {
    let (confirm, open) = with(|a| (a.session.confirm().is_some(), a.plugins.is_open())).unwrap_or((false, false));
    match close_as(held, confirm, open) {
        CloseAs::Repeat => {
            #[cfg(feature = "desktop-tests")]
            REPEATS_SWALLOWED.with(|c| c.set(c.get() + 1));
        }
        CloseAs::Nothing => {}
        CloseAs::Panel => {
            log(&format!("input window: {how}, taken as Esc; the plug-in's panel closes"));
            leave_panel();
            write_test_state();
        }
        CloseAs::Escape => {
            log(&format!("input window: {how}, taken as Esc"));
            dispatch(Event::Key { key: Key::Escape, composing: false });
        }
    }
}

/// The item menu Shift+F10 (or the menu key) opens: the selected pick's, unless a plug-in row is selected, which has
/// no item menu (the session's selection under it is not the one shown).
pub(super) fn row_menu_target(plugin_selected: Option<usize>, session_selected: Option<usize>) -> Option<usize> {
    match plugin_selected {
        Some(_) => None,
        None => session_selected,
    }
}

/// [`WM_UI`] also announces the plug-ins' thread's results: each read is answered to the plug-in and each decoded
/// picture drawn; and [`super::plugins_changed`], which starts reading the plug-ins again. When the new list comes,
/// the rows for the text in the box are made again (their selection too) and take their lines from the session's.
fn plugin_results() {
    if super::take_plugins_changed() {
        with(|a| a.plugins.rescan());
    }
    if let Some(out) = with(|a| a.plugins.poll()).flatten() {
        plugin_outcome(out);
    }
}

/// What a change of the plug-ins did to the panel, drawn: the panel left when it closed, otherwise the rows for the
/// text in the box made again (their selection too) when they changed.
fn plugin_outcome(out: plugins::Outcome) {
    if out.closed {
        leave_panel();
    } else {
        if out.rows_changed {
            with(|a| {
                if !a.plugins.is_open() {
                    let text = a.session.text().to_string();
                    a.plugins.text_changed(&text);
                }
                let rows = plugin_lines(a);
                a.session.set_reserved_lines(rows);
            });
        }
        plugin_resize();
    }
    write_test_state();
}

/// #60's store is about to change plug-in `id` on disk: before it does, its open panel closes with the plug-in
/// stopped, and its rows go until the plug-ins are read again ([`plugins::Plugins::withdraw`]). On the window's
/// thread, from the store's step (the unit tests stand in for it).
#[cfg_attr(test, allow(dead_code))]
pub(super) fn withdraw_plugin(id: &str) {
    if let Some(out) = with(|a| a.plugins.withdraw(id)) {
        plugin_outcome(out);
    }
}

/// Opens the plug-in of row `row` for the typed text: the box then holds what followed the keyword, for the plug-in.
fn open_plugin_row(row: usize) {
    let text = with(|a| a.session.text().to_string()).unwrap_or_default();
    if let Some(rest) = with(|a| a.plugins.open_row(row, &text)).flatten() {
        if let Some(i) = input() {
            i.set_text(&rest);
        }
    }
    plugin_resize();
    write_test_state();
}

/// The panel closes: the plug-in is told, the box is emptied, and the session searches for nothing again.
pub(super) fn leave_panel() {
    with(|a| a.plugins.close());
    set_text("");
    dispatch(Event::TextChanged(String::new()));
    plugin_resize();
    // The window stayed through a deactivation for the panel only: closed while another program's window has the
    // activation, it hides now as that deactivation would have hidden it.
    // SAFETY: plain queries.
    let (fg, active) = unsafe { (GetForegroundWindow(), GetActiveWindow()) };
    let ours = counts_as_ours(fg) || active == handles().input;
    let visible = with(|a| a.session.visible() && a.surface.shown() == Some(Mode::Launcher)).unwrap_or(false);
    if hides_after_panel(visible, ours) && !modal_open() {
        dispatch(Event::Deactivated);
    }
}

/// A step of the open plug-in's: its outcome drawn, or the panel left when it closed.
fn plugin_step(step: impl FnOnce(&mut App) -> plugins::Outcome) {
    let out = with(step).unwrap_or_default();
    if out.closed {
        leave_panel();
    } else {
        plugin_resize();
    }
    write_test_state();
}

/// A key the plug-ins take before the session (08-plugins): while a panel is open, Esc and Backspace close it and
/// Enter and the arrows do nothing of the session's; while plug-in rows show, the arrows walk them with the picks as
/// one column and Enter on a selected row opens it. `true` when the session is not to see the key.
fn plugin_key(key: ui::Key, held: bool, composing: bool, at: u32) -> bool {
    let Some((open, rows, selected, picks, session_selected, confirm)) = with(|a| {
        let v = a.session.view();
        (a.plugins.is_open(), plugin_lines(a), plugin_selected(a), v.pick_count(), v.selected, a.session.confirm().is_some())
    }) else {
        return false;
    };
    // A confirm step takes every key, a panel open under it or not.
    if confirm {
        return false;
    }
    if open {
        match key {
            ui::Key::Escape | ui::Key::Backspace => {
                if !held {
                    leave_panel();
                }
            }
            ui::Key::Enter | ui::Key::Up | ui::Key::Down => {}
        }
        return true;
    }
    if rows == 0 {
        return false;
    }
    match key {
        ui::Key::Up | ui::Key::Down => {
            let arrow = if key == ui::Key::Up { plugins::Arrow::Up } else { plugins::Arrow::Down };
            match plugins::move_selection(arrow, selected, rows, picks, session_selected) {
                plugins::Move::Session => return false,
                plugins::Move::Select(s) => {
                    with(|a| a.plugins.set_selected(s));
                }
                plugins::Move::SessionThen(s) => {
                    let k = if key == ui::Key::Up { Key::Up } else { Key::Down };
                    dispatch(Event::KeyMade { key: k, composing, held, made: at });
                    with(|a| a.plugins.set_selected(s));
                }
            }
            gui::refresh();
            write_test_state();
            true
        }
        ui::Key::Enter => match selected {
            Some(row) => {
                if !held {
                    open_plugin_row(row);
                }
                true
            }
            None => false,
        },
        ui::Key::Escape | ui::Key::Backspace => false,
    }
}

/// [`WM_UI`]: a summon held until the window existed, then what the window told since the last one, in order.
pub(super) fn drain() {
    replay_held();
    while let Some((event, at)) = EVENTS.with(|q| q.borrow_mut().pop_front()) {
        if guarded("input window event", || on_event(event, at)).is_none() {
            break;
        }
    }
    let _ = guarded("plug-in results", plugin_results);
}

fn on_event(event: InputEvent, at: u32) {
    // 08-plugins: while a panel is open the menus and the paste of files are not offered.
    let panel_open = with(|a| a.plugins.is_open()).unwrap_or(false);
    if panel_open && matches!(event, InputEvent::RowMenuKey | InputEvent::RightUp { .. } | InputEvent::PasteKey { files: true }) {
        return;
    }
    // What the window tells belongs to the launcher's session; the history has its own window.
    match event {
        // 08-plugins: the box is the open plug-in's; otherwise the text may bring up plug-in rows.
        InputEvent::TextChanged(text) => {
            if panel_open {
                plugin_step(|a| a.plugins.input(&text));
            } else {
                with(|a| a.plugins.text_changed(&text));
                dispatch(Event::TextChanged(text));
            }
        }
        InputEvent::Key { key, composing, held } => {
            if !composing && plugin_key(key, held, composing, at) {
                return;
            }
            let event = match key {
                ui::Key::Up => Event::KeyMade { key: Key::Up, composing, held, made: at },
                ui::Key::Down => Event::KeyMade { key: Key::Down, composing, held, made: at },
                // A repeat of a key held down is never a fresh press; `at` is when the key was made (03's REQ-311).
                ui::Key::Enter => Event::KeyMade { key: Key::Enter, composing, held, made: at },
                ui::Key::Escape => Event::KeyMade { key: Key::Escape, composing, held, made: at },
                // 03's REQ-330: the window sends it only as a fresh press on an empty box with something attached.
                ui::Key::Backspace => Event::KeyMade { key: Key::Backspace, composing: false, held: false, made: at },
            };
            dispatch(event);
        }
        // D10 and K-410: Alt+F4 acts as Esc; held down while a confirm step shows, its repeats are no fresh close.
        // 08-plugins: with a panel open it closes the panel, as Esc does.
        InputEvent::CloseKey { held } => close_asked(held, "Alt+F4"),
        InputEvent::RowMenuKey => row_menu_from_keyboard(),
        InputEvent::WindowMenuKey => dispatch(Event::WindowMenu),
        // 03's REQ-328: a paste key with files on the clipboard attaches them; any paste key ends a read still out.
        InputEvent::PasteKey { files: true } => start_paste(),
        InputEvent::PasteKey { files: false } => {
            with(|a| a.paste.end());
        }
        // Every left press reaches the session, which voids a confirm step on any press but a fresh one on a choice.
        InputEvent::LeftDown { line, double } => {
            let confirm = with(|a| a.session.confirm().is_some()).unwrap_or(false);
            PRESSED.with(|p| p.set(if confirm { None } else { line }));
            let spot = if confirm { spot_of(line) } else { Spot::Elsewhere };
            // SAFETY: plain query.
            let double_click_ms = unsafe { GetDoubleClickTime() };
            dispatch(Event::Pressed { spot, double, double_click_ms, made: at });
        }
        InputEvent::LeftUp { line } => {
            let pressed = PRESSED.with(|p| p.take());
            if with(|a| a.session.confirm().is_some()).unwrap_or(false) {
                dispatch(Event::Released { spot: spot_of(line) });
            } else if let Some(row) = clicked(pressed, line).and_then(plugin_row_on) {
                // 08-plugins: a click on a plug-in row opens its panel.
                dispatch(Event::Released { spot: Spot::Elsewhere });
                open_plugin_row(row);
            } else {
                match clicked(pressed, line).and_then(pick_on) {
                    Some(r) => dispatch(Event::RowClicked(r)),
                    // The press this release ends opens nothing later.
                    None => dispatch(Event::Released { spot: Spot::Elsewhere }),
                }
            }
        }
        // A right-click on a row opens its item menu; anywhere else in the window, the window menu.
        InputEvent::RightUp { line } => {
            with(|a| a.menu_at_pointer = true);
            match line.and_then(pick_on) {
                Some(r) => dispatch(Event::RowMenu(r)),
                None => dispatch(Event::WindowMenu),
            }
        }
        InputEvent::LogoClicked => logo_clicked(),
        InputEvent::Presented(shown) => presented(shown, at),
        // 08-plugins: what the person did in the panel goes to the plug-in.
        InputEvent::Panel(e) => plugin_step(|a| a.plugins.panel_event(e)),
    }
}

/// A click on the brand logo: the input window hides and the management centre opens on 指令, as a click on a
/// notice's entry opens it on 快捷键. Nothing opens while a menu, prompt or dialog of ours is up.
fn logo_clicked() {
    if nested_loop_running(handles().hwnd) || crate::dialogs::system_dialog_open() {
        log("input window: the logo clicked while a dialog is open; nothing opened");
        return;
    }
    log("input window: the logo clicked");
    open_settings_at(|h| settings::Entry::Notice { launcher: h }, Some(settings::PageId::Commands));
}

/// A frame that drew these is on the screen. A confirm step and the front rows are reported to the session once
/// each, with this moment: input made before it was made against what showed before (03's REQ-311, K-19).
fn presented(shown: ui::Shown, at: u32) {
    if let Some((n, pressed, taken)) = SUMMON.with(|s| s.get()).filter(|(n, _, _)| shown.showing == Some(*n)) {
        SUMMON.with(|s| s.set(None));
        // The frame after the first one drawn has begun, so the first is on the screen: an upper bound.
        log(&format!(
            "summon {n}: on screen within {} ms of the key (the system's tick), {:.1} ms after its message was taken",
            at.wrapping_sub(pressed),
            taken.elapsed().as_secs_f64() * 1000.0
        ));
    }
    if shown.step.is_none() && shown.front.is_none() {
        return;
    }
    // SAFETY: waiting for the compositor to put the frame on the screen.
    let composed = unsafe { DwmFlush() }.is_ok();
    if let Some(step) = step_to_report(shown.step, true, composed, with(|a| a.reported_step).flatten()) {
        with(|a| a.reported_step = Some(step));
        dispatch(Event::StepShown { step, at });
    }
    if let Some((generation, rows)) = front_to_report(shown.front, true, composed, with(|a| a.reported_front).flatten()) {
        with(|a| a.reported_front = Some((generation, rows)));
        dispatch(Event::FrontShown { front: generation, rows, at });
    }
}

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = guarded("input window message", || on_message(hwnd, msg, wp, lp)).flatten();
    match handled {
        Some(r) => r,
        None => gpui_proc(hwnd, msg, wp, lp),
    }
}

fn gpui_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: the procedure the window had, called with the message as it came.
    unsafe { CallWindowProcW(GPUI_PROC.with(|p| p.get()), hwnd, msg, wp, lp) }
}

/// What the app takes of the input window's messages before GPUI: `Some` when GPUI is not to see the message.
fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_ACTIVATE => {
            let inactive = (wp.0 & 0xFFFF) as u32 == WA_INACTIVE;
            let other = HWND(lp.0 as *mut _);
            if inactive {
                trace(|| format!("deactivated: to {}", describe(other)));
            }
            if inactive && !modal_open() && !counts_as_ours(other) && !history_shown() {
                // Toward this program's settings window, once it is up, the hide waits until that activation has
                // finished (04's D9); every other deactivation is handled here.
                if crate::centre::is_other(other) {
                    defer_deactivation(Mode::Launcher);
                } else {
                    // 08-plugins: not while a plug-in's panel is open.
                    launcher_deactivated();
                }
            }
            if !inactive {
                // The input window is active again: a deactivation waiting to be settled has nothing left to do.
                SETTLING.with(|s| s.set(None));
            }
            None
        }
        // The whole window is its client area: GPUI would keep a sizing frame's width free on the left, right and
        // bottom, and the window would be that much smaller than 01's placement says (REQ-10).
        WM_NCCALCSIZE if wp.0 != 0 => Some(LRESULT(0)),
        // The keyboard left GPUI's windows: the own loop takes over.
        WM_KILLFOCUS => {
            ask_own_loop();
            None
        }
        // D10: a close asked of the input window as a window acts as Esc; the program ends through 退出 alone.
        WM_SYSCOMMAND if (wp.0 & 0xFFF0) as u32 == SC_CLOSE => {
            close_asked(false, "SC_CLOSE");
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            close_asked(false, "WM_CLOSE");
            Some(LRESULT(0))
        }
        WM_EXITSIZEMOVE => {
            let r = gpui_proc(hwnd, msg, wp, lp);
            let mut rc = RECT::default();
            // SAFETY: plain query.
            unsafe {
                let _ = GetWindowRect(hwnd, &mut rc);
            }
            refresh_monitors();
            if let Some(monitor) = with(|a| a.monitors.of_window(hwnd)) {
                dispatch(Event::DragEnded { top_left: PointPx { x: rc.left, y: rc.top }, monitor });
            }
            Some(r)
        }
        // Placed by the app onto a monitor with another scale: GPUI learns the scale and keeps the rectangle the app
        // asked for. Dragged there, the system's suggestion stands until the drag ends (WIN-03).
        WM_DPICHANGED => {
            let asked = PLACING.with(|p| p.get())?;
            Some(gpui_proc(hwnd, msg, wp, LPARAM(std::ptr::from_ref(&asked) as isize)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 03's SAFE-301: a choice is the line it is drawn on, as the window tells it; every other place is elsewhere.
    #[test]
    fn a_choice_is_its_drawn_line() {
        assert_eq!(spot_of(Some(CANCEL_LINE)), Spot::Choice(Choice::Cancel));
        assert_eq!(spot_of(Some(PROCEED_LINE)), Spot::Choice(Choice::Proceed));
        assert_eq!(spot_of(Some(0)), Spot::Elsewhere, "the question");
        assert_eq!(spot_of(Some(3)), Spot::Elsewhere);
        assert_eq!(spot_of(None), Spot::Elsewhere, "the input row, or outside the window");
    }

    /// An ask for the own loop before the launcher's window is known posts nothing and does not stand: the ask made
    /// once the window is known is then posted (the keys of a hotkey field being recorded are taken by that loop).
    #[test]
    fn an_ask_before_the_window_is_known_does_not_stand() {
        std::thread::spawn(|| {
            assert!(handles().hwnd.is_invalid(), "a thread that made no window");
            ask_own_loop();
            assert!(!OWN_LOOP_ASKED.with(|c| c.get()));
        })
        .join()
        .unwrap();
    }

    /// A summon held before the windows exist stays held while either is missing: handled then, it would be held
    /// again, as a new message with another time and pointer.
    #[test]
    fn a_held_summon_waits_for_both_windows() {
        std::thread::spawn(|| {
            assert!(!is_ready() && !hgui::is_ready(), "a thread that made no window");
            hold_summon(WM_HOTKEY, WPARAM(1), LPARAM(0));
            replay_held();
            assert_eq!(HELD.with(|h| h.borrow().len()), 1);
        })
        .join()
        .unwrap();
    }

    /// Fix round 1, item 4: Alt+F4 (and a close asked of the window) with a panel open closes the panel, as Esc
    /// does, and a held repeat does nothing more; a confirm step comes first; with neither it is the session's Esc.
    #[test]
    fn a_close_with_a_panel_open_closes_the_panel() {
        assert_eq!(close_as(false, false, true), CloseAs::Panel);
        assert_eq!(close_as(true, false, true), CloseAs::Nothing);
        assert_eq!(close_as(false, false, false), CloseAs::Escape);
        assert_eq!(close_as(true, false, false), CloseAs::Escape);
        assert_eq!(close_as(true, true, false), CloseAs::Repeat, "K-410");
        assert_eq!(close_as(true, true, true), CloseAs::Repeat);
        assert_eq!(close_as(false, true, true), CloseAs::Escape, "the confirm step's");
    }

    /// Fix round 1, item 4: Shift+F10 on a selected plug-in row opens no item menu of the session's pick under it.
    #[test]
    fn the_menu_key_on_a_plugin_row_opens_nothing() {
        assert_eq!(row_menu_target(Some(0), Some(0)), None);
        assert_eq!(row_menu_target(None, Some(2)), Some(2));
        assert_eq!(row_menu_target(None, None), None);
    }

    /// A click is a press and a release on the same line: a drag out of the input box, or from one line to another,
    /// clicks nothing.
    #[test]
    fn a_click_needs_its_press_on_the_same_line() {
        assert_eq!(clicked(Some(2), Some(2)), Some(2));
        assert_eq!(clicked(None, Some(2)), None, "pressed in the input box");
        assert_eq!(clicked(Some(1), Some(2)), None, "pressed on another line");
        assert_eq!(clicked(Some(1), None), None, "let go outside the lines");
        assert_eq!(clicked(None, None), None);
    }
}
