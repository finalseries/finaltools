//! Desktop test helpers. Every launcher runs on a temporary data folder with injected source folders and the
//! hotkey Ctrl+Alt+Shift+F9; the foreground window and the pointer are put back when a test ends.
//!
//! Input is injected system-wide, so before every key it checks that the foreground window belongs to a process
//! this test drives (its launchers, the editor probe, or a probe copy in a test folder), and before every click
//! or drag that the window under the point does. When a check fails the test fails and nothing more is
//! injected. Every process a test starts is killed by a guard on every way out. File manager windows are
//! closed only when they were opened by the test and show one of its own folders, matched by full path.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ft_launcher_core::persist::{encode_settings, encode_user_data, SETTINGS_FILE, USER_DATA_FILE};
use ft_launcher_core::settings::{Hotkey, Settings};
use ft_launcher_core::user::UserData;
use ft_launcher_win::windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use ft_launcher_win::windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use ft_launcher_win::windows::Win32::Graphics::Gdi::ClientToScreen;
use ft_launcher_win::windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use ft_launcher_win::windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use ft_launcher_win::windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use ft_launcher_win::windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::*;
use ft_launcher_win::windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::*;

pub const HOTKEY: Hotkey = Hotkey { ctrl: true, alt: true, shift: true, win: false, virtual_key: 0x78 };
/// The history hotkey of the tests, Ctrl+Alt+Shift+F11: an unusual chord, not the default Alt+Shift+V.
pub const HISTORY_HOTKEY: Hotkey = Hotkey { ctrl: true, alt: true, shift: true, win: false, virtual_key: 0x7A };
pub const WAIT: Duration = Duration::from_secs(5);

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Desktop tests share one keyboard, pointer and foreground: they run one at a time. The test process sees
/// physical pixels, as the launcher does.
pub fn serial() -> MutexGuard<'static, ()> {
    static AWARE: std::sync::Once = std::sync::Once::new();
    AWARE.call_once(|| {
        // SAFETY: set once for the test process, before it creates any window.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    });
    com();
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    REFUSED.store(false, Ordering::SeqCst);
    guard
}

pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(name: &str) -> Temp {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("ft-desktop-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Temp(p)
    }
    pub fn dir(&self, rel: &str) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// COM for the current thread, left when the thread ends: one initialisation, one matching uninitialisation.
struct ComThread(bool);

impl Drop for ComThread {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful initialisation of this thread.
            unsafe { CoUninitialize() };
        }
    }
}

thread_local! {
    // SAFETY: initialising COM once on this thread; balanced when the thread ends.
    static COM: ComThread = ComThread(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok());
}

pub fn com() {
    COM.with(|_| {});
}

/// A process started by a test, killed when this goes out of scope unless it has ended.
pub struct ChildGuard(pub Child);

impl ChildGuard {
    pub fn spawn(cmd: &mut Command) -> ChildGuard {
        let g = ChildGuard(cmd.spawn().unwrap());
        allow_process(g.0.id());
        g
    }

    /// Waits up to `within` for the process to end; its exit code, or `None` while it runs.
    pub fn wait_for(&mut self, within: Duration) -> Option<i32> {
        let end = Instant::now() + within;
        loop {
            if let Ok(Some(status)) = self.0.try_wait() {
                return status.code();
            }
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub fn make_lnk(file: &Path, target: &Path, args: &str, workdir: Option<&Path>) {
    com();
    // SAFETY: COM calls on a shell link created here; strings outlive the calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
        link.SetArguments(&HSTRING::from(args)).unwrap();
        if let Some(d) = workdir {
            link.SetWorkingDirectory(&HSTRING::from(d.as_os_str())).unwrap();
        }
        link.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(file.as_os_str()), true).unwrap();
    }
}

/// A copy of the probe executable at `path`, standing in for an installed app.
pub fn probe_copy(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_ft-probe"), path).unwrap();
}

// ------------------------------------------------------------------------------------------ input guard

static ALLOWED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// Single windows of another process this test drives: a file manager window it opened on its own folder.
static ALLOWED_WINDOWS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// Set when a check failed: no more input is injected in this test.
static REFUSED: AtomicBool = AtomicBool::new(false);
/// The editor probe of the current desk, which a test may click to the front.
static DESK_EDITOR: AtomicIsize = AtomicIsize::new(0);

/// A process this test drives.
pub fn allow_process(pid: u32) {
    ALLOWED.lock().unwrap_or_else(|p| p.into_inner()).push(pid);
}

pub fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: plain query.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    pid
}

pub fn image_of(pid: u32) -> Option<PathBuf> {
    // SAFETY: a limited query handle, closed below; the buffer outlives the call.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])))
    }
}

/// Values from a person's screen while a test of 03's small tools runs: `Some` while its [`Withholding`] lives, with
/// the values it named. `None` for every other test, whose output is as it always was.
static WITHHELD: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// Counts the guards installed. The foreground watcher notes the count it prepared an entry under, and an entry
/// prepared before the latest [`withhold`] is dropped, so a caption formatted without a guard never reaches a
/// guarded timeline.
static GUARDS: AtomicU64 = AtomicU64::new(0);

/// While this lives, failure output withholds at its source what can come from a person's screen: no window caption
/// at all ([`describe_window`]); in the state's `Debug` no edit contents (the launcher's query, the history's search
/// text), action target, notice, history row text or preview, attached label, front folder or opened address; in a
/// timeout's launcher log no line holding a notice or a path.
/// Class names, handles, process ids, action ids and counts stay. A value named with [`withhold_value`] is also
/// replaced wherever it appears, a second layer that nothing depends on. Tests still compare the raw fields.
pub struct Withholding(());

/// Starts withholding; see [`Withholding`]. The timeline starts empty, so it holds nothing noted before.
pub fn withhold() -> Withholding {
    *WITHHELD.lock().unwrap_or_else(|p| p.into_inner()) = Some(Vec::new());
    // Counted before the clear: an entry prepared earlier and appended after the clear sees the new count.
    GUARDS.fetch_add(1, Ordering::SeqCst);
    TIMELINE.lock().unwrap_or_else(|p| p.into_inner()).clear();
    Withholding(())
}

/// Names one more value to withhold while a [`Withholding`] lives; nothing otherwise.
pub fn withhold_value(value: &str) {
    if let Some(v) = WITHHELD.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        if !value.is_empty() {
            v.push(value.to_string());
        }
    }
}

impl Drop for Withholding {
    fn drop(&mut self) {
        *WITHHELD.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

fn withholding() -> bool {
    WITHHELD.lock().unwrap_or_else(|p| p.into_inner()).is_some()
}

/// `text` with every withheld value, as written and as `Debug` escapes it, replaced; unchanged when nothing is
/// withheld.
pub fn redacted(text: &str) -> String {
    let Some(mut values) = WITHHELD.lock().unwrap_or_else(|p| p.into_inner()).clone() else { return text.to_string() };
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let mut out = text.to_string();
    for v in &values {
        out = out.replace(v.as_str(), "(withheld)");
        let escaped = v.escape_debug().to_string();
        if escaped != *v {
            out = out.replace(escaped.as_str(), "(withheld)");
        }
    }
    out
}

/// The launcher's log for a timeout message. While withholding, a line holding a notice (which can quote a path or
/// text) or a path is withheld; otherwise the log as it is.
fn launcher_log(path: &Path) -> String {
    let log = std::fs::read_to_string(path).unwrap_or_default();
    if !withholding() {
        return log;
    }
    let path_like = |l: &str| l.contains(":\\") || l.contains("\\\\");
    let lines: Vec<&str> = log.lines().map(|l| if l.contains("notice:") || path_like(l) { "(line withheld)" } else { l }).collect();
    redacted(&lines.join("\n"))
}

/// Whether `h` is 03's window info or one of its boxes: their text is a value of the window it describes.
fn in_window_info(h: HWND) -> bool {
    // SAFETY: plain query.
    let root = unsafe { GetAncestor(h, GA_ROOT) };
    class_of(if root.is_invalid() { h } else { root }) == ft_launcher_win::info::CLASS
}

/// A window for a failure message: handle, process id and image name, class, title, and whether it is shown.
pub fn describe_window(h: HWND) -> String {
    if h.is_invalid() {
        return "none".into();
    }
    let pid = pid_of(h);
    let image = image_of(pid).and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
    // Only a window this test drives is named by its title; another window's title stays private, and so does the
    // text of window info and its boxes, which holds another window's values. While withholding, no caption at all.
    let title = if !driven(h) {
        "(not shown: not a test window)".into()
    } else if withholding() {
        "(withheld)".into()
    } else if in_window_info(h) {
        "(withheld: window info's text)".into()
    } else {
        format!("{:?}", title_of(h))
    };
    redacted(&format!("{:?} pid {pid} {image} class {:?} title {title} shown {}", h.0, class_of(h), is_shown(h)))
}

/// What the desk looks like now, for a failure message: the foreground window and the window under the pointer.
pub fn desk_report() -> String {
    let mut p = POINT::default();
    // SAFETY: plain query.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    redacted(&format!(
        "foreground: {}; pointer at ({}, {}) over: {}",
        describe_window(foreground()),
        p.x,
        p.y,
        describe_window(window_at(p.x, p.y))
    ))
}

/// Whether a window belongs to a process this test drives: one it registered, or a probe copy in one of the
/// test folders (an app the launcher opened).
pub fn driven(h: HWND) -> bool {
    if h.is_invalid() {
        return false;
    }
    // SAFETY: plain query.
    let root = unsafe { GetAncestor(h, GA_ROOT) };
    let root = if root.is_invalid() { h } else { root };
    let pid = pid_of(root);
    if ALLOWED.lock().unwrap_or_else(|p| p.into_inner()).contains(&pid) {
        return true;
    }
    if ALLOWED_WINDOWS.lock().unwrap_or_else(|p| p.into_inner()).contains(&(root.0 as isize)) {
        return true;
    }
    let temp = std::env::temp_dir().to_string_lossy().to_lowercase();
    image_of(pid).is_some_and(|p| {
        let p = p.to_string_lossy().to_lowercase();
        p.starts_with(&temp) && p.contains("ft-desktop-")
    })
}

fn refuse(what: &str, h: HWND) -> ! {
    REFUSED.store(true, Ordering::SeqCst);
    panic!(
        "{what}: the window is {}, not one this test drives; no input was injected, and none will be
{}
timeline:
{}",
        describe_window(h),
        person_report(),
        timeline()
    );
}

/// Before a key: the foreground window is one this test drives.
fn check_keys() {
    assert!(!REFUSED.load(Ordering::SeqCst), "an earlier check refused input; nothing more is injected");
    let fg = foreground();
    if !driven(fg) {
        refuse("before a key", fg);
    }
}

pub fn window_at(x: i32, y: i32) -> HWND {
    // SAFETY: plain query.
    unsafe { WindowFromPoint(POINT { x, y }) }
}

/// Before a click or drag: the window under the point is one this test drives.
fn check_point(x: i32, y: i32) {
    assert!(!REFUSED.load(Ordering::SeqCst), "an earlier check refused input; nothing more is injected");
    let h = window_at(x, y);
    if !driven(h) {
        refuse("before a click", h);
    }
}

// ------------------------------------------------------------------------------------------------ watch

/// What happened on the desk since the current desk was set up, for failure messages: every foreground change,
/// every key and button event with whether it was injected or came from a person's device, and the kit's own
/// steps. Recorded by a thread of this process with out-of-context hooks; nothing here changes any input.
static TIMELINE: Mutex<Vec<String>> = Mutex::new(Vec::new());
static TIMELINE_START: Mutex<Option<Instant>> = Mutex::new(None);
static PHYSICAL_MOVE_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Input from a person's own keyboard and mouse since the current desk was set up, and what they hold now.
struct Person {
    events: u32,
    keys: u32,
    first_ms: Option<u128>,
    last: Option<Instant>,
    /// The keys a person holds down now, by virtual key; kept in memory only, never written anywhere.
    keys_down: Vec<u32>,
    /// The mouse buttons a person holds down now, one bit per button message pair.
    buttons_down: u32,
}

static PERSON: Mutex<Person> = Mutex::new(Person { events: 0, keys: 0, first_ms: None, last: None, keys_down: Vec::new(), buttons_down: 0 });

fn since_start_ms() -> u128 {
    TIMELINE_START.lock().unwrap_or_else(|p| p.into_inner()).map_or(0, |t| t.elapsed().as_millis())
}

/// What a person's device just did.
enum Held {
    Nothing,
    Key { vk: u32, down: bool },
    Button { bit: u32, down: bool },
}

/// Counts one event from a person's device and keeps what they hold down.
fn person_input(key: bool, held: Held) {
    let at = since_start_ms();
    let mut p = PERSON.lock().unwrap_or_else(|p| p.into_inner());
    p.events += 1;
    p.keys += u32::from(key);
    p.first_ms.get_or_insert(at);
    p.last = Some(Instant::now());
    match held {
        Held::Nothing => {}
        Held::Key { vk, down: true } => {
            if !p.keys_down.contains(&vk) {
                p.keys_down.push(vk);
            }
        }
        Held::Key { vk, down: false } => p.keys_down.retain(|k| *k != vk),
        Held::Button { bit, down: true } => p.buttons_down |= bit,
        Held::Button { bit, down: false } => p.buttons_down &= !bit,
    }
}

/// How long a person must have left the keyboard and mouse alone before the kit injects anything.
const QUIET: Duration = Duration::from_millis(1500);
/// How long the kit waits for that before it gives up.
const QUIET_WAIT: Duration = Duration::from_secs(300);

