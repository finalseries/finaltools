//! Desktop test helpers. Every launcher runs on a temporary data folder with injected source folders and the
//! hotkey Ctrl+Alt+Shift+F9; the foreground window and the pointer are put back when a test ends.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ft_launcher_core::persist::{encode_settings, encode_user_data, SETTINGS_FILE, USER_DATA_FILE};
use ft_launcher_core::settings::{Hotkey, Settings};
use ft_launcher_core::user::UserData;
use ft_launcher_win::windows::core::{w, Interface, HSTRING, PCWSTR};
use ft_launcher_win::windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use ft_launcher_win::windows::Win32::Graphics::Gdi::ClientToScreen;
use ft_launcher_win::windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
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
    ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner())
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

pub fn com() {
    // SAFETY: initialising COM on the test thread; repeated calls are harmless.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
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

// ------------------------------------------------------------------------------------------------ input

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    }
}

fn send(inputs: &[INPUT]) {
    // SAFETY: injecting input structures built here.
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// The test hotkey, paced like a person presses it.
pub fn hotkey() {
    send(&[key_input(VK_CONTROL, false), key_input(VK_MENU, false), key_input(VK_SHIFT, false), key_input(VK_F9, false)]);
    std::thread::sleep(Duration::from_millis(30));
    send(&[key_input(VK_F9, true)]);
    std::thread::sleep(Duration::from_millis(10));
    send(&[key_input(VK_SHIFT, true), key_input(VK_MENU, true), key_input(VK_CONTROL, true)]);
    std::thread::sleep(Duration::from_millis(30));
}

pub fn press(vk: VIRTUAL_KEY) {
    send(&[key_input(vk, false), key_input(vk, true)]);
    std::thread::sleep(Duration::from_millis(30));
}

pub fn chord(modifier: VIRTUAL_KEY, vk: VIRTUAL_KEY) {
    send(&[key_input(modifier, false), key_input(vk, false), key_input(vk, true), key_input(modifier, true)]);
    std::thread::sleep(Duration::from_millis(30));
}

/// Letters as virtual keys, so an input method sees them as typing.
pub fn type_keys(s: &str) {
    for c in s.chars() {
        let vk = VIRTUAL_KEY(c.to_ascii_uppercase() as u16);
        send(&[key_input(vk, false), key_input(vk, true)]);
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Text as Unicode characters.
pub fn type_text(s: &str) {
    for u in s.encode_utf16() {
        let mk = |up: bool| INPUT {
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
        };
        send(&[mk(false), mk(true)]);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

pub fn click_at(x: i32, y: i32, right: bool) {
    // SAFETY: moving the pointer and injecting a click.
    unsafe {
        let _ = SetCursorPos(x, y);
    }
    std::thread::sleep(Duration::from_millis(30));
    if right {
        send(&[mouse(MOUSEEVENTF_RIGHTDOWN), mouse(MOUSEEVENTF_RIGHTUP)]);
    } else {
        send(&[mouse(MOUSEEVENTF_LEFTDOWN), mouse(MOUSEEVENTF_LEFTUP)]);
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
    // SAFETY: moving the pointer and injecting button events.
    unsafe {
        let _ = SetCursorPos(x, y);
        std::thread::sleep(Duration::from_millis(50));
        send(&[mouse(MOUSEEVENTF_LEFTDOWN)]);
        for i in 1..=10 {
            std::thread::sleep(Duration::from_millis(20));
            let _ = SetCursorPos(x + dx * i / 10, y + dy * i / 10);
            send(&[mouse(MOUSEEVENTF_MOVE)]);
        }
        std::thread::sleep(Duration::from_millis(50));
        send(&[mouse(MOUSEEVENTF_LEFTUP)]);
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

/// The items selected in the file manager window `hwnd`, as file system paths, read through the shell's
/// own window list and that window's folder view. `None` when the window is not in the shell's list.
pub fn selected_in_folder_window(hwnd: HWND) -> Option<Vec<PathBuf>> {
    use ft_launcher_win::windows::Win32::System::Com::{IServiceProvider, CLSCTX_ALL};
    use ft_launcher_win::windows::Win32::System::Variant::VARIANT;
    use ft_launcher_win::windows::Win32::UI::Shell::{IFolderView, IFolderView2, IShellWindows, IWebBrowserApp, ShellWindows, SIGDN_FILESYSPATH};
    com();
    // SAFETY: COM calls on this thread's apartment; every out value is owned by the wrappers.
    unsafe {
        let list: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        for i in 0..list.Count().ok()? {
            let Ok(item) = list.Item(&VARIANT::from(i)) else { continue };
            let Ok(browser) = item.cast::<IWebBrowserApp>() else { continue };
            if browser.HWND().ok().map(|h| h.0) != Some(hwnd.0 as isize) {
                continue;
            }
            // The folder view is offered as a service under its own interface id.
            let provider: IServiceProvider = browser.cast().ok()?;
            let view: IFolderView2 = provider.QueryService::<IFolderView2>(&IFolderView::IID).ok()?;
            let Ok(selection) = view.GetSelection(false) else { return Some(Vec::new()) };
            let mut out = Vec::new();
            for j in 0..selection.GetCount().ok()? {
                let shell_item = selection.GetItemAt(j).ok()?;
                let name = shell_item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
                out.push(PathBuf::from(name.to_string().ok()?));
                ft_launcher_win::windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as *const _));
            }
            return Some(out);
        }
    }
    None
}

// ------------------------------------------------------------------------------------------------ desk

/// The desk a test works on: an editor probe in front, and on drop the operator's foreground window and
/// pointer put back.
pub struct Desk {
    saved_window: HWND,
    saved_pointer: POINT,
    editor_child: Child,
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
        let editor_child = Command::new(env!("CARGO_BIN_EXE_ft-probe")).args(["editor", &title, "120", "120"]).spawn().unwrap();
        let mut editor = HWND::default();
        assert!(
            wait_until(WAIT, || {
                editor = find("FtProbe", &title).unwrap_or_default();
                !editor.is_invalid() && !edit_of(editor).is_invalid()
            }),
            "the editor probe window"
        );
        let desk = Desk { saved_window, saved_pointer, editor_child, editor };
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

impl Drop for Desk {
    fn drop(&mut self) {
        self.focus_editor_quietly();
        // SAFETY: asking the editor (now in front) to hand the foreground back, then putting the pointer back.
        unsafe {
            let _ = SendMessageW(self.editor, WM_APP + 1, Some(WPARAM(self.saved_window.0 as usize)), Some(LPARAM(0)));
        }
        wait_until(Duration::from_secs(2), || foreground() == self.saved_window);
        close(self.editor);
        let _ = self.editor_child.wait();
        // SAFETY: putting the pointer back.
        unsafe {
            let _ = SetCursorPos(self.saved_pointer.x, self.saved_pointer.y);
        }
    }
}

impl Desk {
    fn focus_editor_quietly(&self) {
        click_client(self.editor, 200, 100, false);
        wait_until(Duration::from_secs(2), || foreground() == self.editor);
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

    pub fn start(&self) -> Launcher {
        std::fs::write(self.data.join(SETTINGS_FILE), encode_settings(&self.settings)).unwrap();
        let state = self.data.join("test-state.txt");
        let _ = std::fs::remove_file(&state);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_finaltools"));
        cmd.arg("--data-dir").arg(&self.data);
        cmd.arg("--state-file").arg(&state);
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
        let child = cmd.spawn().unwrap();
        let title = ft_launcher_win::instance::window_title(&self.data);
        let mut hwnd = HWND::default();
        assert!(
            wait_until(WAIT, || {
                hwnd = find(ft_launcher_win::instance::CLASS, &title).unwrap_or_default();
                !hwnd.is_invalid()
            }),
            "the launcher window"
        );
        let l = Launcher { child: Some(child), state, hwnd, log: self.data.join("launcher.log") };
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

#[derive(Clone, Debug, Default)]
pub struct State {
    pub visible: bool,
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

fn parse(text: &str) -> State {
    let mut s = State::default();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "visible" => s.visible = f.get(1) == Some(&"1"),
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
            }
            _ => {}
        }
    }
    s
}

pub struct Launcher {
    child: Option<Child>,
    state: PathBuf,
    log: PathBuf,
    pub hwnd: HWND,
}

impl Launcher {
    pub fn state(&self) -> State {
        std::fs::read_to_string(&self.state).map(|t| parse(&t)).unwrap_or_default()
    }

    /// Waits for a state; panics with the last state seen.
    pub fn wait(&self, what: &str, pred: impl Fn(&State) -> bool) -> State {
        self.wait_for(WAIT, what, pred)
    }

    pub fn wait_for(&self, within: Duration, what: &str, pred: impl Fn(&State) -> bool) -> State {
        let mut last = State::default();
        let ok = wait_until(within, || {
            last = self.state();
            pred(&last)
        });
        let log = std::fs::read_to_string(&self.log).unwrap_or_default();
        assert!(ok, "{what}: not reached within {within:?}; last state {last:#?}
launcher log:
{log}");
        last
    }

    pub fn edit(&self) -> HWND {
        edit_of(self.hwnd)
    }

    pub fn summon(&self) -> State {
        hotkey();
        let s = self.wait("summoned", |s| s.visible);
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
        self.child.as_mut().is_some_and(|c| c.try_wait().ok().flatten().is_none())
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
            close(self.hwnd);
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                if c.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        self.stop();
    }
}
