//! Desktop test helpers. Every launcher runs on a temporary data folder with injected source folders and the
//! hotkey Ctrl+Alt+Shift+F9; the foreground window and the pointer are put back when a test ends.
//!
//! Input is injected system-wide, so before every key it checks that the foreground window belongs to a process
//! this test drives (its launchers, the editor probe, or a probe copy in a test folder), and before every click
//! or drag that the window under the point does. When a check fails the test fails and nothing more is
//! injected. Every process a test starts is killed by a guard on every way out. File manager windows are
//! closed only when they were opened by the test and show one of its own folders, matched by full path.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ft_launcher_core::persist::{encode_settings, encode_user_data, SETTINGS_FILE, USER_DATA_FILE};
use ft_launcher_core::settings::{Hotkey, Settings};
use ft_launcher_core::user::UserData;
use ft_launcher_win::windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use ft_launcher_win::windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM};
use ft_launcher_win::windows::Win32::Graphics::Gdi::ClientToScreen;
use ft_launcher_win::windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use ft_launcher_win::windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use ft_launcher_win::windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::*;
use ft_launcher_win::windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::*;

pub const HOTKEY: Hotkey = Hotkey { ctrl: true, alt: true, shift: true, win: false, virtual_key: 0x78 };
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
/// Set when a check failed: no more input is injected in this test.
static REFUSED: AtomicBool = AtomicBool::new(false);
/// The editor probe of the current desk, which a test may click to the front.
static DESK_EDITOR: AtomicIsize = AtomicIsize::new(0);

/// A process this test drives.
pub fn allow_process(pid: u32) {
    ALLOWED.lock().unwrap_or_else(|p| p.into_inner()).push(pid);
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: plain query.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    pid
}

fn image_of(pid: u32) -> Option<PathBuf> {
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
    let temp = std::env::temp_dir().to_string_lossy().to_lowercase();
    image_of(pid).is_some_and(|p| {
        let p = p.to_string_lossy().to_lowercase();
        p.starts_with(&temp) && p.contains("ft-desktop-")
    })
}

fn refuse(what: &str, h: HWND) -> ! {
    REFUSED.store(true, Ordering::SeqCst);
    panic!(
        "{what}: the window is {:?} ({}), not one this test drives; no input was injected, and none will be",
        title_of(h),
        class_of(h)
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

fn window_at(x: i32, y: i32) -> HWND {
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

fn send_raw(inputs: &[INPUT]) {
    // SAFETY: injecting input structures built here.
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Keys, after checking the foreground window.
pub fn send_keys(inputs: &[INPUT]) {
    check_keys();
    send_raw(inputs);
}

const MODIFIERS: [VIRTUAL_KEY; 3] = [VK_CONTROL, VK_MENU, VK_SHIFT];

/// Ctrl+Alt+Shift with `vk`, paced like a person presses it; returns right after the last key is released.
fn chord_keys(vk: VIRTUAL_KEY) {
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

pub fn click_at(x: i32, y: i32, right: bool) {
    check_point(x, y);
    // SAFETY: moving the pointer.
    unsafe {
        let _ = SetCursorPos(x, y);
    }
    std::thread::sleep(Duration::from_millis(30));
    check_point(x, y);
    if right {
        send_raw(&[mouse(MOUSEEVENTF_RIGHTDOWN), mouse(MOUSEEVENTF_RIGHTUP)]);
    } else {
        send_raw(&[mouse(MOUSEEVENTF_LEFTDOWN), mouse(MOUSEEVENTF_LEFTUP)]);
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
    check_point(x, y);
    // SAFETY: moving the pointer and injecting button events.
    unsafe {
        let _ = SetCursorPos(x, y);
        std::thread::sleep(Duration::from_millis(50));
        check_point(x, y);
        send_raw(&[mouse(MOUSEEVENTF_LEFTDOWN)]);
        for i in 1..=10 {
            std::thread::sleep(Duration::from_millis(20));
            let _ = SetCursorPos(x + dx * i / 10, y + dy * i / 10);
            send_raw(&[mouse(MOUSEEVENTF_MOVE)]);
        }
        std::thread::sleep(Duration::from_millis(50));
        send_raw(&[mouse(MOUSEEVENTF_LEFTUP)]);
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
        assert!(wait_until(WAIT, || foreground() == self.editor), "the editor probe in front");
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
        click_client(editor, 200, 100, false);
        wait_until(WAIT, || foreground() == editor);
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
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
                send_raw(&[mouse(MOUSEEVENTF_LEFTDOWN), mouse(MOUSEEVENTF_LEFTUP)]);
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
    pub settings: Settings,
    pub packaged: bool,
    pub detach_input_method: bool,
    pub record: PathBuf,
}

impl Setup {
    pub fn new(name: &str) -> Setup {
        let root = Temp::new(name);
        let data = root.dir("data");
        let start_menu = root.dir("menu");
        let desktop = root.dir("desktop");
        let record = root.0.join("probe-record.txt");
        let settings = Settings { hotkey: HOTKEY, ..Settings::default() };
        Setup { root, data, start_menu, desktop, settings, packaged: false, detach_input_method: true, record }
    }

    pub fn write_user_data(&self, u: &UserData) {
        std::fs::write(self.data.join(USER_DATA_FILE), encode_user_data(u)).unwrap();
    }

    pub fn write_settings(&self) {
        std::fs::write(self.data.join(SETTINGS_FILE), encode_settings(&self.settings)).unwrap();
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
        cmd.args(["--desktop-common", "none"]);
        if !self.packaged {
            cmd.arg("--no-packaged");
        }
        if self.detach_input_method {
            cmd.arg("--no-ime");
        }
        cmd.env("FT_PROBE_RECORD", &self.record);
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
#[derive(Clone, Debug, Default)]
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
}

impl State {
    pub fn names(&self) -> Vec<&str> {
        self.rows.iter().map(|r| r.name.as_str()).collect()
    }
    pub fn section(&self, s: &str) -> Vec<&str> {
        self.rows.iter().filter(|r| r.section == s).map(|r| r.name.as_str()).collect()
    }
}

fn parse(text: &str) -> Option<State> {
    let mut s = State::default();
    let mut complete = false;
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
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
        let log = std::fs::read_to_string(&self.log).unwrap_or_default();
        assert!(ok, "{what}: not reached within {within:?}; last state {last:#?}
launcher log:
{log}");
        last.unwrap()
    }

    /// Waits until the window is shown and the reported state passes `pred`.
    pub fn wait_shown(&self, what: &str, pred: impl Fn(&State) -> bool) -> State {
        self.wait(what, |s| self.shown() && pred(s))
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
        assert!(wait_until(WAIT, || foreground() == self.hwnd), "the launcher in front");
        s
    }

    /// Types a query into a shown launcher and waits for the view of exactly that text.
    pub fn search(&self, q: &str) -> State {
        type_text(q);
        self.wait(&format!("results for {q:?}"), |s| s.text == q && s.status.as_deref().is_none_or(|t| !t.starts_with("Unresolved")))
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