/// Waits until a person has left the keyboard and mouse alone for [`QUIET`] and holds no key or button, so
/// the test's injected input does not interleave with theirs (a person's pointer move between the kit's
/// pointer placement and its click sent the click to another window). Fails the test, injecting nothing
/// more, when that does not happen within [`QUIET_WAIT`].
pub fn quiet_desk() {
    start_watch();
    let started = Instant::now();
    let mut said = false;
    loop {
        let busy = {
            let p = PERSON.lock().unwrap_or_else(|p| p.into_inner());
            !p.keys_down.is_empty() || p.buttons_down != 0 || p.last.is_some_and(|t| t.elapsed() < QUIET)
        };
        if !busy {
            if said {
                note(&format!("kit: the desk is quiet after {} ms", started.elapsed().as_millis()));
            }
            return;
        }
        if !said {
            note("kit: a person is using the keyboard or mouse; waiting until they stop");
            said = true;
        }
        if started.elapsed() > QUIET_WAIT {
            REFUSED.store(true, Ordering::SeqCst);
            panic!("a person kept using the keyboard or mouse for {QUIET_WAIT:?}; nothing more is injected\ntimeline:\n{}", timeline());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Keys the test has pressed and not yet released: no waiting in the middle of its own chord.
static KIT_HELD: Mutex<Vec<u16>> = Mutex::new(Vec::new());

/// For a failure message: whether a person used the keyboard or mouse during this test.
pub fn person_report() -> String {
    let p = PERSON.lock().unwrap_or_else(|p| p.into_inner());
    match p.first_ms {
        None => "No input from a person's keyboard or mouse during this test.".into(),
        Some(first) => format!(
            "A PERSON used the keyboard or mouse during this test: {} events ({} of them keys), the first at +{first} ms. A person's input and the test's injected input share one keyboard state, one pointer and one foreground; see the timeline.",
            p.events, p.keys
        ),
    }
}

/// Whether a person typed during this test: then text the launcher shows may be theirs, and is not printed.
pub fn person_typed() -> bool {
    PERSON.lock().unwrap_or_else(|p| p.into_inner()).keys > 0
}

pub fn note(what: &str) {
    note_prepared(None, what);
}

/// Appends `what` unless it was prepared under a guard count (`prepared`) that is no longer the current one. The
/// count is read under the timeline's lock, so a [`withhold`] either clears the entry or makes it stale.
fn note_prepared(prepared: Option<u64>, what: &str) {
    let ms = since_start_ms();
    let mut t = TIMELINE.lock().unwrap_or_else(|p| p.into_inner());
    if prepared.is_some_and(|g| g != GUARDS.load(Ordering::SeqCst)) {
        return;
    }
    if t.len() < 2000 {
        t.push(format!("+{ms:>6} ms {what}"));
    }
}

/// The recorded timeline, one event per line.
pub fn timeline() -> String {
    redacted(&TIMELINE.lock().unwrap_or_else(|p| p.into_inner()).join("
"))
}

fn restart_timeline() {
    start_watch();
    *TIMELINE_START.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    TIMELINE.lock().unwrap_or_else(|p| p.into_inner()).clear();
    let mut p = PERSON.lock().unwrap_or_else(|p| p.into_inner());
    (p.events, p.keys, p.first_ms) = (0, 0, None);
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    // The count is read before the description is formatted: a guard installed in between makes the entry stale.
    let guards = GUARDS.load(Ordering::SeqCst);
    note_prepared(Some(guards), &format!("foreground -> {}", describe_window(hwnd)));
}

unsafe extern "system" fn on_key(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: the system passes a KBDLLHOOKSTRUCT for this hook.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let dir = if matches!(wp.0 as u32, WM_KEYUP | WM_SYSKEYUP) { "up" } else { "down" };
        if k.flags.0 & LLKHF_INJECTED.0 != 0 {
            note(&format!("key injected vk {:#04x} scan {:#x} {dir}", k.vkCode, k.scanCode));
        } else {
            // Which key a person pressed is not recorded, only that one was.
            person_input(true, Held::Key { vk: k.vkCode, down: dir == "down" });
            note(&format!("key PHYSICAL {dir}"));
        }
    }
    // SAFETY: passing the event on unchanged.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

unsafe extern "system" fn on_mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: the system passes an MSLLHOOKSTRUCT for this hook.
        let m = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        let injected = m.flags & LLMHF_INJECTED != 0;
        let msg = wp.0 as u32;
        if msg == WM_MOUSEMOVE {
            if !injected {
                person_input(false, Held::Nothing);
                let mut at = PHYSICAL_MOVE_AT.lock().unwrap_or_else(|p| p.into_inner());
                if at.is_none_or(|t| t.elapsed() > Duration::from_millis(250)) {
                    *at = Some(Instant::now());
                    drop(at);
                    note(&format!("pointer PHYSICAL move to ({}, {})", m.pt.x, m.pt.y));
                }
            }
        } else {
            let source = if injected { "injected" } else { "PHYSICAL" };
            if !injected {
                let held = match msg {
                    WM_LBUTTONDOWN => Held::Button { bit: 1, down: true },
                    WM_LBUTTONUP => Held::Button { bit: 1, down: false },
                    WM_RBUTTONDOWN => Held::Button { bit: 2, down: true },
                    WM_RBUTTONUP => Held::Button { bit: 2, down: false },
                    WM_MBUTTONDOWN => Held::Button { bit: 4, down: true },
                    WM_MBUTTONUP => Held::Button { bit: 4, down: false },
                    WM_XBUTTONDOWN => Held::Button { bit: 8, down: true },
                    WM_XBUTTONUP => Held::Button { bit: 8, down: false },
                    _ => Held::Nothing,
                };
                person_input(false, held);
            }
            note(&format!("button {source} message {msg:#x} at ({}, {})", m.pt.x, m.pt.y));
        }
    }
    // SAFETY: passing the event on unchanged.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Starts the recording thread once for the test process.
fn start_watch() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: hooks owned by this thread, which pumps messages for them until the process ends.
            unsafe {
                let _ = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);
                let _ = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0);
                let _ = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0);
                let _ = tx.send(());
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });
        let _ = rx.recv_timeout(Duration::from_secs(2));
    });
}

// ------------------------------------------------------------------------------------------------ input

pub fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    }
}

pub fn unicode_input(u: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: u,
                dwFlags: if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Injects `inputs`; returns how many events Windows accepted.
fn send_raw(inputs: &[INPUT]) -> u32 {
    // SAFETY: injecting input structures built here.
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize != inputs.len() {
        note(&format!("SendInput injected {n} of {} events", inputs.len()));
    }
    n
}

/// Keys, after a quiet desk (unless the test is in the middle of its own chord) and checking the foreground
/// window.
pub fn send_keys(inputs: &[INPUT]) {
    if KIT_HELD.lock().unwrap_or_else(|p| p.into_inner()).is_empty() {
        quiet_desk();
    }
    check_keys();
    send_raw(inputs);
    let mut held = KIT_HELD.lock().unwrap_or_else(|p| p.into_inner());
    for i in inputs {
        // SAFETY: every input this kit builds for keys is a keyboard input.
        let ki = unsafe { i.Anonymous.ki };
        if i.r#type != INPUT_KEYBOARD || ki.dwFlags.contains(KEYEVENTF_UNICODE) {
            continue;
        }
        if ki.dwFlags.contains(KEYEVENTF_KEYUP) {
            held.retain(|v| *v != ki.wVk.0);
        } else if !held.contains(&ki.wVk.0) {
            held.push(ki.wVk.0);
        }
    }
}

const MODIFIERS: [VIRTUAL_KEY; 3] = [VK_CONTROL, VK_MENU, VK_SHIFT];

/// Ctrl+Alt+Shift with `vk`, paced like a person presses it; returns right after the last key is released.
fn chord_keys(vk: VIRTUAL_KEY) {
    note(&format!("kit: chord Ctrl+Alt+Shift+{:#04x}, foreground {}", vk.0, describe_window(foreground())));
    let mut down: Vec<INPUT> = MODIFIERS.iter().map(|m| key_input(*m, false)).collect();
    down.push(key_input(vk, false));
    send_keys(&down);
    std::thread::sleep(Duration::from_millis(30));
    send_keys(&[key_input(vk, true)]);
    std::thread::sleep(Duration::from_millis(10));
    let up: Vec<INPUT> = MODIFIERS.iter().map(|m| key_input(*m, true)).collect();
    send_keys(&up);
}

/// The test hotkey, paced like a person presses it.
pub fn hotkey() {
    chord_keys(VK_F9);
    std::thread::sleep(Duration::from_millis(30));
}

/// Another Ctrl+Alt+Shift chord (a changed hotkey).
pub fn hotkey_with(vk: VIRTUAL_KEY) {
    chord_keys(vk);
    std::thread::sleep(Duration::from_millis(30));
}

/// The test hotkey with text `gap` after the chord's release, the characters themselves sent back to back.
pub fn hotkey_then_text(gap: Duration, s: &str) {
    chord_keys(VK_F9);
    if !gap.is_zero() {
        std::thread::sleep(gap);
    }
    for u in s.encode_utf16() {
        send_keys(&[unicode_input(u, false), unicode_input(u, true)]);
    }
}

pub fn press(vk: VIRTUAL_KEY) {
    tap(vk);
    std::thread::sleep(Duration::from_millis(30));
}

/// One key, returning as soon as it is injected.
pub fn tap(vk: VIRTUAL_KEY) {
    send_keys(&[key_input(vk, false), key_input(vk, true)]);
}

pub fn chord(modifier: VIRTUAL_KEY, vk: VIRTUAL_KEY) {
    send_keys(&[key_input(modifier, false), key_input(vk, false), key_input(vk, true), key_input(modifier, true)]);
    std::thread::sleep(Duration::from_millis(30));
}

