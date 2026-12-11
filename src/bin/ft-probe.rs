//! Test builds only. A probe window for the desktop tests.
//!
//! `ft-probe editor <title> <x> <y>`: stands in for a plain text editor. Its input box has no input method, so
//! injected letters become text. Posting it `WM_APP + 1` with a window handle in `wParam` asks it to give that
//! window the foreground, which it may do while it has the foreground itself.
//!
//! `ft-probe raw <title> <x> <y>`: an editor whose text box keeps exactly what it is given: each typed character,
//! and on Ctrl+V or `WM_PASTE` the clipboard's text, code unit for code unit, line breaks and unpaired surrogates
//! included (02's CP-13, CG-01, CG-02). `WM_GETTEXT` and `WM_GETTEXTLENGTH` read it; `WM_SETTEXT` replaces it.
//! `WM_APP + 3` to the top window answers how many times its menu bar was asked to open (a lone Alt's release,
//! CP-07).
//!
//! `ft-probe richedit <title> <x> <y>`: an editor with a rich edit box that applies no style of its own (02's
//! CK-02). `WM_APP + 2` to the top window answers bit 1 when any of its text is bold, bit 2 when any is a link.
//!
//! When `FT_PROBE_LOG` names a file, an `editor` probe appends a line there, with the time in seconds since 1970,
//! for each key message, focus change and activation its windows get, and for each paste of its text box: who
//! holds the clipboard open, the clipboard's number and whether it has text before the box handles the paste, and
//! the text's length after (the PERF-204 diagnosis). Lines carry key codes, handles and lengths, not the text.
//!
//! `ft-probe rival <delay ms> <hold ms>`: a rival clipboard listener with no window to see, for testing the
//! paste against a program that reads each clipboard change. On each change it waits `delay` ms from the update,
//! then opens the clipboard and holds it open `hold` ms, timing both by spinning, not sleeping, so a few
//! milliseconds are exact. With `FT_PROBE_LOG` set it logs each update, open, refusal and close there.
//!
//! `ft-probe swatch <title> <x> <y> <rrggbb> <size> [plain]`: a topmost square of one colour that never takes
//! activation (03's colour picker); with `plain`, not topmost, so every topmost window lies above it. It counts the
//! left and right button presses and releases it gets: `WM_APP + 4` to it answers the presses, `WM_APP + 5` the
//! releases. It alone of the modes is Per-Monitor v2 aware, so `x`, `y` and `size` are physical pixels; if that
//! awareness cannot be set it exits with status 2 and an error on stderr.
//!
//! Any other arguments: stands in for a launched app. When `FT_PROBE_RECORD` names a file, it writes its start
//! directory and arguments there first, then shows a window titled `ft-probe target` for 20 seconds. A copy named
//! `ftchain.exe` (03's K-26 marker) writes no record; it leaves `ftchain.ran` beside itself instead, a file that stays
//! after its window closed.
#![windows_subsystem = "windows"]

use ft_launcher_win::windows::core::{w, HSTRING, PCWSTR};
use ft_launcher_win::windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use ft_launcher_win::windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use ft_launcher_win::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use ft_launcher_win::windows::Win32::UI::Input::Ime::{ImmAssociateContext, HIMC};
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus};
use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("FtProbe");
const WM_PASTE_: u32 = 0x0302;
const WM_GIVE_FOREGROUND: u32 = WM_APP + 1;
const CLOSE_TIMER: usize = 1;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("");
    if mode == "rival" {
        let ms = |i: usize| args.get(i).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        rival(ms(1), ms(2));
    } else if mode == "swatch" {
        let title = args.get(1).cloned().unwrap_or_else(|| "ft-probe swatch".into());
        let n = |i: usize, d: i32| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
        let rgb = args.get(4).and_then(|s| u32::from_str_radix(s, 16).ok()).unwrap_or(0x1E90FF);
        let topmost = args.get(6).map(String::as_str) != Some("plain");
        swatch(&title, n(2, 600), n(3, 120), rgb, n(5, 160), topmost);
    } else if matches!(mode, "editor" | "raw" | "richedit") {
        let title = args.get(1).cloned().unwrap_or_else(|| format!("ft-probe {mode}"));
        let x = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(120);
        let y = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(120);
        let box_ = match mode {
            "raw" => Box_::Raw,
            "richedit" => Box_::Rich,
            _ => Box_::Edit,
        };
        window(&title, x, y, Some(box_));
    } else {
        let exe = std::env::current_exe().ok();
        if let Some(marker) = exe.filter(|e| e.file_name().is_some_and(|n| n.eq_ignore_ascii_case("ftchain.exe"))) {
            let _ = std::fs::write(marker.with_extension("ran"), "ran\n");
        } else if let Ok(record) = std::env::var("FT_PROBE_RECORD") {
            let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default();
            let _ = std::fs::write(record, format!("cwd\t{cwd}\nargs\t{}\n", args.join("\t")));
        }
        window("ft-probe target", 200, 200, None);
    }
}

