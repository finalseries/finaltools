//! What the launcher window opens over itself: popup menus, the alias prompt and the system file dialogs. Each
//! runs a modal loop; the caller holds no borrow of the app state across these calls.

use std::cell::Cell;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::HFONT;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{ImmAssociateContext, HIMC};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VIRTUAL_KEY, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::Controls::BST_CHECKED;
use windows::Win32::UI::WindowsAndMessaging::{
    IsDialogMessageW, BM_GETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, HMENU, WM_COMMAND, WS_TABSTOP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetMessageW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SendMessageW, SetForegroundWindow, ShowWindow, TrackPopupMenuEx, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, ES_AUTOHSCROLL, IDC_ARROW, MF_STRING, MSG, SW_SHOW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TPM_TOPALIGN, WA_INACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_KEYDOWN, WM_NULL, WM_SETFONT,
    WNDCLASSEXW, WS_BORDER, WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::util::take_co_string;

pub const PROMPT_CLASS: &str = "FinalTools.Prompt";

thread_local! {
    /// Set while a menu, prompt or dialog of the launcher is open: the launcher window does not hide then.
    static MODAL: Cell<u32> = const { Cell::new(0) };
    /// The prompt's answer: `Some(true)` confirmed, `Some(false)` cancelled.
    static PROMPT_DONE: Cell<Option<bool>> = const { Cell::new(None) };
}

pub fn modal_open() -> bool {
    MODAL.with(|m| m.get() > 0)
}

struct Modal;

impl Modal {
    fn enter() -> Modal {
        MODAL.with(|m| m.set(m.get() + 1));
        Modal
    }
}

impl Drop for Modal {
    fn drop(&mut self) {
        MODAL.with(|m| m.set(m.get().saturating_sub(1)));
    }
}

/// Whether a window belongs to this process.
pub fn ours(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: plain queries.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid == windows::Win32::System::Threading::GetCurrentProcessId()
    }
}

/// Shows a popup menu at a screen point and returns the index of the chosen label.
pub fn track_menu(owner: HWND, labels: &[String], at: POINT) -> Option<usize> {
    let _modal = Modal::enter();
    // SAFETY: a menu created, shown and destroyed here; the owner is our window.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, label) in labels.iter().enumerate() {
            let _ = AppendMenuW(menu, MF_STRING, i + 1, &HSTRING::from(label.replace('&', "&&")));
        }
        let _ = SetForegroundWindow(owner);
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN;
        let cmd = TrackPopupMenuEx(menu, flags.0, at.x, at.y, owner, None).0;
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        usize::try_from(cmd).ok().filter(|&c| c >= 1 && c <= labels.len()).map(|c| c - 1)
    }
}

/// The system file or folder dialog, owned by the launcher window.
pub fn pick_path(owner: HWND, folder: bool) -> Option<String> {
    let _modal = Modal::enter();
    // SAFETY: COM calls on a dialog created here; the returned string is freed by `take_co_string`.
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut o = d.GetOptions().ok()?;
        o |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        o |= if folder { FOS_PICKFOLDERS } else { FOS_FILEMUSTEXIST };
        d.SetOptions(o).ok()?;
        let _ = d.SetTitle(if folder { w!("添加文件夹") } else { w!("添加文件") });
        d.Show(Some(owner)).ok()?;
        let item = d.GetResult().ok()?;
        let path = take_co_string(item.GetDisplayName(SIGDN_FILESYSPATH).ok()?);
        (!path.is_empty()).then_some(path)
    }
}