/// Letters as virtual keys, so an input method sees them as typing.
pub fn type_keys(s: &str) {
    for c in s.chars() {
        let vk = VIRTUAL_KEY(c.to_ascii_uppercase() as u16);
        send_keys(&[key_input(vk, false), key_input(vk, true)]);
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Text as Unicode characters, paced.
pub fn type_text(s: &str) {
    for u in s.encode_utf16() {
        send_keys(&[unicode_input(u, false), unicode_input(u, true)]);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Text as Unicode characters, all in one burst with nothing between them.
pub fn type_burst(s: &str) {
    let inputs: Vec<INPUT> = s.encode_utf16().flat_map(|u| [unicode_input(u, false), unicode_input(u, true)]).collect();
    send_keys(&inputs);
}

fn mouse(flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// A button event that first moves the pointer to the screen point (x, y). Sent in one `SendInput` batch,
/// nothing a person does with their mouse can come between the move and the button: the system does not
/// intersperse other input with a batch.
fn mouse_at(x: i32, y: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    // SAFETY: plain queries.
    let (left, top, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    };
    // The smallest normalised value whose pixel is the wanted one.
    let norm = |v: i32, origin: i32, size: i32| (((i64::from(v - origin) << 16) + i64::from(size) - 1) / i64::from(size)) as i32;
    let mut i = mouse(flags | MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK);
    i.Anonymous.mi.dx = norm(x, left, width);
    i.Anonymous.mi.dy = norm(y, top, height);
    i
}

/// Moves the pointer to (x, y) the way a click does, without pressing anything; for the kit's own test.
pub fn pointer_to(x: i32, y: i32) {
    quiet_desk();
    check_point(x, y);
    send_raw(&[mouse_at(x, y, MOUSE_EVENT_FLAGS(0))]);
}

pub fn click_at(x: i32, y: i32, right: bool) {
    quiet_desk();
    note(&format!("kit: click at ({x}, {y}) over {}", describe_window(window_at(x, y))));
    check_point(x, y);
    // SAFETY: moving the pointer.
    unsafe {
        let _ = SetCursorPos(x, y);
    }
    std::thread::sleep(Duration::from_millis(30));
    check_point(x, y);
    if right {
        send_raw(&[mouse_at(x, y, MOUSEEVENTF_RIGHTDOWN), mouse_at(x, y, MOUSEEVENTF_RIGHTUP)]);
    } else {
        send_raw(&[mouse_at(x, y, MOUSEEVENTF_LEFTDOWN), mouse_at(x, y, MOUSEEVENTF_LEFTUP)]);
    }
    std::thread::sleep(Duration::from_millis(50));
}

pub fn click_client(hwnd: HWND, x: i32, y: i32, right: bool) {
    let mut p = POINT { x, y };
    // SAFETY: plain conversion.
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
    }
    click_at(p.x, p.y, right);
}

/// Presses at a screen point, moves by (dx, dy) in steps, and releases.
pub fn drag(x: i32, y: i32, dx: i32, dy: i32) {
    quiet_desk();
    note(&format!("kit: drag from ({x}, {y}) by ({dx}, {dy})"));
    check_point(x, y);
    // SAFETY: moving the pointer and injecting button events.
    unsafe {
        let _ = SetCursorPos(x, y);
        std::thread::sleep(Duration::from_millis(50));
        check_point(x, y);
        send_raw(&[mouse_at(x, y, MOUSEEVENTF_LEFTDOWN)]);
        for i in 1..=10 {
            std::thread::sleep(Duration::from_millis(20));
            let _ = SetCursorPos(x + dx * i / 10, y + dy * i / 10);
            send_raw(&[mouse(MOUSEEVENTF_MOVE)]);
        }
        std::thread::sleep(Duration::from_millis(50));
        send_raw(&[mouse_at(x + dx, y + dy, MOUSEEVENTF_LEFTUP)]);
    }
    std::thread::sleep(Duration::from_millis(100));
}

// ---------------------------------------------------------------------------------------------- windows

pub fn foreground() -> HWND {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }
}

pub fn find(class: &str, title: &str) -> Option<HWND> {
    // SAFETY: plain query.
    unsafe { FindWindowW(&HSTRING::from(class), &HSTRING::from(title)).ok().filter(|h| !h.is_invalid()) }
}

pub fn title_of(h: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: the buffer outlives the call.
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer outlives the call.
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn text_of(h: HWND) -> String {
    let mut buf = [0u16; 1024];
    // SAFETY: the buffer outlives the call.
    let n = unsafe { SendMessageW(h, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))) };
    String::from_utf16_lossy(&buf[..n.0.max(0) as usize])
}

pub fn edit_of(top: HWND) -> HWND {
    // SAFETY: plain query.
    unsafe { FindWindowExW(Some(top), None, w!("EDIT"), PCWSTR::null()).unwrap_or_default() }
}

pub fn close(h: HWND) {
    // SAFETY: asking a window to close.
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn is_shown(h: HWND) -> bool {
    // SAFETY: plain query.
    unsafe { IsWindowVisible(h).as_bool() }
}

pub fn rect_of(h: HWND) -> RECT {
    let mut rc = RECT::default();
    // SAFETY: plain query.
    unsafe {
        let _ = GetWindowRect(h, &mut rc);
    }
    rc
}

pub fn wait_until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    f()
}

/// Top-level windows of a class whose title contains `part`.
pub fn windows_of(class: &str, part: &str) -> Vec<HWND> {
    struct Find<'a> {
        class: &'a str,
        part: &'a str,
        out: Vec<HWND>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> ft_launcher_win::windows::core::BOOL {
        // SAFETY: `l` is the address of the `Find` below, alive for the whole enumeration.
        let f = unsafe { &mut *(l.0 as *mut Find) };
        if class_of(h) == f.class && title_of(h).contains(f.part) {
            f.out.push(h);
        }
        true.into()
    }
    let mut f = Find { class, part, out: Vec::new() };
    // SAFETY: the callback only reads window facts and pushes into `f`.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut _ as isize));
    }
    f.out
}

/// Top-level windows of a class that belong to a process.
pub fn windows_of_process(class: &str, pid: u32) -> Vec<HWND> {
    windows_of(class, "").into_iter().filter(|h| pid_of(*h) == pid).collect()
}

// ---------------------------------------------------------------------------------------- file manager

/// A file manager window as the shell lists it: its folder and what is selected in it.
#[derive(Debug)]
pub struct FolderWindow {
    pub hwnd: HWND,
    pub folder: Option<PathBuf>,
    pub selected: Vec<PathBuf>,
}

/// The file manager windows open now, read through the shell's window list and each window's folder view.
pub fn folder_windows() -> Vec<FolderWindow> {
    use ft_launcher_win::windows::Win32::System::Com::{IServiceProvider, CLSCTX_ALL};
    use ft_launcher_win::windows::Win32::System::Variant::VARIANT;
    use ft_launcher_win::windows::Win32::UI::Shell::{
        IFolderView, IFolderView2, IPersistFolder2, IShellItem, IShellWindows, IWebBrowserApp, SHCreateItemFromIDList, ShellWindows,
        SIGDN_FILESYSPATH,
    };
    com();
    let path_of = |item: &IShellItem| -> Option<PathBuf> {
        // SAFETY: a COM call; the string is freed right after it is read.
        unsafe {
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = name.to_string().ok();
            CoTaskMemFree(Some(name.0 as *const _));
            s.map(PathBuf::from)
        }
    };
    let mut out = Vec::new();
    // SAFETY: COM calls on this thread's apartment; every out value is owned by the wrappers or freed here.
    unsafe {
        let Ok(list) = CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL) else { return out };
        for i in 0..list.Count().unwrap_or(0) {
            let Ok(item) = list.Item(&VARIANT::from(i)) else { continue };
            let Ok(browser) = item.cast::<IWebBrowserApp>() else { continue };
            let Ok(h) = browser.HWND() else { continue };
            let hwnd = HWND(h.0 as *mut _);
            // The folder view is offered as a service under its own interface id.
            let view = browser.cast::<IServiceProvider>().ok().and_then(|p| p.QueryService::<IFolderView2>(&IFolderView::IID).ok());
            let Some(view) = view else {
                out.push(FolderWindow { hwnd, folder: None, selected: Vec::new() });
                continue;
            };
            let folder = view.GetFolder::<IPersistFolder2>().ok().and_then(|f| f.GetCurFolder().ok()).and_then(|pidl| {
                let item = SHCreateItemFromIDList::<IShellItem>(pidl).ok();
                CoTaskMemFree(Some(pidl as *const _));
                item.and_then(|i| path_of(&i))
            });
            let mut selected = Vec::new();
            if let Ok(sel) = view.GetSelection(false) {
                for j in 0..sel.GetCount().unwrap_or(0) {
                    if let Some(p) = sel.GetItemAt(j).ok().and_then(|i| path_of(&i)) {
                        selected.push(p);
                    }
                }
            }
            out.push(FolderWindow { hwnd, folder, selected });
        }
    }
    out
}

/// Whether two paths name the same file or folder, whatever their spelling.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let c = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_lowercase();
    c(a) == c(b)
}

/// The file manager windows that were not open in `before` and show `folder`.
pub fn new_folder_windows(before: &[HWND], folder: &Path) -> Vec<FolderWindow> {
    folder_windows().into_iter().filter(|w| !before.contains(&w.hwnd) && w.folder.as_deref().is_some_and(|f| same_path(f, folder))).collect()
}

/// Closes only the file manager windows this test opened on its own folder.
pub fn close_new_folder_windows(before: &[HWND], folder: &Path) {
    for w in new_folder_windows(before, folder) {
        close(w.hwnd);
    }
}

// ------------------------------------------------------------------------------------------------ desk

/// The desk a test works on: an editor probe in front, and on drop the operator's foreground window and
/// pointer put back.
pub struct Desk {
    saved_window: HWND,
    saved_pointer: POINT,
    _editor_child: ChildGuard,
    pub editor: HWND,
}

impl Desk {
    pub fn new() -> Desk {
        let mut saved_pointer = POINT::default();
        // SAFETY: plain query.
        unsafe {
            let _ = GetCursorPos(&mut saved_pointer);
        }
        let saved_window = foreground();
        restart_timeline();
        note(&format!("desk: foreground {}", describe_window(saved_window)));
        let title = format!("ft-probe editor {}", std::process::id());
        // Guarded from the start: a failed wait below still ends the editor.
        let editor_child = ChildGuard::spawn(Command::new(env!("CARGO_BIN_EXE_ft-probe")).args(["editor", &title, "120", "120"]));
        let mut editor = HWND::default();
        assert!(
            wait_until(WAIT, || {
                editor = find("FtProbe", &title).unwrap_or_default();
                !editor.is_invalid() && !edit_of(editor).is_invalid()
            }),
            "the editor probe window"
        );
        DESK_EDITOR.store(editor.0 as isize, Ordering::SeqCst);
        let desk = Desk { saved_window, saved_pointer, _editor_child: editor_child, editor };
        desk.focus_editor();
        desk
    }

    /// Clicks the editor to the front.
    pub fn focus_editor(&self) {
        click_client(self.editor, 200, 100, false);
        assert!(
            wait_until(WAIT, || foreground() == self.editor),
            "the editor probe in front; {}
editor {}; {}
timeline:
{}",
            person_report(),
            describe_window(self.editor),
            desk_report(),
            timeline()
        );
    }

    pub fn editor_text(&self) -> String {
        text_of(edit_of(self.editor))
    }
}