/// The text box of an editor probe.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Box_ {
    Edit,
    Raw,
    Rich,
}

const RAW_CLASS: PCWSTR = w!("FtRaw");
const WM_RICH_REPORT: u32 = WM_APP + 2;
const WM_MENU_ASKS: u32 = WM_APP + 3;

thread_local! {
    /// The raw box's text, as code units.
    static RAW: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The edit box's own window procedure, when the box is watched for `FT_PROBE_LOG`.
    static OLD_EDIT_PROC: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    /// How many times the menu bar was asked to open.
    static MENU_ASKS: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

fn window(title: &str, x: i32, y: i32, box_: Option<Box_>) {
    let editor = box_.is_some();
    // SAFETY: a window of this test process and its message loop.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).expect("module").into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut _),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let ex = if editor { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
        let hwnd = CreateWindowExW(ex, CLASS, &HSTRING::from(title), WS_OVERLAPPEDWINDOW | WS_VISIBLE, x, y, 460, 180, None, None, Some(instance), None)
            .expect("probe window");
        let (class, style, height) = match box_ {
            Some(Box_::Raw) => {
                let rc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(raw_proc),
                    hInstance: instance,
                    hCursor: LoadCursorW(None, IDC_IBEAM).unwrap_or_default(),
                    hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut _),
                    lpszClassName: RAW_CLASS,
                    ..Default::default()
                };
                RegisterClassExW(&rc);
                (RAW_CLASS, WS_BORDER, 100)
            }
            Some(Box_::Rich) => {
                let _ = ft_launcher_win::windows::Win32::System::LibraryLoader::LoadLibraryW(w!("Msftedit.dll"));
                (w!("RICHEDIT50W"), WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32), 100)
            }
            _ => (w!("EDIT"), WINDOW_STYLE(ES_AUTOHSCROLL as u32), 30),
        };
        let edit = CreateWindowExW(WS_EX_CLIENTEDGE, class, w!(""), WS_CHILD | WS_VISIBLE | style, 10, 10, 400, height, Some(hwnd), None, Some(instance), None)
            .expect("probe edit");
        ImmAssociateContext(edit, HIMC::default());
        if box_ == Some(Box_::Edit) && probe_log().is_some() {
            let old = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize);
            OLD_EDIT_PROC.with(|o| o.set(old));
            plog(&format!("probe: top {:#x} edit {:#x}", hwnd.0 as usize, edit.0 as usize));
        }
        let _ = SetFocus(Some(edit));
        if !editor {
            SetTimer(Some(hwnd), CLOSE_TIMER, 20_000, None);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if probe_log().is_some() {
        watch("top", msg, wp, lp);
    }
    // SAFETY: messages of this process's own window.
    unsafe {
        match msg {
            WM_SETFOCUS => {
                if let Ok(edit) = FindWindowExW(Some(hwnd), None, PCWSTR::null(), PCWSTR::null()) {
                    let _ = SetFocus(Some(edit));
                }
                LRESULT(0)
            }
            WM_SYSCOMMAND if (wp.0 & 0xFFF0) as u32 == SC_KEYMENU => {
                MENU_ASKS.with(|m| m.set(m.get() + 1));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_MENU_ASKS => LRESULT(MENU_ASKS.with(|m| m.get())),
            WM_RICH_REPORT => match FindWindowExW(Some(hwnd), None, w!("RICHEDIT50W"), PCWSTR::null()) {
                Ok(rich) => LRESULT(rich_report(rich)),
                Err(_) => LRESULT(-1),
            },
            WM_GIVE_FOREGROUND => LRESULT(SetForegroundWindow(HWND(wp.0 as *mut _)).0 as isize),
            WM_TIMER => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

const WM_SWATCH_PRESSES: u32 = WM_APP + 4;
const WM_SWATCH_RELEASES: u32 = WM_APP + 5;

thread_local! {
    /// The swatch's button presses and releases.
    static SWATCH: std::cell::Cell<(isize, isize)> = const { std::cell::Cell::new((0, 0)) };
}

/// The swatch: one colour, `size` pixels square at (x, y), topmost unless `topmost` is false, never activated.
/// It is Per-Monitor v2 aware, so place and size are physical pixels, as the tests read them;
/// if the awareness cannot be set it exits with status 2 and says why on stderr.
fn swatch(title: &str, x: i32, y: i32, rgb: u32, size: i32, topmost: bool) {
    use ft_launcher_win::windows::Win32::Foundation::COLORREF;
    use ft_launcher_win::windows::Win32::Graphics::Gdi::CreateSolidBrush;
    use ft_launcher_win::windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    // SAFETY: a plain call, made once before this process creates any window.
    if let Err(e) = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        eprintln!("ft-probe swatch: Per-Monitor v2 awareness could not be set: {e}");
        std::process::exit(2);
    }
    let colorref = COLORREF(((rgb >> 16) & 0xFF) | (rgb & 0xFF00) | ((rgb & 0xFF) << 16));
    // SAFETY: a window of this test process and its message loop.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).expect("module").into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(swatch_proc),
            hInstance: instance,
            hbrBackground: CreateSolidBrush(colorref),
            lpszClassName: w!("FtSwatch"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            (if topmost { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) }) | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("FtSwatch"),
            &HSTRING::from(title),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            size,
            size,
            None,
            None,
            Some(instance),
            None,
        )
        .expect("swatch window");
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn swatch_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let count = |press: bool| SWATCH.with(|s| {
        let (p, r) = s.get();
        s.set(if press { (p + 1, r) } else { (p, r + 1) });
    });
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK => {
            count(true);
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            count(false);
            LRESULT(0)
        }
        WM_SWATCH_PRESSES => LRESULT(SWATCH.with(|s| s.get().0)),
        WM_SWATCH_RELEASES => LRESULT(SWATCH.with(|s| s.get().1)),
        WM_DESTROY => {
            // SAFETY: ends this process's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: the default handling of this process's own window.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

thread_local! {
    /// The rival's delay from an update to its open, and how long it holds the clipboard, in ms.
    static RIVAL: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// The rival listener: a message-only window on the clipboard's change list.
fn rival(delay: u64, hold: u64) {
    use ft_launcher_win::windows::Win32::System::DataExchange::AddClipboardFormatListener;
    RIVAL.with(|r| r.set((delay, hold)));
    // SAFETY: a window of this test process and its message loop.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).expect("module").into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(rival_proc),
            hInstance: instance,
            lpszClassName: w!("FtRival"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("FtRival"), w!("ft-probe rival"), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance), None)
            .expect("rival window");
        AddClipboardFormatListener(hwnd).expect("the rival listens");
        plog(&format!("rival: listening as {:#x}, delay {delay} ms, hold {hold} ms", hwnd.0 as usize));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn rival_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use ft_launcher_win::windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardSequenceNumber, OpenClipboard};
    const WM_CLIPBOARDUPDATE: u32 = 0x031D;
    if msg != WM_CLIPBOARDUPDATE {
        // SAFETY: the default handling of this process's own window.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let (delay, hold) = RIVAL.with(|r| r.get());
    let update = std::time::Instant::now();
    // SAFETY: a plain query.
    let number = unsafe { GetClipboardSequenceNumber() };
    plog(&format!("rival: update {number}"));
    while update.elapsed() < std::time::Duration::from_millis(delay) {}
    // A refused open (another program holds it) is tried again for up to 20 ms, each refusal logged.
    let opened = loop {
        // SAFETY: opening on this process's own window; closed below.
        if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
            break true;
        }
        plog(&format!("rival: open refused, {}", clipboard_state()));
        if update.elapsed() > std::time::Duration::from_millis(delay + 20) {
            break false;
        }
    };
    if !opened {
        return LRESULT(0);
    }
    let held = std::time::Instant::now();
    plog(&format!("rival: opened, {:.2} ms after the update", update.elapsed().as_secs_f64() * 1000.0));
    while held.elapsed() < std::time::Duration::from_millis(hold) {}
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    plog(&format!("rival: closed, held {:.2} ms", held.elapsed().as_secs_f64() * 1000.0));
    LRESULT(0)
}

/// The file named by `FT_PROBE_LOG`, if any.
fn probe_log() -> Option<&'static std::path::Path> {
    static LOG: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    LOG.get_or_init(|| std::env::var_os("FT_PROBE_LOG").map(std::path::PathBuf::from)).as_deref()
}

/// Appends a line to the probe's log, with the time in seconds since 1970.
fn plog(text: &str) {
    use std::io::Write;
    let Some(path) = probe_log() else { return };
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{t:.6} {text}");
    }
}

/// Logs a key message, a focus change or an activation of one of the probe's windows.
fn watch(who: &str, msg: u32, wp: WPARAM, lp: LPARAM) {
    let name = match msg {
        WM_KEYDOWN => "WM_KEYDOWN",
        WM_KEYUP => "WM_KEYUP",
        WM_SYSKEYDOWN => "WM_SYSKEYDOWN",
        WM_SYSKEYUP => "WM_SYSKEYUP",
        WM_CHAR => "WM_CHAR",
        WM_SYSCHAR => "WM_SYSCHAR",
        WM_SETFOCUS => "WM_SETFOCUS",
        WM_KILLFOCUS => "WM_KILLFOCUS",
        WM_ACTIVATE => "WM_ACTIVATE",
        WM_ACTIVATEAPP => "WM_ACTIVATEAPP",
        _ => return,
    };
    // Characters other than Ctrl+V's are typed text: only their arrival is logged, not what they are.
    let wp_shown = if matches!(msg, WM_CHAR | WM_SYSCHAR) && wp.0 != 0x16 { "a character".to_string() } else { format!("{:#x}", wp.0) };
    // SAFETY: plain queries.
    let (tick, ctrl) = unsafe { (GetMessageTime(), GetKeyState(0x11) < 0) };
    plog(&format!("{who} {name} wparam {wp_shown} lparam {:#x}, message time {tick}, ctrl down {ctrl}", lp.0 as usize));
}

/// Who holds the clipboard open, the clipboard's number, and whether it holds text.
fn clipboard_state() -> String {
    use ft_launcher_win::windows::Win32::System::DataExchange::{GetClipboardSequenceNumber, GetOpenClipboardWindow, IsClipboardFormatAvailable};
    // SAFETY: plain queries; the buffer outlives the call.
    unsafe {
        let open = match GetOpenClipboardWindow() {
            Ok(h) if !h.is_invalid() => {
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let mut buf = [0u16; 64];
                let n = GetClassNameW(h, &mut buf).max(0) as usize;
                format!("{:#x} pid {pid} class \"{}\"", h.0 as usize, String::from_utf16_lossy(&buf[..n]))
            }
            _ => "none".into(),
        };
        format!("open by {open}, number {}, text {}", GetClipboardSequenceNumber(), IsClipboardFormatAvailable(13).is_ok())
    }
}

/// The watched edit box: logs its keys and focus, and around each paste (Ctrl+V's character, or `WM_PASTE`)
/// the clipboard's state before the box handles it and the text's length after.
unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    watch("edit", msg, wp, lp);
    let old = OLD_EDIT_PROC.with(|o| o.get());
    // SAFETY: the box's own procedure, stored when the box was subclassed, called with the message it got.
    let call = || unsafe { CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(old), hwnd, msg, wp, lp) };
    let paste = (msg == WM_CHAR && wp.0 == 0x16) || msg == WM_PASTE_;
    if !paste {
        return call();
    }
    // SAFETY: a message to this process's own box.
    let len = || unsafe { SendMessageW(hwnd, WM_GETTEXTLENGTH, None, None).0 };
    let what = if msg == WM_PASTE_ { "WM_PASTE" } else { "Ctrl+V's character" };
    plog(&format!("edit paste by {what}: before, {}, length {}", clipboard_state(), len()));
    let r = call();
    plog(&format!("edit paste by {what}: after, {}, length {}", clipboard_state(), len()));
    r
}