unsafe extern "system" fn prompt_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE && !ours(HWND(lp.0 as *mut _)) => {
            PROMPT_DONE.with(|d| d.set(Some(false)));
        }
        WM_CLOSE => {
            PROMPT_DONE.with(|d| d.set(Some(false)));
            return LRESULT(0);
        }
        // The clear dialog's buttons; Enter and Esc arrive here the same way (`IsDialogMessageW`).
        WM_COMMAND if matches!(wp.0 & 0xFFFF, ID_OK | ID_CANCEL) => {
            PROMPT_DONE.with(|d| d.set(Some(wp.0 & 0xFFFF == ID_OK)));
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: default handling of a message for our window.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn register_prompt_class(instance: HINSTANCE) {
    let class = HSTRING::from(PROMPT_CLASS);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(prompt_proc),
        hInstance: instance,
        // SAFETY: a system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH((windows::Win32::Graphics::Gdi::COLOR_WINDOW.0 + 1) as usize as *mut _),
        lpszClassName: PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    // SAFETY: the class structure and its strings outlive the call; registering twice only fails.
    unsafe {
        RegisterClassExW(&wc);
    }
}

/// A window destroyed when this goes out of scope.
struct DestroyOnDrop(HWND);

impl Drop for DestroyOnDrop {
    fn drop(&mut self) {
        // SAFETY: destroying a window this module created, once.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// The alias prompt (implementer-chosen means for REQ-33): one input line under a label, owned by the launcher
/// window; Enter confirms, Esc cancels, and so does activating another application.
pub fn ask_alias(owner: HWND, name: &str, dpi: u32, font: HFONT, detach_input_method: bool) -> Option<String> {
    let _modal = Modal::enter();
    let px = |dip: i32| dip * dpi as i32 / 96;
    // SAFETY: windows created, run and destroyed here; every string outlives its call.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        register_prompt_class(instance);
        let mut owner_rect = RECT::default();
        let _ = GetWindowRect(owner, &mut owner_rect);
        let (w, h) = (owner_rect.right - owner_rect.left, px(96));
        let prompt = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            &HSTRING::from(PROMPT_CLASS),
            w!("添加别名"),
            WS_POPUP | WS_BORDER,
            owner_rect.left,
            owner_rect.top + px(56),
            w,
            h,
            Some(owner),
            None,
            Some(instance),
            None,
        )
        .ok()?;
        // Destroys the prompt and its children on every way out, early ones included.
        let _prompt_guard = DestroyOnDrop(prompt);
        let label = HSTRING::from(format!("为「{name}」添加别名（Enter 确认，Esc 取消）"));
        let label_w = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), &label, WS_CHILD | WS_VISIBLE, px(12), px(10), w - px(24), px(28), Some(prompt), None, Some(instance), None).ok();
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            px(12),
            px(44),
            w - px(24),
            px(36),
            Some(prompt),
            None,
            Some(instance),
            None,
        )
        .ok()?;
        for c in [label_w, Some(edit)].into_iter().flatten() {
            SendMessageW(c, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
        if detach_input_method {
            ImmAssociateContext(edit, HIMC::default());
        }
        PROMPT_DONE.with(|d| d.set(None));
        let _ = ShowWindow(prompt, SW_SHOW);
        let _ = SetForegroundWindow(prompt);
        let _ = SetFocus(Some(edit));
        let mut msg = MSG::default();
        let confirmed = loop {
            if let Some(done) = PROMPT_DONE.with(|d| d.get()) {
                break done;
            }
            let r = GetMessageW(&mut msg, None, 0, 0).0;
            if r <= 0 {
                if r == 0 {
                    PostQuitMessage(msg.wParam.0 as i32);
                }
                break false;
            }
            if msg.hwnd == edit && msg.message == WM_KEYDOWN {
                let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
                if vk == VK_RETURN || vk == VK_ESCAPE {
                    PROMPT_DONE.with(|d| d.set(Some(vk == VK_RETURN)));
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        };
        let text = text_of(edit);
        let alias = text.trim().to_string();
        (confirmed && !alias.is_empty()).then_some(alias)
    }
}

const ID_OK: usize = 1;
const ID_CANCEL: usize = 2;
const ID_PINNED_TOO: usize = 3;

/// The clear dialog (REQ-292, REQ-293; plan 1.6): what is cleared, the check box 同时移除置顶项 (off, and
/// focused so Space ticks it), 清空 and 取消. Enter confirms unless 取消 has the focus; Esc cancels, and so does
/// activating another application. `scope` names what is cleared. `Some(pinned_too)` when confirmed.
pub fn ask_clear(owner: HWND, scope: &str, dpi: u32, font: HFONT) -> Option<bool> {
    let _modal = Modal::enter();
    let px = |dip: i32| dip * dpi as i32 / 96;
    // SAFETY: windows created, run and destroyed here; every string outlives its call.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        register_prompt_class(instance);
        let mut owner_rect = RECT::default();
        let _ = GetWindowRect(owner, &mut owner_rect);
        let (w, h) = (px(380), px(156));
        let x = owner_rect.left + ((owner_rect.right - owner_rect.left) - w) / 2;
        let dialog = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            &HSTRING::from(PROMPT_CLASS),
            w!("清空剪贴板历史"),
            WS_POPUP | WS_BORDER,
            x,
            owner_rect.top + px(56),
            w,
            h,
            Some(owner),
            None,
            Some(instance),
            None,
        )
        .ok()?;
        let _guard = DestroyOnDrop(dialog);
        let child = |class: PCWSTR, text: &HSTRING, style: WINDOW_STYLE, x: i32, y: i32, cw: i32, ch: i32, id: usize| {
            CreateWindowExW(WINDOW_EX_STYLE(0), class, text, WS_CHILD | WS_VISIBLE | style, x, y, cw, ch, Some(dialog), Some(HMENU(id as *mut _)), Some(instance), None).ok()
        };
        let label = HSTRING::from(format!("{scope}？置顶的条目默认保留。"));
        let label_w = child(w!("STATIC"), &label, WINDOW_STYLE(0), px(12), px(12), w - px(24), px(28), 0);
        let check = child(w!("BUTTON"), &HSTRING::from("同时移除置顶项"), WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), px(12), px(48), w - px(24), px(28), ID_PINNED_TOO)?;
        let ok = child(w!("BUTTON"), &HSTRING::from("清空"), WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), w - px(196), h - px(52), px(88), px(32), ID_OK);
        let cancel = child(w!("BUTTON"), &HSTRING::from("取消"), WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), w - px(100), h - px(52), px(88), px(32), ID_CANCEL);
        for c in [label_w, Some(check), ok, cancel].into_iter().flatten() {
            SendMessageW(c, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
        PROMPT_DONE.with(|d| d.set(None));
        let _ = ShowWindow(dialog, SW_SHOW);
        let _ = SetForegroundWindow(dialog);
        let _ = SetFocus(Some(check));
        let mut msg = MSG::default();
        let confirmed = loop {
            if let Some(done) = PROMPT_DONE.with(|d| d.get()) {
                break done;
            }
            let r = GetMessageW(&mut msg, None, 0, 0).0;
            if r <= 0 {
                if r == 0 {
                    PostQuitMessage(msg.wParam.0 as i32);
                }
                break false;
            }
            // Tab, Space, Enter and Esc as in a dialog box.
            if IsDialogMessageW(dialog, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        };
        let pinned_too = SendMessageW(check, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize;
        confirmed.then_some(pinned_too)
    }
}

/// The text of an edit control.
pub fn text_of(edit: HWND) -> String {
    // SAFETY: the buffer is sized from the control's own length.
    unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got.min(n)])
    }
}