/// Brings the current desk's editor to the front when the foreground is not a window the test drives.
pub fn front_editor_if_needed() {
    if driven(foreground()) {
        return;
    }
    let editor = HWND(DESK_EDITOR.load(Ordering::SeqCst) as *mut _);
    if !editor.is_invalid() {
        note("kit: the foreground is not driven; clicking the editor");
        click_client(editor, 200, 100, false);
        let front = wait_until(WAIT, || foreground() == editor);
        note(&format!("kit: editor in front {front}"));
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        // For a series run: one line per test saying whether a person's input arrived during it.
        if let Ok(path) = std::env::var("FT_DESKTOP_PERSON_LOG") {
            let name = std::thread::current().name().unwrap_or("?").to_string();
            let line = format!("{name}: {}
", person_report());
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
        // Only when the editor is really under the point: a drop must never click the operator's windows.
        let mut p = POINT { x: 200, y: 100 };
        // SAFETY: plain conversion.
        unsafe {
            let _ = ClientToScreen(self.editor, &mut p);
        }
        if !REFUSED.load(Ordering::SeqCst) && driven(window_at(p.x, p.y)) {
            // SAFETY: moving the pointer and clicking the editor.
            unsafe {
                let _ = SetCursorPos(p.x, p.y);
            }
            std::thread::sleep(Duration::from_millis(30));
            if driven(window_at(p.x, p.y)) {
                send_raw(&[mouse_at(p.x, p.y, MOUSEEVENTF_LEFTDOWN), mouse_at(p.x, p.y, MOUSEEVENTF_LEFTUP)]);
                wait_until(Duration::from_secs(2), || foreground() == self.editor);
            }
        }
        // SAFETY: asking the editor (now in front) to hand the foreground back, then putting the pointer back.
        unsafe {
            let _ = SendMessageW(self.editor, WM_APP + 1, Some(WPARAM(self.saved_window.0 as usize)), Some(LPARAM(0)));
        }
        wait_until(Duration::from_secs(2), || foreground() == self.saved_window);
        DESK_EDITOR.store(0, Ordering::SeqCst);
        close(self.editor);
        // SAFETY: putting the pointer back.
        unsafe {
            let _ = SetCursorPos(self.saved_pointer.x, self.saved_pointer.y);
        }
    }
}

// -------------------------------------------------------------------------------------------- launcher

/// Where one launcher keeps its data and finds its sources.
pub struct Setup {
    pub root: Temp,
    pub data: PathBuf,
    pub start_menu: PathBuf,
    pub desktop: PathBuf,
    /// The public desktop source; not scanned when `None`.
    pub desktop_common: Option<PathBuf>,
    pub settings: Settings,
    pub packaged: bool,
    pub detach_input_method: bool,
    pub record: PathBuf,
    /// The history hotkey written to `clipboard.json`: an unusual chord, never the default Alt+Shift+V.
    pub history_hotkey: Hotkey,
    /// The summon gate refuses while this file exists (`--gate-file`).
    pub gate: PathBuf,
    /// Every work area cut to this size (`--work-area`).
    pub work_area: Option<(i32, i32)>,
    /// 默认取用动作 is 仅复制 (02's REQ-278, CP-06).
    pub copy_only: bool,
    /// 记录剪贴板历史 is off (02's REQ-208; 03's REQ-327).
    pub recording_off: bool,
    /// 03: the only files a terminal start really starts (`FT_TEST_HELPERS`): the test's own copies of the probe.
    /// Every other start is recorded and starts nothing.
    pub helpers: Vec<PathBuf>,
    /// 03: the clipboard history's engine never starts (`FT_TEST_ENGINE_FAIL`), so copy path writes directly.
    pub engine_fail: bool,
}

impl Setup {
    pub fn new(name: &str) -> Setup {
        let root = Temp::new(name);
        let data = root.dir("data");
        let start_menu = root.dir("menu");
        let desktop = root.dir("desktop");
        let record = root.0.join("probe-record.txt");
        let settings = Settings { hotkey: HOTKEY, ..Settings::default() };
        let gate = root.0.join("gate");
        Setup {
            root,
            data,
            start_menu,
            desktop,
            desktop_common: None,
            settings,
            packaged: false,
            detach_input_method: true,
            record,
            history_hotkey: HISTORY_HOTKEY,
            gate,
            work_area: None,
            copy_only: false,
            recording_off: false,
            helpers: Vec::new(),
            engine_fail: false,
        }
    }

    pub fn write_user_data(&self, u: &UserData) {
        std::fs::write(self.data.join(USER_DATA_FILE), encode_user_data(u)).unwrap();
    }

    pub fn write_settings(&self) {
        std::fs::write(self.data.join(SETTINGS_FILE), encode_settings(&self.settings)).unwrap();
        self.write_clip_settings(self.history_hotkey);
    }

    /// `clipboard.json` with this history hotkey and every other setting at its default, written as the file's
    /// own JSON so the tests read the format from outside.
    pub fn write_clip_settings(&self, hk: Hotkey) {
        let mut take = if self.copy_only { r#", "default_take": "CopyOnly""# } else { "" }.to_string();
        if self.recording_off {
            take.push_str(r#", "record": false"#);
        }
        let text = format!(
            r#"{{ "v": 1, "data": {{ "hotkey": {{ "ctrl": {}, "alt": {}, "shift": {}, "win": {}, "virtual_key": {} }}{take} }} }}"#,
            hk.ctrl, hk.alt, hk.shift, hk.win, hk.virtual_key
        );
        std::fs::write(self.data.join("clipboard.json"), text).unwrap();
    }

    /// `actions.json`, 03's settings, with this text as it is: the tests write the format from outside.
    pub fn write_actions_json(&self, text: &str) {
        std::fs::write(self.data.join("actions.json"), text).unwrap();
    }

    pub fn state_file(&self) -> PathBuf {
        self.data.join("test-state.txt")
    }

    /// The launcher command for this setup.
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_finaltools"));
        cmd.arg("--data-dir").arg(&self.data);
        cmd.arg("--state-file").arg(self.state_file());
        cmd.arg("--start-menu-user").arg(&self.start_menu);
        cmd.args(["--start-menu-common", "none"]);
        cmd.arg("--desktop-user").arg(&self.desktop);
        match &self.desktop_common {
            Some(d) => cmd.arg("--desktop-common").arg(d),
            None => cmd.args(["--desktop-common", "none"]),
        };
        if !self.packaged {
            cmd.arg("--no-packaged");
        }
        if self.detach_input_method {
            cmd.arg("--no-ime");
        }
        cmd.arg("--gate-file").arg(&self.gate);
        if let Some((w, h)) = self.work_area {
            cmd.arg("--work-area").arg(format!("{w}x{h}"));
        }
        cmd.env("FT_PROBE_RECORD", &self.record);
        match self.helpers.is_empty() {
            true => cmd.env_remove("FT_TEST_HELPERS"),
            false => cmd.env("FT_TEST_HELPERS", std::env::join_paths(&self.helpers).expect("helper paths join")),
        };
        match self.engine_fail {
            true => cmd.env("FT_TEST_ENGINE_FAIL", "1"),
            false => cmd.env_remove("FT_TEST_ENGINE_FAIL"),
        };
        cmd
    }

    /// Starts a launcher and waits until its window exists, without waiting for its sources.
    pub fn launch(&self) -> Launcher {
        self.write_settings();
        let _ = std::fs::remove_file(self.state_file());
        let child = ChildGuard::spawn(&mut self.command());
        let mut l = Launcher { child: Some(child), state: self.state_file(), hwnd: HWND::default(), log: self.data.join("launcher.log") };
        let title = ft_launcher_win::instance::window_title(&self.data);
        let mut hwnd = HWND::default();
        assert!(
            wait_until(WAIT, || {
                hwnd = find(ft_launcher_win::instance::CLASS, &title).unwrap_or_default();
                !hwnd.is_invalid()
            }),
            "the launcher window"
        );
        l.hwnd = hwnd;
        l
    }

    pub fn start(&self) -> Launcher {
        let l = self.launch();
        l.wait("the catalog scanned", |s| s.all_scanned);
        l
    }

    /// [`Setup::start`], then, before any input, proof that this is a desktop-tests build: only such a build writes
    /// its state, and it names itself in it. A normal build, which holds the power calls, never gets the input.
    pub fn start_test_build(&self) -> Launcher {
        let l = self.start();
        let s = l.state();
        assert_eq!(s.build.as_deref(), Some("desktop-tests"), "not a desktop-tests build: no input is sent");
        l
    }

    /// [`Setup::start`] on the files as the test left them in the data folder: nothing is written first.
    pub fn start_as_written(&self) -> Launcher {
        let _ = std::fs::remove_file(self.state_file());
        let child = ChildGuard::spawn(&mut self.command());
        let mut l = Launcher { child: Some(child), state: self.state_file(), hwnd: HWND::default(), log: self.data.join("launcher.log") };
        let title = ft_launcher_win::instance::window_title(&self.data);
        let mut hwnd = HWND::default();
        assert!(
            wait_until(WAIT, || {
                hwnd = find(ft_launcher_win::instance::CLASS, &title).unwrap_or_default();
                !hwnd.is_invalid()
            }),
            "the launcher window"
        );
        l.hwnd = hwnd;
        l.wait("the catalog scanned", |s| s.all_scanned);
        l
    }
}

/// A hotkey this test process holds, so the launcher cannot register it; released when dropped, on the thread that
/// took it.
pub struct HeldChord {
    id: i32,
    /// The system gave the chord to this process.
    pub granted: bool,
}

/// Takes `mods`+`vk` as a thread hotkey of the test process.
pub fn hold_chord(mods: HOT_KEY_MODIFIERS, vk: u32) -> HeldChord {
    static NEXT: AtomicIsize = AtomicIsize::new(0x3E00);
    let id = NEXT.fetch_add(1, Ordering::SeqCst) as i32;
    // SAFETY: a thread hotkey of this process, released by the guard.
    let granted = unsafe { RegisterHotKey(None, id, mods, vk) }.is_ok();
    HeldChord { id, granted }
}

impl Drop for HeldChord {
    fn drop(&mut self) {
        if self.granted {
            // SAFETY: releasing the hotkey this guard took, on the thread that took it.
            unsafe {
                let _ = UnregisterHotKey(None, self.id);
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub section: String,
    pub name: String,
    pub alias: String,
    pub broken: bool,
}

/// What the launcher reports about its view. Whether the window is shown is read from the real window, never
/// from here.
#[derive(Clone, Default)]
pub struct State {
    pub text: String,
    pub rect: (i32, i32, i32, i32),
    pub selected: Option<usize>,
    pub rows: Vec<Row>,
    pub status: Option<String>,
    pub headers: Vec<String>,
    pub menu: Option<Vec<String>>,
    pub notice: Option<String>,
    pub all_scanned: bool,
    pub entries: usize,
    /// hidden, launcher or history.
    pub mode: String,
    /// The window the focus goes back to (02's REQ-287), as a handle value.
    pub origin: Option<isize>,
    pub htext: String,
    /// The rows wait for the answer to the current query; until it comes they are the previous query's.
    pub hsearching: bool,
    pub hfilter: String,
    pub hselected: Option<usize>,
    pub htop: usize,
    pub hstatus: Option<String>,
    /// Monitor, x, y, width, height, rows, preview shown.
    pub hplace: Vec<i32>,
    pub hrows: Vec<HRow>,
    /// Item id, info, and what the preview holds.
    pub hpreview: Option<String>,
    /// REQ-298's counts: total, text, image, files, pinned.
    pub hreadouts: Vec<u32>,
    /// The preview's first piece shown, its number of pieces, and the last piece's length.
    pub hscroll: Vec<usize>,
    /// The clear dialog while it is open, by the command that opened it.
    pub dialog: Option<String>,
    /// 03: the action lines, in line order.
    pub actions: Vec<ActionLine>,
    /// 03: the selected pick, by its list (`row` or `action`) and its index there.
    pub pick: Option<(String, usize)>,
    /// 03: every address the test build was handed instead of a browser, oldest first.
    pub opened: Vec<String>,
    /// 03: every network path the test build was handed instead of Explorer, oldest first.
    pub explorer: Vec<String>,
    /// 03: `desktop-tests` when a desktop-tests build wrote this state; a normal build writes none.
    pub build: Option<String>,
    /// 03: the confirm step while it shows: the action's id and the selected choice (`cancel` or `proceed`).
    pub confirm: Option<(String, String)>,
    /// 03: the confirm step was reported on the screen: input made after this chooses (REQ-311).
    pub step_shown: bool,
    /// 03: every power action the test build recorded instead of running it, by id, oldest first.
    pub ran: Vec<String>,
    /// 03: the kind of every line of the view in order (`header`, `status`, `row` or `action`), from the first.
    pub lines: Vec<String>,
    /// 03: what is attached, as the chip shows it.
    pub attached: Option<AttachedLine>,
    /// 03: the window in front at summon: its program, and its folder, why it has none, or `-` for no file manager.
    pub front: Option<(String, String)>,
    /// 03: whether a frame displayed the front copy path row, and the front terminal row.
    pub front_shown: (bool, bool),
    /// 03: how many times copy path's direct write found the clipboard held by another program.
    pub direct_opens_failed: u32,
    /// 03: whether the direct write's own window owned the clipboard right after the text was set.
    pub direct_owner_ok: Option<bool>,
    /// 03: every terminal start the test build recorded instead of making it, oldest first.
    pub started: Vec<StartedLine>,
    /// 03: how many screenshots the test build recorded instead of starting the snipping tool.
    pub snipped: u32,
    /// 03: window info is up.
    pub info_up: bool,
    /// 03: window info's lines while it is up: label and value, in order.
    pub info: Vec<(String, String)>,
    /// 03: the colour picker's phase while one runs: `starting` or `up`.
    pub picker: Option<String>,
    /// 04: what each settings group runs, by group (`launcher`, `clipboard`, `actions`, `preferences`), as compact
    /// JSON.
    pub settings: BTreeMap<String, String>,
}

/// 03's colour notice begins with this; the value after it is a picked colour.
const PICKED: &str = "已复制颜色值";

/// Withholds what came from a person's screen: window info's values (a title, a program's path) and a picked colour
/// show as withheld, the labels and the rest as they are; while a [`Withholding`] lives, also the history's texts,
/// the attached label and every value it names. Tests compare the fields themselves.
impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shown = if f.alternate() { format!("{:#?}", StateFields(self)) } else { format!("{:?}", StateFields(self)) };
        f.write_str(&redacted(&shown))
    }
}

/// [`State`]'s fields for its `Debug`.
struct StateFields<'a>(&'a State);

impl std::fmt::Debug for StateFields<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let this = self.0;
        let private = withholding();
        let hrows: Vec<HRow> = this
            .hrows
            .iter()
            .map(|r| if private { HRow { text: "(withheld)".into(), ..r.clone() } } else { r.clone() })
            .collect();
        let hpreview = this.hpreview.as_ref().map(|p| if private { "(withheld)".to_string() } else { p.clone() });
        let attached = this.attached.as_ref().map(|a| if private { AttachedLine { label: "(withheld)".into(), ..a.clone() } } else { a.clone() });
        let notice = this.notice.as_deref().map(|n| {
            if private {
                "(withheld)".to_string()
            } else if n.starts_with(PICKED) {
                format!("{PICKED} (value withheld)")
            } else {
                n.to_string()
            }
        });
        let actions: Vec<ActionLine> =
            this.actions.iter().map(|a| if private { ActionLine { target: "(withheld)".into(), ..a.clone() } } else { a.clone() }).collect();
        let front = this.front.as_ref().map(|(program, folder)| (program.clone(), if private { "(withheld)".to_string() } else { folder.clone() }));
        let addresses = |v: &Vec<String>| -> Vec<String> { if private { vec!["(withheld)".to_string(); v.len()] } else { v.clone() } };
        let (opened, explorer) = (addresses(&this.opened), addresses(&this.explorer));
        let info: Vec<String> = this.info.iter().map(|(label, _)| format!("{label}: (withheld)")).collect();
        // Edit contents can be pasted without a key being typed, so a guard withholds both whatever was seen.
        let edit = |t: &String| if private { "(withheld)".to_string() } else { t.clone() };
        let (text, htext) = (edit(&this.text), edit(&this.htext));
        f.debug_struct("State")
            .field("text", &text)
            .field("rect", &this.rect)
            .field("selected", &this.selected)
            .field("rows", &this.rows)
            .field("status", &this.status)
            .field("headers", &this.headers)
            .field("menu", &this.menu)
            .field("notice", &notice)
            .field("all_scanned", &this.all_scanned)
            .field("entries", &this.entries)
            .field("mode", &this.mode)
            .field("origin", &this.origin)
            .field("htext", &htext)
            .field("hsearching", &this.hsearching)
            .field("hfilter", &this.hfilter)
            .field("hselected", &this.hselected)
            .field("htop", &this.htop)
            .field("hstatus", &this.hstatus)
            .field("hplace", &this.hplace)
            .field("hrows", &hrows)
            .field("hpreview", &hpreview)
            .field("hreadouts", &this.hreadouts)
            .field("hscroll", &this.hscroll)
            .field("dialog", &this.dialog)
            .field("actions", &actions)
            .field("pick", &this.pick)
            .field("opened", &opened)
            .field("explorer", &explorer)
            .field("build", &this.build)
            .field("confirm", &this.confirm)
            .field("step_shown", &this.step_shown)
            .field("ran", &this.ran)
            .field("lines", &this.lines)
            .field("attached", &attached)
            .field("front", &front)
            .field("front_shown", &this.front_shown)
            .field("direct_opens_failed", &this.direct_opens_failed)
            .field("direct_owner_ok", &this.direct_owner_ok)
            .field("started", &this.started)
            .field("snipped", &this.snipped)
            .field("info_up", &this.info_up)
            .field("info", &info)
            .field("picker", &this.picker)
            .finish()
    }
}

/// A terminal start the test build recorded. Its `Debug` prints only whether it was the custom command and how many
/// arguments it had; tests compare its fields.
#[derive(Clone, Default, PartialEq)]
pub struct StartedLine {
    pub custom: bool,
    pub exe: String,
    pub dir: String,
    pub args: Vec<String>,
}

impl std::fmt::Debug for StartedLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartedLine").field("custom", &self.custom).field("args", &self.args.len()).finish_non_exhaustive()
    }
}

/// 03's attached content as the state file reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttachedLine {
    /// `text` or `files`.
    pub kind: String,
    /// Characters of the text, or the number of files.
    pub count: usize,
    /// The chip's label.
    pub label: String,
    /// The age, in ms, the tap gave the copy at its summon; `None` for a paste.
    pub age_ms: Option<u32>,
}

/// One action line as the state file reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionLine {
    /// Recognized or WebSearch.
    pub section: String,
    pub name: String,
    /// The action's id, such as `open-url`.
    pub kind: String,
    /// What the line shows under the name: the address, the path, or the searched text.
    pub target: String,
}

/// One row of the history list as the state file reports it.
#[derive(Clone, Debug, Default)]
pub struct HRow {
    pub kind: String,
    pub zone: String,
    pub text: String,
    pub marks: Vec<u32>,
    pub thumb: bool,
    /// The source application the row shows (REQ-259).
    pub source: String,
}

impl State {
    pub fn names(&self) -> Vec<&str> {
        self.rows.iter().map(|r| r.name.as_str()).collect()
    }
    pub fn section(&self, s: &str) -> Vec<&str> {
        self.rows.iter().filter(|r| r.section == s).map(|r| r.name.as_str()).collect()
    }
}

