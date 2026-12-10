//! Which folder a File Explorer window shows (REQ-331, REQ-332, K-19), read on a thread of its own through the
//! shell's window list. Other windows' handles are compared, never their folders.

use ft_actions_core::content::Unread;
use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    IFolderView, IPersistFolder2, IShellBrowser, IShellView, IShellWindows, IUnknown_GetWindow, IWebBrowserApp, SHGetNameFromIDList,
    ShellWindows, SID_STopLevelBrowser, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsChild, IsWindow, IsWindowVisible};

/// The file-system folder the File Explorer window `hwnd` shows, which belongs to process `pid` and thread `tid`.
/// Only a window with exactly one view in the shell's list (one tab) is read, and only when that view is visible and a
/// child of the window (`NoPath` when not). A window with several views gives `SeveralTabs`, whatever their visibility,
/// and no folder is read from any of them: measured (probe R5), every tab's view reports visible and a child of the
/// window, so visibility cannot tell the tab in front from the others. `NoPath` for a view that cannot be read and for
/// a place with no file-system path (This PC, Home, a search, a zip). `Gone` when the window is not in the shell's
/// list, or no longer belongs to that thread once read.
pub fn folder_of(hwnd: isize, pid: u32, tid: u32) -> Result<String, Unread> {
    // SAFETY: COM is set up and torn down on this thread around the read; every interface is released before.
    let folder = unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let folder = read(HWND(hwnd as _));
        if init.is_ok() {
            CoUninitialize();
        }
        folder
    };
    let window = HWND(hwnd as _);
    let mut owner = 0;
    // SAFETY: plain queries on a window handle.
    let same = unsafe { IsWindow(Some(window)).as_bool() && GetWindowThreadProcessId(window, Some(&mut owner)) == tid && owner == pid };
    if same {
        folder
    } else {
        Err(Unread::Gone)
    }
}

/// # Safety
/// COM is initialized on this thread.
unsafe fn read(window: HWND) -> Result<String, Unread> {
    let list: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).map_err(|_| Unread::NoPath)?;
    let count = list.Count().map_err(|_| Unread::NoPath)?;
    let mut views = Vec::new();
    for i in 0..count {
        let Some(app) = list.Item(&VARIANT::from(i)).ok().and_then(|d| d.cast::<IWebBrowserApp>().ok()) else { continue };
        if !app.HWND().is_ok_and(|h| h.0 == window.0 as isize) {
            continue;
        }
        // A view of this window that cannot be read could be the tab in front: the tabs cannot be told apart.
        let view = view_of(&app).ok_or(Unread::NoPath)?;
        let shown = IUnknown_GetWindow(&view).map_err(|_| Unread::NoPath)?;
        let guard = IsWindowVisible(shown).as_bool() && IsChild(window, shown).as_bool();
        views.push((view, guard));
    }
    match the_only(views)? {
        (view, true) => path_of(&view),
        (_, false) => Err(Unread::NoPath),
    }
}

/// The one view of a window: none in the shell's list is `Gone`, several (tabs, which cannot be told apart) are
/// `SeveralTabs`.
fn the_only<T>(mut views: Vec<T>) -> Result<T, Unread> {
    match views.len() {
        0 => Err(Unread::Gone),
        1 => Ok(views.remove(0)),
        _ => Err(Unread::SeveralTabs),
    }
}

/// One entry's active view.
unsafe fn view_of(app: &IWebBrowserApp) -> Option<IShellView> {
    let services: IServiceProvider = app.cast().ok()?;
    let browser: IShellBrowser = services.QueryService(&SID_STopLevelBrowser).ok()?;
    browser.QueryActiveShellView().ok()
}

/// The view's folder as a file-system path.
unsafe fn path_of(view: &IShellView) -> Result<String, Unread> {
    let folder: IPersistFolder2 = view.cast::<IFolderView>().and_then(|v| v.GetFolder()).map_err(|_| Unread::NoPath)?;
    let pidl = folder.GetCurFolder().map_err(|_| Unread::NoPath)?;
    let name = SHGetNameFromIDList(pidl, SIGDN_FILESYSPATH);
    CoTaskMemFree(Some(pidl as _));
    let name = name.map_err(|_| Unread::NoPath)?;
    let path = name.to_string().map_err(|_| Unread::NoPath);
    CoTaskMemFree(Some(name.0 as _));
    path.and_then(|p| if p.is_empty() { Err(Unread::NoPath) } else { Ok(p) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_with_one_view_is_read() {
        // One view, met or not by the visible-and-child guard: that one, which the guard then decides on.
        assert_eq!(the_only(vec![("one", true)]), Ok(("one", true)));
        assert_eq!(the_only(vec![("one", false)]), Ok(("one", false)));
        // Several views: no folder from any of them, whatever their visibility, all shown or one shown.
        assert_eq!(the_only(vec![("one", true), ("two", true), ("three", true)]), Err(Unread::SeveralTabs));
        assert_eq!(the_only(vec![("one", false), ("two", true)]), Err(Unread::SeveralTabs));
        assert_eq!(the_only(vec![("one", false), ("two", false)]), Err(Unread::SeveralTabs));
        // None: the window is not in the shell's list.
        assert_eq!(the_only(Vec::<(&str, bool)>::new()), Err(Unread::Gone));
    }
}
