//! Test builds only. A probe window for the desktop tests.
//!
//! `ft-probe editor <title> <x> <y>`: stands in for a plain text editor. Its input box has no input method, so
//! injected letters become text. Posting it `WM_APP + 1` with a window handle in `wParam` asks it to give that
//! window the foreground, which it may do while it has the foreground itself.
//!
//! Any other arguments: stands in for a launched app. When `FT_PROBE_RECORD` names a file, it writes its start
//! directory and arguments there first, then shows a window titled `ft-probe target` for 20 seconds.
#![windows_subsystem = "windows"]

use ft_launcher_win::windows::core::{w, HSTRING, PCWSTR};
use ft_launcher_win::windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use ft_launcher_win::windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use ft_launcher_win::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use ft_launcher_win::windows::Win32::UI::Input::Ime::{ImmAssociateContext, HIMC};
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("FtProbe");
const WM_GIVE_FOREGROUND: u32 = WM_APP + 1;
const CLOSE_TIMER: usize = 1;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("editor") {
        let title = args.get(1).cloned().unwrap_or_else(|| "ft-probe editor".into());
        let x = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(120);
        let y = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(120);
        window(&title, x, y, true);
    } else {
        if let Ok(record) = std::env::var("FT_PROBE_RECORD") {
            let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default();
            let _ = std::fs::write(record, format!("cwd\t{cwd}\nargs\t{}\n", args.join("\t")));
        }
        window("ft-probe target", 200, 200, false);
    }
}

fn window(title: &str, x: i32, y: i32, editor: bool) {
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
        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            10,
            10,
            400,
            30,
            Some(hwnd),
            None,
            Some(instance),
            None,
        )
        .expect("probe edit");
        ImmAssociateContext(edit, HIMC::default());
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
    // SAFETY: messages of this process's own window.
    unsafe {
        match msg {
            WM_SETFOCUS => {
                if let Ok(edit) = FindWindowExW(Some(hwnd), None, w!("EDIT"), PCWSTR::null()) {
                    let _ = SetFocus(Some(edit));
                }
                LRESULT(0)
            }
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