/// A value the test build escaped to keep it one field of one line: `\\`, `\t`, `\n` and `\r`.
fn unescaped(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn parse(text: &str) -> Option<State> {
    let mut s = State::default();
    let mut complete = false;
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if matches!(f[0], "header" | "status" | "row" | "action") {
            s.lines.push(f[0].to_string());
        }
        match f[0] {
            "text" => s.text = f.get(1).unwrap_or(&"").to_string(),
            "rect" => {
                let n: Vec<i32> = f[1..].iter().map(|x| x.parse().unwrap()).collect();
                s.rect = (n[0], n[1], n[2], n[3]);
            }
            "selected" => s.selected = f.get(1).and_then(|x| x.parse().ok()),
            "row" => s.rows.push(Row {
                section: f[1].to_string(),
                name: f[2].to_string(),
                alias: f[3].to_string(),
                broken: f[4] == "1",
            }),
            "status" => s.status = Some(f[1..].join("\t")),
            "header" => s.headers.push(f[1].to_string()),
            "menu" => s.menu = Some(f[1..].iter().map(|x| x.to_string()).collect()),
            "notice" => s.notice = Some(f[1..].join("\t")),
            "mode" => s.mode = f[1].to_string(),
            "origin" => s.origin = f[1].parse().ok(),
            "htext" => s.htext = f.get(1).unwrap_or(&"").to_string(),
            "hsearching" => s.hsearching = f[1] == "1",
            "hfilter" => s.hfilter = f[1].to_string(),
            "hselected" => s.hselected = f[1].parse().ok(),
            "htop" => s.htop = f[1].parse().unwrap_or(0),
            "hstatus" => s.hstatus = (f[1] != "-").then(|| f[1].to_string()),
            "hplace" => s.hplace = f[1..].iter().filter_map(|x| x.parse().ok()).collect(),
            "hrow" => s.hrows.push(HRow {
                kind: f[1].to_string(),
                zone: f[2].to_string(),
                text: f[3].to_string(),
                marks: f[4].split(',').filter_map(|x| x.parse().ok()).collect(),
                thumb: f.get(5) == Some(&"1"),
                source: f.get(6).unwrap_or(&"").to_string(),
            }),
            "hpreview" => s.hpreview = (f[1] != "-").then(|| f[1..].join("\t")),
            "hscroll" => s.hscroll = f[1..].iter().filter_map(|x| x.parse().ok()).collect(),
            "hreadouts" => s.hreadouts = f[1..].iter().filter_map(|x| x.parse().ok()).collect(),
            "dialog" => s.dialog = f.get(2).map(|x| x.to_string()),
            "action" => s.actions.push(ActionLine {
                section: f[1].to_string(),
                name: f[2].to_string(),
                kind: f[3].to_string(),
                target: f[4..].join("	"),
            }),
            "pick" => s.pick = f.get(2).and_then(|i| Some((f[1].to_string(), i.parse().ok()?))),
            "opened" => s.opened.push(f[1..].join("	")),
            "explorer" => s.explorer.push(f[1..].join("	")),
            "build" => s.build = f.get(1).map(|x| x.to_string()),
            "confirm" => {
                s.confirm = f.get(2).map(|c| (f[1].to_string(), c.to_string()));
                s.step_shown = f.get(3) == Some(&"shown");
            }
            "ran" => s.ran.push(f[1..].join("\t")),
            "attached" => {
                s.attached = Some(AttachedLine {
                    kind: f[1].to_string(),
                    count: f[2].parse().unwrap_or(0),
                    label: f[3].to_string(),
                    age_ms: f.get(4).and_then(|a| a.parse().ok()),
                });
            }
            "front" => s.front = Some((f[1].to_string(), f[2..].join("\t"))),
            "front_shown" => s.front_shown = (f.get(1) == Some(&"1"), f.get(2) == Some(&"1")),
            "direct_opens_failed" => s.direct_opens_failed = f[1].parse().unwrap_or(0),
            "direct_owner_ok" => {
                s.direct_owner_ok = match f[1] {
                    "1" => Some(true),
                    "0" => Some(false),
                    _ => None,
                }
            }
            "started" => s.started.push(StartedLine {
                custom: f[1] == "custom",
                exe: f[2].to_string(),
                dir: f[3].to_string(),
                args: if f.len() == 5 && f[4].is_empty() { Vec::new() } else { f[4..].iter().map(|x| x.to_string()).collect() },
            }),
            "snipped" => s.snipped += 1,
            "info" => s.info_up = f.get(1) == Some(&"up"),
            "info_line" => s.info.push((f.get(1).unwrap_or(&"").to_string(), unescaped(f.get(2).unwrap_or(&"")))),
            "picker" => s.picker = f.get(1).map(|x| x.to_string()),
            // A shorter row, such as a piece of a notice split by a line break, falls to the arm for unknown lines.
            "settings" if f.len() >= 3 => {
                s.settings.insert(f[1].to_string(), f[2..].join("\t"));
            }
            "catalog" => {
                s.entries = f[1].parse().unwrap_or(0);
                s.all_scanned = f.get(2) == Some(&"1");
                // The last line the launcher writes.
                complete = true;
            }
            _ => {}
        }
    }
    complete.then_some(s)
}

pub struct Launcher {
    child: Option<ChildGuard>,
    state: PathBuf,
    log: PathBuf,
    pub hwnd: HWND,
}

impl Launcher {
    /// The launcher's log as written so far (with `FT_TRACE_CLIPBOARD` set at its start, the paste's trace too).
    pub fn log_text(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// The reported view; `None` when it cannot be read (yet).
    pub fn try_state(&self) -> Option<State> {
        std::fs::read_to_string(&self.state).ok().and_then(|t| parse(&t))
    }

    /// The reported view; a state that cannot be read fails the test.
    pub fn state(&self) -> State {
        let mut s = None;
        wait_until(WAIT, || {
            s = self.try_state();
            s.is_some()
        });
        s.expect("the launcher's state could not be read")
    }

    /// Whether the launcher window is shown, from the window itself.
    pub fn shown(&self) -> bool {
        is_shown(self.hwnd)
    }

    pub fn pid(&self) -> u32 {
        self.child.as_ref().map_or(0, |c| c.0.id())
    }

    /// Whether the launcher's notice window is on screen.
    pub fn notice_shown(&self) -> bool {
        windows_of_process("FinalTools.Notice", self.pid()).into_iter().any(is_shown)
    }

    /// Waits for a reported state; panics with the last state seen. A state that cannot be read never passes.
    pub fn wait(&self, what: &str, pred: impl Fn(&State) -> bool) -> State {
        self.wait_for(WAIT, what, pred)
    }

    pub fn wait_for(&self, within: Duration, what: &str, pred: impl Fn(&State) -> bool) -> State {
        let mut last = None;
        let ok = wait_until(within, || {
            last = self.try_state();
            last.as_ref().is_some_and(&pred)
        });
        let log = launcher_log(&self.log);
        let shown_state = match &last {
            Some(s) if person_typed() => {
                let mut s = s.clone();
                s.text = "(withheld: a person typed during this test)".into();
                format!("{s:#?}")
            }
            other => format!("{other:#?}"),
        };
        assert!(ok, "{what}: not reached within {within:?}; {}
last state {shown_state}
launcher window: {}
{}
timeline:
{}
launcher log:
{log}", person_report(), describe_window(self.hwnd), desk_report(), timeline());
        last.unwrap()
    }

    /// Waits until the window is shown and the reported state passes `pred`.
    pub fn wait_shown(&self, what: &str, pred: impl Fn(&State) -> bool) -> State {
        self.wait(what, |s| self.shown() && pred(s))
    }

    /// Waits until a confirm step is reported on the screen, then 50 ms more: input made in the same tick of the
    /// message clock as that report cannot be ordered against it and chooses nothing (03's REQ-311).
    pub fn wait_step(&self, what: &str) -> State {
        let s = self.wait_shown(what, |s| s.confirm.is_some() && s.step_shown);
        std::thread::sleep(Duration::from_millis(50));
        s
    }

    /// Waits until the window is hidden, from the window itself.
    pub fn wait_hidden(&self, what: &str) {
        assert!(wait_until(WAIT, || !self.shown()), "{what}: the window is still shown");
    }

    pub fn edit(&self) -> HWND {
        edit_of(self.hwnd)
    }

    pub fn summon(&self) -> State {
        front_editor_if_needed();
        hotkey();
        let s = self.wait_shown("summoned", |_| true);
        assert!(wait_until(WAIT, || foreground() == self.hwnd), "the launcher in front; {}
{}
timeline:
{}", person_report(), desk_report(), timeline());
        s
    }

    /// Types a query into a shown launcher and waits for the view of exactly that text.
    pub fn search(&self, q: &str) -> State {
        type_text(q);
        self.wait(&format!("results for {q:?}"), |s| s.text == q)
    }

    pub fn clear(&self) {
        if !self.state().text.is_empty() {
            press(VK_ESCAPE);
            self.wait("input cleared", |s| s.text.is_empty());
        }
    }

    pub fn alive(&mut self) -> bool {
        self.child.as_mut().is_some_and(|c| c.0.try_wait().ok().flatten().is_none())
    }

    /// Opens the item menu of the selected row from the keyboard, chooses the item with this label and
    /// returns the menu's labels.
    pub fn choose(&self, label: &str) -> Vec<String> {
        press(VK_APPS);
        let s = self.wait("item menu shown", |s| s.menu.is_some());
        let items = s.menu.unwrap();
        let i = items.iter().position(|x| x == label).unwrap_or_else(|| panic!("menu item {label:?} not in {items:?}"));
        for _ in 0..=i {
            press(VK_DOWN);
        }
        press(VK_RETURN);
        items
    }

    pub fn quit(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            if !self.hwnd.is_invalid() {
                close(self.hwnd);
            }
            // The guard kills it when it has not ended by then.
            c.wait_for(Duration::from_secs(5));
        }
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        self.stop();
    }
}

// ------------------------------------------------------------------------------------------------ history

/// The history hotkey of the tests, paced like a person presses it.
pub fn history_hotkey() {
    chord_keys(VK_F11);
    std::thread::sleep(Duration::from_millis(30));
}

/// The history hotkey with text right after the chord's release, the characters sent back to back.
pub fn history_hotkey_then_text(s: &str) {
    chord_keys(VK_F11);
    for u in s.encode_utf16() {
        send_keys(&[unicode_input(u, false), unicode_input(u, true)]);
    }
}

/// Sends a message to a window and waits for its answer, at most a few seconds.
pub fn send_to(h: HWND, msg: u32, wp: usize) -> isize {
    let mut out = 0usize;
    // SAFETY: a message to a window of a process this test started; the result is ours.
    unsafe {
        let _ = SendMessageTimeoutW(h, msg, WPARAM(wp), LPARAM(0), SMTO_ABORTIFHUNG, 5_000, Some(&mut out));
    }
    out as isize
}

/// The operator's clipboard, saved when a history test starts and put back when it ends (plan 4.1). Only text
/// is put back: a picture or a file list the operator had copied is not, and the clipboard is left empty then.
pub struct Clipboard {
    saved: Option<Vec<u16>>,
}

/// Opens the clipboard for this process, trying again while another program holds it.
fn open_clipboard() -> bool {
    use ft_launcher_win::windows::Win32::System::DataExchange::OpenClipboard;
    wait_until(Duration::from_secs(3), || {
        // SAFETY: opening the clipboard with no owner window; closed by the caller.
        unsafe { OpenClipboard(None) }.is_ok()
    })
}

/// The clipboard's text, as UTF-16 code units; `None` when it holds no text.
pub fn clipboard_units() -> Option<Vec<u16>> {
    use ft_launcher_win::windows::Win32::Foundation::HGLOBAL;
    use ft_launcher_win::windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable};
    use ft_launcher_win::windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use ft_launcher_win::windows::Win32::System::Ole::CF_UNICODETEXT;
    // SAFETY: plain query.
    if unsafe { IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT.0)) }.is_err() {
        return None;
    }
    if !open_clipboard() {
        return None;
    }
    // SAFETY: the clipboard is open; the handle is the system's and only read while locked.
    let out = unsafe {
        GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let max = GlobalSize(g) / 2;
            let units: Vec<u16> = std::slice::from_raw_parts(p, max).iter().copied().take_while(|u| *u != 0).collect();
            let _ = GlobalUnlock(g);
            Some(units)
        })
    };
    // SAFETY: closing the clipboard this function opened.
    unsafe {
        let _ = CloseClipboard();
    }
    out
}

pub fn clipboard_text() -> Option<String> {
    clipboard_units().map(|u| String::from_utf16_lossy(&u))
}

/// Puts text on the clipboard as this test process, like a copy in another program; `None` empties it.
pub fn set_clipboard_units(units: Option<&[u16]>) {
    use ft_launcher_win::windows::Win32::Foundation::{GlobalFree, HANDLE};
    use ft_launcher_win::windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    use ft_launcher_win::windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use ft_launcher_win::windows::Win32::System::Ole::CF_UNICODETEXT;
    assert!(open_clipboard(), "the clipboard could be opened");
    // SAFETY: the clipboard is open; the memory is handed to the system when SetClipboardData succeeds and freed
    // here otherwise.
    unsafe {
        let _ = EmptyClipboard();
        if let Some(units) = units {
            if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, (units.len() + 1) * 2) {
                let p = GlobalLock(g) as *mut u16;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
                    *p.add(units.len()) = 0;
                    let _ = GlobalUnlock(g);
                    if SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(g.0))).is_err() {
                        let _ = GlobalFree(Some(g));
                    }
                }
            }
        }
        let _ = CloseClipboard();
    }
}

/// Copies a text the way another program would, then gives the clipboard listener time to collect it.
pub fn copy_text(s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    set_clipboard_units(Some(&units));
    std::thread::sleep(Duration::from_millis(150));
}

impl Clipboard {
    pub fn save() -> Clipboard {
        Clipboard { saved: clipboard_units() }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        set_clipboard_units(self.saved.as_deref());
    }
}

/// A second editor probe (CW-12's E2), ended when dropped.
pub struct Editor {
    _child: ChildGuard,
    pub hwnd: HWND,
}