/// The raw box: keeps exactly the code units it is given.
unsafe extern "system" fn raw_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: messages of this process's own window; the pointers come with the messages that define them.
    unsafe {
        match msg {
            WM_LBUTTONDOWN => {
                let _ = SetFocus(Some(hwnd));
                LRESULT(0)
            }
            WM_GETDLGCODE => LRESULT(DLGC_WANTALLKEYS as isize | DLGC_WANTCHARS as isize),
            // Ctrl+V's own character (SYN) is the paste, not text.
            WM_CHAR if wp.0 != 0x16 => {
                RAW.with(|r| r.borrow_mut().push(wp.0 as u16));
                LRESULT(0)
            }
            WM_KEYDOWN if wp.0 == 0x56 && GetKeyState(0x11) < 0 => {
                raw_paste();
                LRESULT(0)
            }
            WM_PASTE => {
                raw_paste();
                LRESULT(0)
            }
            WM_GETTEXTLENGTH => LRESULT(RAW.with(|r| r.borrow().len()) as isize),
            WM_GETTEXT => {
                let max = wp.0;
                if max == 0 || lp.0 == 0 {
                    return LRESULT(0);
                }
                let n = RAW.with(|r| {
                    let r = r.borrow();
                    let n = r.len().min(max - 1);
                    std::ptr::copy_nonoverlapping(r.as_ptr(), lp.0 as *mut u16, n);
                    *(lp.0 as *mut u16).add(n) = 0;
                    n
                });
                LRESULT(n as isize)
            }
            WM_SETTEXT => {
                let mut units = Vec::new();
                if lp.0 != 0 {
                    let mut p = lp.0 as *const u16;
                    while *p != 0 {
                        units.push(*p);
                        p = p.add(1);
                    }
                }
                RAW.with(|r| *r.borrow_mut() = units);
                LRESULT(1)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Appends the clipboard's text, as it is, to the raw box.
fn raw_paste() {
    use ft_launcher_win::windows::Win32::Foundation::HGLOBAL;
    use ft_launcher_win::windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use ft_launcher_win::windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    // SAFETY: the clipboard is opened, read while its block is locked, and closed here.
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        if let Ok(h) = GetClipboardData(13) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if !p.is_null() {
                let max = GlobalSize(g) / 2;
                let units: Vec<u16> = std::slice::from_raw_parts(p, max).iter().copied().take_while(|u| *u != 0).collect();
                let _ = GlobalUnlock(g);
                RAW.with(|r| r.borrow_mut().extend(units));
            }
        }
        let _ = CloseClipboard();
    }
}

/// The rich edit box's character format over all its text (`CHARFORMAT2W`).
#[repr(C)]
struct CharFormat2 {
    cb_size: u32,
    dw_mask: u32,
    dw_effects: u32,
    y_height: i32,
    y_offset: i32,
    cr_text_color: u32,
    b_char_set: u8,
    b_pitch_and_family: u8,
    sz_face_name: [u16; 32],
    w_weight: u16,
    s_spacing: i16,
    cr_back_color: u32,
    lcid: u32,
    dw_cookie: u32,
    s_style: i16,
    w_kerning: u16,
    b_underline_type: u8,
    b_animation: u8,
    b_rev_author: u8,
    b_underline_color: u8,
}

const _: () = assert!(std::mem::size_of::<CharFormat2>() == 116, "the size of CHARFORMAT2W");

/// Bit 1: some of the text is bold; bit 2: some of it is a link. A mixed state counts as present.
fn rich_report(rich: HWND) -> isize {
    const EM_SETSEL: u32 = 0x00B1;
    const EM_GETCHARFORMAT: u32 = WM_USER + 58;
    const SCF_SELECTION: usize = 1;
    const CFM_BOLD: u32 = 1;
    const CFE_BOLD: u32 = 1;
    const CFM_LINK: u32 = 0x20;
    const CFE_LINK: u32 = 0x20;
    // SAFETY: messages to this process's own rich edit box; the structure outlives the call.
    unsafe {
        SendMessageW(rich, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let mut cf: CharFormat2 = std::mem::zeroed();
        cf.cb_size = std::mem::size_of::<CharFormat2>() as u32;
        cf.dw_mask = CFM_BOLD | CFM_LINK;
        SendMessageW(rich, EM_GETCHARFORMAT, Some(WPARAM(SCF_SELECTION)), Some(LPARAM(&mut cf as *mut _ as isize)));
        let bold = cf.dw_mask & CFM_BOLD == 0 || cf.dw_effects & CFE_BOLD != 0;
        let link = cf.dw_mask & CFM_LINK == 0 || cf.dw_effects & CFE_LINK != 0;
        isize::from(bold) | (isize::from(link) << 1)
    }
}