impl Editor {
    pub fn new(name: &str, x: i32, y: i32) -> Editor {
        let title = format!("ft-probe {name} {}", std::process::id());
        let child = ChildGuard::spawn(Command::new(env!("CARGO_BIN_EXE_ft-probe")).args(["editor", &title, &x.to_string(), &y.to_string()]));
        let mut hwnd = HWND::default();
        assert!(
            wait_until(WAIT, || {
                hwnd = find("FtProbe", &title).unwrap_or_default();
                !hwnd.is_invalid() && !edit_of(hwnd).is_invalid()
            }),
            "the second editor probe window"
        );
        Editor { _child: child, hwnd }
    }

    pub fn text(&self) -> String {
        text_of(edit_of(self.hwnd))
    }
}

impl Launcher {
    /// Summons the history from the editor in front and waits until it is shown and in front.
    pub fn history(&self) -> State {
        front_editor_if_needed();
        history_hotkey();
        let s = self.wait_shown("history summoned", |s| s.mode == "history");
        assert!(wait_until(WAIT, || foreground() == self.hwnd), "the history in front; {}
{}
timeline:
{}", person_report(), desk_report(), timeline());
        s
    }

    /// Types a query into the shown history and waits for the view of exactly that text.
    pub fn history_search(&self, q: &str) -> State {
        type_text(q);
        // The rows of this query, not those of a shorter one still shown while its answer is on the way.
        self.wait(&format!("history results for {q:?}"), |s| s.htext == q && !s.hsearching && s.hrows.iter().all(|r| !r.text.is_empty()))
    }
}

/// Puts one clipboard format with these bytes on the clipboard, as this test process.
pub fn set_clipboard_bytes(format: u32, bytes: &[u8]) {
    use ft_launcher_win::windows::Win32::Foundation::{GlobalFree, HANDLE};
    use ft_launcher_win::windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    use ft_launcher_win::windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    assert!(open_clipboard(), "the clipboard could be opened");
    // SAFETY: the clipboard is open; the memory goes to the system when SetClipboardData succeeds, else freed.
    unsafe {
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) {
            let p = GlobalLock(g) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                let _ = GlobalUnlock(g);
                if SetClipboardData(format, Some(HANDLE(g.0))).is_err() {
                    let _ = GlobalFree(Some(g));
                }
            }
        }
        let _ = CloseClipboard();
    }
}

/// Copies a file list the way the file manager does (`CF_HDROP`, wide paths).
pub fn copy_files(paths: &[&str]) {
    let mut bytes = Vec::new();
    for v in [20u32, 0, 0, 0, 1] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    for p in paths {
        for u in p.encode_utf16().chain([0]) {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&[0, 0]);
    set_clipboard_bytes(15, &bytes);
    std::thread::sleep(Duration::from_millis(150));
}

/// Copies a `width` × `height` opaque picture (`CF_DIB`, 32 bits, bottom-up) whose pixels vary with `seed`.
pub fn copy_picture(width: u32, height: u32, seed: u8) {
    let mut bytes = Vec::with_capacity(40 + (width * height * 4) as usize);
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&(width as i32).to_le_bytes());
    bytes.extend_from_slice(&(height as i32).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, width * height * 4, 2835, 2835, 0, 0] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    for y in 0..height {
        for x in 0..width {
            bytes.extend_from_slice(&[(x as u8).wrapping_add(seed), (y as u8).wrapping_mul(3), seed, 0xFF]);
        }
    }
    set_clipboard_bytes(8, &bytes);
    std::thread::sleep(Duration::from_millis(300));
}

// ------------------------------------------------------------------------------------- history actions

/// Lets the test drive one window of another process: a file manager window it opened on its own folder.
pub fn allow_window(h: HWND) {
    ALLOWED_WINDOWS.lock().unwrap_or_else(|p| p.into_inner()).push(h.0 as isize);
}

/// Holds a key down for `long`, as a keyboard does: a key-down every 33 ms while held (each a repeat, the key
/// already down), then one key-up.
pub fn hold(vk: VIRTUAL_KEY, long: Duration) {
    let end = Instant::now() + long;
    send_keys(&[key_input(vk, false)]);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(33));
        send_keys(&[key_input(vk, false)]);
    }
    send_keys(&[key_input(vk, true)]);
    std::thread::sleep(Duration::from_millis(30));
}

/// What a test is told when the kit could not let its left button go.
const LEFT_MAY_BE_DOWN: &str = "the left mouse button may still be down: Windows refused its release three times; \
press and release the left button once";

/// A left press at a screen point, without its release (03's picker tests split a click). The press must be accepted
/// by Windows, or the test fails here: it cannot pass without having held the button. The returned guard owns the
/// button: [`LeftHeld::release`] lets it go, and so does dropping it, on a failed assertion or a timeout too. The
/// desk's quiet check needs no exception for it: the activity monitor counts only a person's (not injected) buttons.
#[must_use = "the button stays down until the guard is released or dropped"]
pub fn left_down_at(x: i32, y: i32) -> LeftHeld {
    quiet_desk();
    note(&format!("kit: left press at ({x}, {y}) over {}", describe_window(window_at(x, y))));
    check_point(x, y);
    // SAFETY: moving the pointer.
    unsafe {
        let _ = SetCursorPos(x, y);
    }
    std::thread::sleep(Duration::from_millis(30));
    check_point(x, y);
    let accepted = send_raw(&[mouse_at(x, y, MOUSEEVENTF_LEFTDOWN)]);
    assert_eq!(accepted, 1, "the left press at ({x}, {y}) was not accepted by Windows: no button is held");
    let held = LeftHeld { down: true };
    std::thread::sleep(Duration::from_millis(50));
    held
}

/// A left button the kit holds down, armed only for a press Windows accepted; see [`left_down_at`].
pub struct LeftHeld {
    down: bool,
}

impl LeftHeld {
    /// Releases the button where the pointer is; fails the test when Windows refuses every try, keeping the guard,
    /// which tries again when it drops.
    pub fn release(mut self) {
        assert!(self.up(), "{LEFT_MAY_BE_DOWN}");
    }

    /// The release: a button event with no move, so the pointer stays where it is, and no check of the window under
    /// it, since a button the kit pressed is always let go. Up to three tries; the guard owns the button until one
    /// is accepted. Returns whether the button is up.
    fn up(&mut self) -> bool {
        if !self.down {
            return true;
        }
        for attempt in 1..=3 {
            if send_raw(&[mouse(MOUSEEVENTF_LEFTUP)]) == 1 {
                self.down = false;
                note("kit: left release where the pointer is");
                std::thread::sleep(Duration::from_millis(50));
                return true;
            }
            note(&format!("kit: the left release was refused (try {attempt} of 3)"));
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }
}

impl Drop for LeftHeld {
    fn drop(&mut self) {
        if !self.up() {
            if std::thread::panicking() {
                eprintln!("{LEFT_MAY_BE_DOWN}");
            } else {
                panic!("{LEFT_MAY_BE_DOWN}");
            }
        }
    }
}

/// 03: a square of one colour that never takes activation (`ft-probe swatch`), topmost unless made with
/// [`Swatch::plain`], ended when dropped. It counts the button presses and releases it gets.
pub struct Swatch {
    _child: ChildGuard,
    pub hwnd: HWND,
    pub rect: RECT,
}

impl Swatch {
    /// A topmost `size` square of `rgb` (such as `1E90FF`) with its top-left at (x, y), in physical pixels.
    pub fn new(name: &str, x: i32, y: i32, rgb: &str, size: i32) -> Swatch {
        Swatch::spawn(name, x, y, rgb, size, true)
    }

    /// The same square, not topmost: every topmost window lies above it, whichever came first.
    pub fn plain(name: &str, x: i32, y: i32, rgb: &str, size: i32) -> Swatch {
        Swatch::spawn(name, x, y, rgb, size, false)
    }

    fn spawn(name: &str, x: i32, y: i32, rgb: &str, size: i32, topmost: bool) -> Swatch {
        let title = format!("ft-probe swatch {name} {}", std::process::id());
        let (xs, ys, sizes) = (x.to_string(), y.to_string(), size.to_string());
        let mut args = vec!["swatch", title.as_str(), xs.as_str(), ys.as_str(), rgb, sizes.as_str()];
        if !topmost {
            args.push("plain");
        }
        // The probe's stderr is neither captured nor shown: an early exit is reported from its exit status alone.
        let mut child =
            ChildGuard::spawn(Command::new(env!("CARGO_BIN_EXE_ft-probe")).args(args).stderr(Stdio::null()));
        let mut hwnd = HWND::default();
        let mut ended = None;
        let shown = wait_until(WAIT, || {
            if let Ok(Some(status)) = child.0.try_wait() {
                ended = Some(status);
                return true;
            }
            hwnd = find("FtSwatch", &title).unwrap_or_default();
            !hwnd.is_invalid() && is_shown(hwnd)
        });
        if let Some(status) = ended {
            match status.code() {
                Some(2) => {
                    panic!("the swatch {name}: ft-probe could not make the swatch Per-Monitor v2 aware (exit status 2)")
                }
                code => panic!("the swatch {name}: ft-probe ended before showing it (exit status {code:?})"),
            }
        }
        assert!(shown, "the swatch {name}");
        // Its real place and size must be the ones asked: a test that places it in physical pixels relies on that.
        let rect = rect_of(hwnd);
        let real = (rect.left, rect.top, rect.right, rect.bottom);
        let asked = (x, y, x + size, y + size);
        assert!(
            real == asked,
            "the swatch {name} is at {real:?}, not at {asked:?} as asked (left, top, right, bottom in screen pixels)"
        );
        Swatch { _child: child, hwnd, rect }
    }

    /// Its centre, in screen pixels.
    pub fn centre(&self) -> (i32, i32) {
        ((self.rect.left + self.rect.right) / 2, (self.rect.top + self.rect.bottom) / 2)
    }

    /// The button presses it got.
    pub fn presses(&self) -> isize {
        send_to(self.hwnd, WM_APP + 4, 0)
    }

    /// The button releases it got.
    pub fn releases(&self) -> isize {
        send_to(self.hwnd, WM_APP + 5, 0)
    }
}

/// The system's double-click time.
pub fn double_click_time() -> Duration {
    // SAFETY: plain query.
    Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }))
}

/// Two left clicks at a client point, inside the double-click time.
pub fn double_click_client(hwnd: HWND, x: i32, y: i32) {
    let mut p = POINT { x, y };
    // SAFETY: plain conversion.
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
    }
    quiet_desk();
    note(&format!("kit: double click at ({}, {}) over {}", p.x, p.y, describe_window(window_at(p.x, p.y))));
    check_point(p.x, p.y);
    // SAFETY: moving the pointer.
    unsafe {
        let _ = SetCursorPos(p.x, p.y);
    }
    std::thread::sleep(Duration::from_millis(30));
    check_point(p.x, p.y);
    let click = [mouse_at(p.x, p.y, MOUSEEVENTF_LEFTDOWN), mouse_at(p.x, p.y, MOUSEEVENTF_LEFTUP)];
    send_raw(&click);
    std::thread::sleep(Duration::from_millis(40));
    check_point(p.x, p.y);
    send_raw(&click);
    std::thread::sleep(Duration::from_millis(50));
}

/// The clipboard's sequence number.
pub fn clipboard_seq() -> u32 {
    use ft_launcher_win::windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
    // SAFETY: plain query.
    unsafe { GetClipboardSequenceNumber() }
}

pub fn register_format(name: &str) -> u32 {
    use ft_launcher_win::windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    // SAFETY: the string outlives the call.
    unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) }
}

pub fn clipboard_has(format: u32) -> bool {
    use ft_launcher_win::windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    // SAFETY: plain query.
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

/// Puts several formats on the clipboard in one go, as this test process.
pub fn set_clipboard_formats(formats: &[(u32, Vec<u8>)]) {
    use ft_launcher_win::windows::Win32::Foundation::{GlobalFree, HANDLE};
    use ft_launcher_win::windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    use ft_launcher_win::windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    assert!(open_clipboard(), "the clipboard could be opened");
    // SAFETY: the clipboard is open; each block goes to the system when SetClipboardData succeeds, else freed.
    unsafe {
        let _ = EmptyClipboard();
        for (format, bytes) in formats {
            if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) {
                let p = GlobalLock(g) as *mut u8;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                    let _ = GlobalUnlock(g);
                    if SetClipboardData(*format, Some(HANDLE(g.0))).is_err() {
                        let _ = GlobalFree(Some(g));
                    }
                }
            }
        }
        let _ = CloseClipboard();
    }
}

/// The private-format-only content of REQ-215 that no copy collects: the clipboard holds just a format of this
/// kit's own. Returns the sequence number after it was put there.
pub fn set_private_clipboard() -> u32 {
    let f = register_format("FinalTools.Test.Private");
    set_clipboard_bytes(f, b"private");
    std::thread::sleep(Duration::from_millis(200));
    assert!(clipboard_has(f) && clipboard_units().is_none(), "the private content is on the clipboard");
    clipboard_seq()
}

/// Whether the clipboard still holds the private content put there by `set_private_clipboard`, unchanged.
pub fn private_clipboard_kept(seq: u32) -> bool {
    clipboard_seq() == seq && clipboard_has(register_format("FinalTools.Test.Private"))
}

/// The size of the picture on the clipboard, from the device-independent bitmap the system offers.
pub fn clipboard_picture_size() -> Option<(i32, i32)> {
    use ft_launcher_win::windows::Win32::Foundation::HGLOBAL;
    use ft_launcher_win::windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData};
    use ft_launcher_win::windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    if !clipboard_has(8) || !open_clipboard() {
        return None;
    }
    // SAFETY: the clipboard is open; the block is the system's and only read while locked.
    let out = unsafe {
        GetClipboardData(8).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const i32;
            if p.is_null() {
                return None;
            }
            let size = (*p.add(1), (*p.add(2)).abs());
            let _ = GlobalUnlock(g);
            Some(size)
        })
    };
    // SAFETY: closing the clipboard opened above.
    unsafe {
        let _ = CloseClipboard();
    }
    out
}

/// Holds the clipboard open from a thread of this process, as another program busy with it would, for `hold`.
/// Returns once the clipboard is held.
pub fn hold_clipboard(hold: Duration) -> std::thread::JoinHandle<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || {
        use ft_launcher_win::windows::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};
        // Held by a window of this thread: a hold without a window lets another program's window open the
        // clipboard after a moment.
        // SAFETY: a message-only static window of this thread, destroyed below.
        let owner = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("ft-kit clipboard holder"), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
        }
        .ok();
        // SAFETY: opening on this thread's own window; closed below.
        let opened = owner.is_some_and(|h| wait_until(Duration::from_secs(3), || unsafe { OpenClipboard(Some(h)) }.is_ok()));
        let _ = tx.send(opened);
        if opened {
            std::thread::sleep(hold);
            // SAFETY: closing the clipboard this thread opened.
            unsafe {
                let _ = CloseClipboard();
            }
        }
        if let Some(h) = owner {
            // SAFETY: the window this thread made.
            let _ = unsafe { DestroyWindow(h) };
        }
    });
    assert_eq!(rx.recv(), Ok(true), "the clipboard could be held");
    t
}

/// A window's whole text, however long.
pub fn text_units_of(h: HWND) -> Vec<u16> {
    // SAFETY: the buffer is sized from the window's own length and outlives the call.
    unsafe {
        let n = SendMessageW(h, WM_GETTEXTLENGTH, None, None).0.max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = SendMessageW(h, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0.max(0) as usize;
        buf.truncate(got.min(n));
        buf
    }
}

/// An editor probe of another kind than the desk's (`ft-probe raw` or `ft-probe richedit`), ended when dropped.
pub struct ProbeEditor {
    _child: ChildGuard,
    pub hwnd: HWND,
    pub text_box: HWND,
}

impl ProbeEditor {
    pub fn new(mode: &str, name: &str, x: i32, y: i32) -> ProbeEditor {
        let title = format!("ft-probe {mode} {name} {}", std::process::id());
        let child = ChildGuard::spawn(Command::new(env!("CARGO_BIN_EXE_ft-probe")).args([mode, &title, &x.to_string(), &y.to_string()]));
        let mut hwnd = HWND::default();
        let mut text_box = HWND::default();
        assert!(
            wait_until(WAIT, || {
                hwnd = find("FtProbe", &title).unwrap_or_default();
                // SAFETY: plain query.
                text_box = unsafe { FindWindowExW(Some(hwnd), None, PCWSTR::null(), PCWSTR::null()) }.unwrap_or_default();
                !hwnd.is_invalid() && !text_box.is_invalid()
            }),
            "the {mode} probe window"
        );
        ProbeEditor { _child: child, hwnd, text_box }
    }

    /// Clicks its text box to the front.
    pub fn focus(&self) {
        click_client(self.text_box, 20, 10, false);
        assert!(wait_until(WAIT, || foreground() == self.hwnd), "the {} probe in front; {}", title_of(self.hwnd), desk_report());
    }

    pub fn units(&self) -> Vec<u16> {
        text_units_of(self.text_box)
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.units())
    }

    /// How many times the raw probe's menu bar was asked to open.
    pub fn menu_asks(&self) -> isize {
        send_to(self.hwnd, WM_APP + 3, 0)
    }

    /// The rich edit probe's report: bit 1 bold, bit 2 link.
    pub fn rich_report(&self) -> isize {
        send_to(self.hwnd, WM_APP + 2, 0)
    }
}

/// A file manager window this test opened on one of its own folders, allowed for input and closed when dropped.
pub struct Explorer {
    before: Vec<HWND>,
    folder: PathBuf,
    pub hwnd: HWND,
}

impl Explorer {
    pub fn open(folder: &Path) -> Explorer {
        let before: Vec<HWND> = folder_windows().into_iter().map(|w| w.hwnd).collect();
        let _ = Command::new("explorer.exe").arg(folder).spawn().map(|mut c| c.wait());
        let mut hwnd = HWND::default();
        assert!(
            wait_until(Duration::from_secs(10), || {
                hwnd = new_folder_windows(&before, folder).first().map(|w| w.hwnd).unwrap_or_default();
                !hwnd.is_invalid()
            }),
            "a file manager window on {}",
            folder.display()
        );
        allow_window(hwnd);
        // The window settles before it takes input.
        std::thread::sleep(Duration::from_millis(800));
        Explorer { before, folder: folder.to_path_buf(), hwnd }
    }

    /// Clicks the middle of its item view, empty for an empty folder, so the view has the focus.
    pub fn focus(&self) {
        // Raised to a known place first: another program's window may lie over it.
        // SAFETY: moving a window this test opened; plain calls on a valid handle.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 120, 120, 900, 560, SWP_SHOWWINDOW);
            let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        }
        std::thread::sleep(Duration::from_millis(300));
        let rc = rect_of(self.hwnd);
        click_at((rc.left + rc.right) / 2, rc.top + (rc.bottom - rc.top) * 2 / 3, false);
        assert!(wait_until(WAIT, || foreground() == self.hwnd), "the file manager window in front; {}", desk_report());
    }
}

impl Drop for Explorer {
    fn drop(&mut self) {
        close_new_folder_windows(&self.before, &self.folder);
    }
}

/// The File Explorer window k19 opens, on this premise: the slot is cleared and nobody opens a window during the
/// test. It is the one new top-level File Explorer window, found by its class only; only its own folder is read,
/// and only it is closed. Zero new windows (opened as a tab, or not at all) or several fail the test and touch
/// nothing.
pub struct OwnExplorer {
    pub hwnd: HWND,
    folder: PathBuf,
}

impl OwnExplorer {
    /// The process that asks File Explorer for the window is waited for at most this long, and never killed: it
    /// may be the shell itself.
    const ASK_WAIT: Duration = Duration::from_secs(10);
    /// One read of the window's folder is waited for at most this long.
    const READ_WAIT: Duration = Duration::from_secs(2);

    pub fn open(folder: &Path) -> OwnExplorer {
        let before = windows_of("CabinetWClass", "");
        let fresh = || windows_of("CabinetWClass", "").into_iter().filter(|h| !before.contains(h)).collect::<Vec<_>>();
        if let Ok(mut asker) = Command::new("explorer.exe").arg(folder).spawn() {
            let _ = wait_until(Self::ASK_WAIT, || !matches!(asker.try_wait(), Ok(None)));
        }
        if wait_until(Duration::from_secs(10), || !fresh().is_empty()) {
            // A second window would show by now.
            std::thread::sleep(Duration::from_secs(1));
        }
        let [hwnd] = fresh()[..] else {
            panic!("File Explorer did not open exactly one new window for k19; nothing was read or closed; close what it opened by hand")
        };
        // From here the window is closed when the test ends, pass or fail, if it still shows this folder.
        let own = OwnExplorer { hwnd, folder: folder.to_path_buf() };
        assert!(
            wait_until(WAIT, || folder_within(hwnd, Self::READ_WAIT).is_some_and(|f| same_path(&f, folder))),
            "the new File Explorer window shows {}; it is closed only if it comes to show that folder",
            folder.display()
        );
        allow_window(hwnd);
        // The window settles before it takes input.
        std::thread::sleep(Duration::from_millis(800));
        own
    }

    /// Raises it and clicks the middle of its item view, so it is the window in front.
    pub fn focus(&self) {
        // SAFETY: moving a window this test opened; plain calls on a valid handle.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 120, 120, 900, 560, SWP_SHOWWINDOW);
            let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        }
        std::thread::sleep(Duration::from_millis(300));
        let rc = rect_of(self.hwnd);
        click_at((rc.left + rc.right) / 2, rc.top + (rc.bottom - rc.top) * 2 / 3, false);
        assert!(wait_until(WAIT, || foreground() == self.hwnd), "the File Explorer window in front; {}", desk_report());
    }
}

impl Drop for OwnExplorer {
    fn drop(&mut self) {
        if folder_within(self.hwnd, Self::READ_WAIT).is_some_and(|f| same_path(&f, &self.folder)) {
            close(self.hwnd);
        }
    }
}

/// [`folder_of_window`] on a helper thread, waited for at most `within`: a File Explorer that does not answer gives
/// `None`, and the call left blocked ends with the test process.
fn folder_within(hwnd: HWND, within: Duration) -> Option<PathBuf> {
    let h = hwnd.0 as isize;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(folder_of_window(HWND(h as *mut _)));
    });
    rx.recv_timeout(within).ok().flatten()
}

/// The folder one File Explorer window shows: the shell's list is searched by handle, and only that entry's folder
/// is read.
pub fn folder_of_window(hwnd: HWND) -> Option<PathBuf> {
    use ft_launcher_win::windows::Win32::System::Com::{IServiceProvider, CLSCTX_ALL};
    use ft_launcher_win::windows::Win32::System::Variant::VARIANT;
    use ft_launcher_win::windows::Win32::UI::Shell::{
        IFolderView, IFolderView2, IPersistFolder2, IShellItem, IShellWindows, IWebBrowserApp, SHCreateItemFromIDList, ShellWindows,
        SIGDN_FILESYSPATH,
    };
    com();
    // SAFETY: COM calls on this thread's apartment; every out value is owned by the wrappers or freed here.
    unsafe {
        let list = CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL).ok()?;
        for i in 0..list.Count().unwrap_or(0) {
            let Ok(browser) = list.Item(&VARIANT::from(i)).and_then(|d| d.cast::<IWebBrowserApp>()) else { continue };
            if !browser.HWND().is_ok_and(|h| h.0 == hwnd.0 as isize) {
                continue;
            }
            let view = browser.cast::<IServiceProvider>().ok()?.QueryService::<IFolderView2>(&IFolderView::IID).ok()?;
            let pidl = view.GetFolder::<IPersistFolder2>().ok()?.GetCurFolder().ok()?;
            let item = SHCreateItemFromIDList::<IShellItem>(pidl).ok();
            CoTaskMemFree(Some(pidl as *const _));
            let name = item?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = name.to_string().ok();
            CoTaskMemFree(Some(name.0 as *const _));
            return path.map(PathBuf::from);
        }
    }
    None
}

/// K-26's marker: a copy of the probe named `ftchain.exe` in each of `dirs`. A shell that read a folder name as a
/// command would start it from the start folder or the folder above. A run of it leaves `ftchain.ran` beside it.
pub fn ftchain(dirs: &[&Path]) {
    for d in dirs {
        let _ = std::fs::remove_file(d.join("ftchain.ran"));
        probe_copy(&d.join("ftchain.exe"));
    }
}

/// A process this test may end: opened once with the rights to query, end and wait for it, and its program checked
/// on that same handle to lie inside the test's own folder. The handle keeps that process object, so a number reused
/// by another process later can never lead to it. Closed when dropped.
pub struct OwnProcess(ft_launcher_win::windows::Win32::Foundation::HANDLE);

impl OwnProcess {
    /// Ends it, through the handle its program was checked on.
    pub fn end(&self) -> bool {
        use ft_launcher_win::windows::Win32::System::Threading::TerminateProcess;
        // SAFETY: a handle this value owns, opened with the right to end the process.
        unsafe { TerminateProcess(self.0, 1) }.is_ok()
    }

    /// Waits up to `within` until it has ended, on the same handle; whether it has.
    pub fn wait(&self, within: Duration) -> bool {
        use ft_launcher_win::windows::Win32::Foundation::WAIT_OBJECT_0;
        use ft_launcher_win::windows::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: a handle this value owns, opened with the right to wait for the process.
        unsafe { WaitForSingleObject(self.0, within.as_millis().min(u128::from(u32::MAX - 1)) as u32) == WAIT_OBJECT_0 }
    }
}

impl Drop for OwnProcess {
    fn drop(&mut self) {
        // SAFETY: closing the handle this value owns, once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The processes whose program lies inside `dir` (compared without case, on the long spelling of `dir`), each opened
/// once and checked on that handle. A process that cannot be opened with those rights, or whose program lies
/// elsewhere, is left alone; one whose program cannot be read on its handle is left alone and counted. `Err` names
/// what failed when the process list itself cannot be read: that is no answer, never "no process".
pub fn own_processes_under(dir: &Path) -> Result<(Vec<OwnProcess>, usize), String> {
    use ft_launcher_win::windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use ft_launcher_win::windows::Win32::System::Threading::{PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
    let long = std::fs::canonicalize(dir).map_err(|e| format!("the test's folder could not be resolved: {e}"))?;
    let long = long.display().to_string();
    let prefix = format!("{}\\", long.strip_prefix(r"\\?\").unwrap_or(&long).trim_end_matches('\\')).to_lowercase();
    let mut pids = Vec::new();
    // SAFETY: a process snapshot read with a sized entry, closed once.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|e| format!("the process snapshot failed: {e}"))?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let first = Process32FirstW(snap, &mut e);
        let mut more = first.is_ok();
        while more {
            pids.push(e.th32ProcessID);
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        first.map_err(|e| format!("reading the process snapshot failed: {e}"))?;
    }
    let mut own = Vec::new();
    let mut unread = 0;
    for pid in pids.into_iter().filter(|&p| p != 0 && p != std::process::id()) {
        // SAFETY: a handle with the rights to query, end and wait for the process; owned by `OwnProcess` or closed here.
        let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) }) else {
            continue;
        };
        let process = OwnProcess(h);
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        // SAFETY: the buffer outlives the call; the handle is the one just opened.
        let read = unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n) }.is_ok();
        if !read {
            unread += 1;
            continue;
        }
        if String::from_utf16_lossy(&buf[..n as usize]).to_lowercase().starts_with(&prefix) {
            own.push(process);
        }
    }
    Ok((own, unread))
}

/// Whether a copy named `ftchain.exe` in one of `dirs` ever ran: the file it leaves stays after it ended.
pub fn ftchain_ran(dirs: &[&Path]) -> bool {
    dirs.iter().any(|d| d.join("ftchain.ran").exists())
}

/// The file manager windows the program opens on one of the test's folders. When this is dropped, even by a panic,
/// every one opened there since it was made is closed, as [`Explorer`] does for the window it opens itself. Made
/// after the test's `Setup`, so it drops first and the windows are gone before the folder is removed.
pub struct OpenedOn {
    pub before: Vec<HWND>,
    folder: PathBuf,
}

impl OpenedOn {
    pub fn new(folder: &Path) -> OpenedOn {
        OpenedOn { before: folder_windows().into_iter().map(|w| w.hwnd).collect(), folder: folder.to_path_buf() }
    }
}

impl Drop for OpenedOn {
    fn drop(&mut self) {
        close_new_folder_windows(&self.before, &self.folder);
    }
}

impl Launcher {
    /// Opens the history's item menu from the keyboard and chooses the entry whose label starts with `name`;
    /// returns the menu's labels as the state file gives them (a label's key after two spaces).
    pub fn choose_history(&self, name: &str) -> Vec<String> {
        press(VK_APPS);
        let s = self.wait("history item menu shown", |s| s.menu.is_some());
        let items = s.menu.unwrap();
        let i = items
            .iter()
            .position(|x| x.split("  ").next() == Some(name))
            .unwrap_or_else(|| panic!("menu item {name:?} not in {items:?}"));
        for _ in 0..=i {
            press(VK_DOWN);
        }
        press(VK_RETURN);
        items
    }

    /// Opens the window menu with Ctrl+M and chooses the clear command `name`; returns once the clear dialog is
    /// open.
    pub fn choose_clear(&self, name: &str) {
        chord(VK_CONTROL, VIRTUAL_KEY(u16::from(b'M')));
        let s = self.wait("window menu shown", |s| s.menu.is_some());
        let items = s.menu.unwrap();
        let i = items.iter().position(|x| x == name).unwrap_or_else(|| panic!("menu item {name:?} not in {items:?}"));
        for _ in 0..=i {
            press(VK_DOWN);
        }
        press(VK_RETURN);
        self.wait("the clear dialog open", |s| s.dialog.as_deref() == Some(name));
        assert!(wait_until(WAIT, || class_of(foreground()) == ft_launcher_win::dialogs::PROMPT_CLASS), "the clear dialog in front; {}", desk_report());
    }

    /// Waits for a notice containing `part`.
    pub fn wait_notice(&self, what: &str, part: &str) -> State {
        self.wait(what, |s| s.notice.as_deref().is_some_and(|n| n.contains(part)))
    }
}

/// Turns the mouse wheel at a screen point by `notches` (negative: towards the user, scrolling down), in one event;
/// the message carries the delta in 16 bits, so `notches` stays within 273 either way.
pub fn wheel_at(x: i32, y: i32, notches: i32) {
    assert!(notches.abs() <= 273, "a wheel delta of {notches} notches does not fit the message");
    quiet_desk();
    check_point(x, y);
    let mut i = mouse_at(x, y, MOUSEEVENTF_WHEEL);
    i.Anonymous.mi.mouseData = (notches * 120) as u32;
    send_raw(&[i]);
    std::thread::sleep(Duration::from_millis(50));
}

// ------------------------------------------------------------------------------------------ 03's copier

/// What the copier's window is asked to do.
enum CopierJob {
    /// Text the window owns, and whether it carries 02's mark `ExcludeClipboardContentFromMonitorProcessing`.
    Copy { text: String, excluded: bool },
    /// Text put as a delayed format: rendered when someone reads it, or by the window's exit.
    Delayed(String),
}

const WM_COPIER_JOB: u32 = WM_APP + 0x61;
const WM_COPIER_EXIT: u32 = WM_APP + 0x62;

static COPIER_JOB: Mutex<Option<CopierJob>> = Mutex::new(None);
/// The delayed text the copier renders.
static COPIER_DELAYED: Mutex<Option<String>> = Mutex::new(None);

/// Another program that copies like a real one (03's desktop tests): a thread of the test process with a
/// message-only window of its own class and its own message loop, so it owns what it copies, renders a delayed
/// format when asked, and at its exit renders what it still owns, which gives the update with no owner that a
/// program's exit gives. Each call is sent to its window and returns once the copy is on the clipboard.
pub struct Copier {
    hwnd: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Copier {
    pub fn new() -> Copier {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new().name("copier".into()).spawn(move || copier_loop(tx)).expect("the copier thread");
        let hwnd = rx.recv_timeout(WAIT).expect("the copier's window");
        Copier { hwnd, thread: Some(thread) }
    }

    fn send(&self, msg: u32, job: Option<CopierJob>) -> isize {
        *COPIER_JOB.lock().unwrap() = job;
        let mut out = 0usize;
        // SAFETY: a message to the copier's own window; its thread answers it.
        unsafe {
            let _ = SendMessageTimeoutW(HWND(self.hwnd as *mut _), msg, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 10_000, Some(&mut out));
        }
        out as isize
    }

    /// Copies `text`, owned by the copier's window, then gives the listeners time to read it. Returns the
    /// clipboard's sequence number after the copy.
    pub fn copy(&self, text: &str) -> u32 {
        let n = self.send(WM_COPIER_JOB, Some(CopierJob::Copy { text: text.into(), excluded: false }));
        assert!(n > 0, "the copier could not copy");
        std::thread::sleep(Duration::from_millis(150));
        n as u32
    }

    /// Copies `text` like [`Copier::copy`] and returns at once, with this process's clock read right before the copy
    /// was asked for and right after it was on the clipboard: the copy's update was posted between the two.
    pub fn copy_timed(&self, text: &str) -> (Instant, Instant) {
        let before = Instant::now();
        let n = self.send(WM_COPIER_JOB, Some(CopierJob::Copy { text: text.into(), excluded: false }));
        let after = Instant::now();
        assert!(n > 0, "the copier could not copy");
        (before, after)
    }

    /// Copies `text` with 02's mark that keeps it out of every history (REQ-210).
    pub fn copy_excluded(&self, text: &str) -> u32 {
        let n = self.send(WM_COPIER_JOB, Some(CopierJob::Copy { text: text.into(), excluded: true }));
        assert!(n > 0, "the copier could not copy");
        std::thread::sleep(Duration::from_millis(150));
        n as u32
    }

    /// Puts `text` as a delayed format, rendered when a listener reads it, with a private format of the copier's
    /// that no listener reads, so its exit still has a format to render, as a real program's would.
    pub fn copy_delayed(&self, text: &str) -> u32 {
        let n = self.send(WM_COPIER_JOB, Some(CopierJob::Delayed(text.into())));
        assert!(n > 0, "the copier could not copy");
        std::thread::sleep(Duration::from_millis(150));
        n as u32
    }

    /// The copier's window goes, as at a program's exit: what it still owns as a delayed format is rendered, and
    /// the clipboard is left with no owner.
    pub fn exit(mut self) {
        assert!(self.end(), "the copier's window did not end within 10 s");
    }

    /// Asks the window to go and waits up to 10 s for its thread. A thread still running then is left, never joined:
    /// returns false.
    fn end(&mut self) -> bool {
        let Some(t) = self.thread.take() else { return true };
        self.send(WM_COPIER_EXIT, None);
        if !wait_until(Duration::from_secs(10), || t.is_finished()) {
            return false;
        }
        let _ = t.join();
        true
    }
}

impl Drop for Copier {
    fn drop(&mut self) {
        if !self.end() && !std::thread::panicking() {
            panic!("the copier's window did not end within 10 s");
        }
    }
}

/// The copier's private format, which no listener reads.
fn copier_format() -> u32 {
    register_format("FtDesktopTestCopierPrivate")
}

fn global_text(text: &str) -> Option<ft_launcher_win::windows::Win32::Foundation::HANDLE> {
    use ft_launcher_win::windows::Win32::Foundation::HANDLE;
    use ft_launcher_win::windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: a movable block filled while locked; handed to the clipboard by the caller.
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2).ok()?;
        let p = GlobalLock(g) as *mut u16;
        if p.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
        let _ = GlobalUnlock(g);
        Some(HANDLE(g.0))
    }
}

/// Opens the clipboard for the copier's window, trying again while another program holds it.
fn copier_open(hwnd: HWND) -> bool {
    use ft_launcher_win::windows::Win32::System::DataExchange::OpenClipboard;
    // SAFETY: opening the clipboard for our own window; the caller closes it.
    wait_until(Duration::from_secs(3), || unsafe { OpenClipboard(Some(hwnd)) }.is_ok())
}

unsafe extern "system" fn copier_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use ft_launcher_win::windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardOwner, GetClipboardSequenceNumber, RegisterClipboardFormatW, SetClipboardData,
    };
    use ft_launcher_win::windows::Win32::System::Ole::CF_UNICODETEXT;
    let text_format = u32::from(CF_UNICODETEXT.0);
    // SAFETY: clipboard calls on this thread with the clipboard opened for this window where they need it.
    unsafe {
        match msg {
            WM_COPIER_JOB => {
                let Some(job) = COPIER_JOB.lock().unwrap().take() else { return LRESULT(0) };
                if !copier_open(hwnd) {
                    return LRESULT(0);
                }
                let mut ok = EmptyClipboard().is_ok();
                match job {
                    CopierJob::Copy { text, excluded } => {
                        ok &= global_text(&text).is_some_and(|h| SetClipboardData(text_format, Some(h)).is_ok());
                        if excluded {
                            let mark = RegisterClipboardFormatW(&HSTRING::from("ExcludeClipboardContentFromMonitorProcessing"));
                            ok &= global_text("").is_some_and(|h| SetClipboardData(mark, Some(h)).is_ok());
                        }
                    }
                    CopierJob::Delayed(text) => {
                        use ft_launcher_win::windows::Win32::Foundation::{SetLastError, WIN32_ERROR};
                        *COPIER_DELAYED.lock().unwrap() = Some(text);
                        // Null handles: rendered when asked for. Success returns no handle, so the error code tells
                        // success from failure, as in ft-clip-win's write.
                        for format in [text_format, copier_format()] {
                            SetLastError(WIN32_ERROR(0));
                            ok &= match SetClipboardData(format, None) {
                                Ok(_) => true,
                                Err(e) => e.code().is_ok(),
                            };
                        }
                    }
                }
                let _ = CloseClipboard();
                LRESULT(if ok { GetClipboardSequenceNumber() as isize } else { 0 })
            }
            WM_RENDERFORMAT => {
                // The reader holds the clipboard open: the format is set without opening it.
                let format = wp.0 as u32;
                if format == text_format || format == copier_format() {
                    if let Some(h) = COPIER_DELAYED.lock().unwrap().as_deref().and_then(global_text) {
                        let _ = SetClipboardData(format, Some(h));
                    }
                }
                LRESULT(0)
            }
            WM_RENDERALLFORMATS => {
                // The exit: what this window still owns is rendered, with the clipboard opened for it.
                if copier_open(hwnd) {
                    if GetClipboardOwner().is_ok_and(|o| o == hwnd) {
                        for format in [text_format, copier_format()] {
                            if let Some(h) = COPIER_DELAYED.lock().unwrap().as_deref().and_then(global_text) {
                                let _ = SetClipboardData(format, Some(h));
                            }
                        }
                    }
                    let _ = CloseClipboard();
                }
                LRESULT(0)
            }
            WM_COPIER_EXIT => {
                let _ = DestroyWindow(hwnd);
                LRESULT(1)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn copier_loop(ready: std::sync::mpsc::SyncSender<isize>) {
    use ft_launcher_win::windows::Win32::System::LibraryLoader::GetModuleHandleW;
    *COPIER_DELAYED.lock().unwrap() = None;
    // SAFETY: a class and a message-only window of this thread, which runs its loop until the window is gone.
    unsafe {
        let instance = GetModuleHandleW(None).expect("this module").into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(copier_proc),
            hInstance: instance,
            lpszClassName: w!("FtDesktopTestCopier"),
            ..Default::default()
        };
        // A second copier in this process finds the class registered already.
        RegisterClassExW(&class);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("FtDesktopTestCopier"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        ) else {
            return;
        };
        let _ = ready.send(hwnd.0 as isize);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// v3 finding 6, with no window: a notice split by a line break into a line that is just `settings`, or into one
/// shaped like a whole row, neither stops the state being read nor wins over the genuine row after it.
#[test]
fn the_settings_arm_ignores_a_short_row() {
    let genuine = r#"{"v":1,"data":{"bring_in":10}}"#;
    let text = format!("notice\tFinalTools：引擎 a\nsettings\nb 无法打开\nsettings\tactions\t{genuine}\ncatalog\t3\t1\n");
    let s = parse(&text).expect("the state is read to its end");
    assert_eq!(s.notice.as_deref(), Some("FinalTools：引擎 a"));
    assert_eq!(s.settings.get("actions").map(String::as_str), Some(genuine));
    assert_eq!(s.settings.len(), 1);
    assert_eq!(s.entries, 3);

    let text = format!("notice\tFinalTools：引擎 a\nsettings\tactions\tnot json\nsettings\tactions\t{genuine}\ncatalog\t3\t1\n");
    let s = parse(&text).expect("the state is read to its end");
    assert_eq!(s.settings.get("actions").map(String::as_str), Some(genuine), "the genuine row comes later and wins");
}
