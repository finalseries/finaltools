//! Which folder a File Explorer window shows (REQ-331, REQ-332, K-19), read on a thread of its own through the
//! shell's window list. Other windows' handles are compared, never their folders.

use ft_actions_core::content::Unread;
use windows::core::{Interface, HRESULT};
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
/// a place with no file-system path (This PC, Home, a search, a zip). Every entry of the shell's list must be told
/// apart: one whose window cannot be learned (the item call fails, it is no browser object, its handle call fails)
/// makes the read `NoPath`, since it could be another tab of this window; so does a list whose count changed while it
/// was read. `Gone` when the window is not in the shell's list, or no longer belongs to that thread once read.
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
    let mut answers = Vec::new();
    for i in 0..count {
        let app = match list.Item(&VARIANT::from(i)) {
            // A success code with no object: the binding's empty error, whose code is S_OK. No window at this index.
            Err(e) if e.code() == HRESULT(0) => {
                answers.push(Answer::Empty);
                continue;
            }
            Err(_) => None,
            Ok(d) => d.cast::<IWebBrowserApp>().ok(),
        };
        let Some((app, h)) = app.and_then(|a| a.HWND().ok().map(|h| (a, h))) else {
            answers.push(Answer::Unknown);
            continue;
        };
        if h.0 != window.0 as isize {
            answers.push(Answer::Other);
            continue;
        }
        // A view of this window that cannot be read could be the tab in front: the tabs cannot be told apart.
        let view = view_of(&app).ok_or(Unread::NoPath)?;
        let shown = IUnknown_GetWindow(&view).map_err(|_| Unread::NoPath)?;
        let guard = IsWindowVisible(shown).as_bool() && IsChild(window, shown).as_bool();
        answers.push(Answer::This((view, guard)));
    }
    // Entries that moved while the list was read could have been passed over.
    if list.Count().map_err(|_| Unread::NoPath)? != count {
        return Err(Unread::NoPath);
    }
    match the_only(this_windows(answers)?)? {
        (view, true) => path_of(&view),
        (_, false) => Err(Unread::NoPath),
    }
}

/// What one entry of the shell's list answered.
enum Answer<V> {
    /// No object at that index.
    Empty,
    /// Another window's entry.
    Other,
    /// An entry whose window could not be learned.
    Unknown,
    /// This window's entry, with what was read of it.
    This(V),
}

/// This window's entries, when every entry was told apart; one that was not could be another tab, so `NoPath`.
fn this_windows<V>(answers: Vec<Answer<V>>) -> Result<Vec<V>, Unread> {
    let mut this = Vec::new();
    for a in answers {
        match a {
            Answer::Empty | Answer::Other => {}
            Answer::Unknown => return Err(Unread::NoPath),
            Answer::This(v) => this.push(v),
        }
    }
    Ok(this)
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

    /// The read as a whole: what each entry answered, then the one view.
    fn pick(answers: Vec<Answer<(&'static str, bool)>>) -> Result<(&'static str, bool), Unread> {
        the_only(this_windows(answers)?)
    }

    #[test]
    fn a_folder_only_when_every_entry_was_told_apart() {
        use Answer::*;
        // The tab behind is readable and the entry of the tab in front could not be told apart: no folder.
        assert_eq!(pick(vec![This(("behind", true)), Unknown]), Err(Unread::NoPath));
        assert_eq!(pick(vec![Unknown, This(("behind", true))]), Err(Unread::NoPath));
        // Unknown, and none of this window: still not known to be gone.
        assert_eq!(pick(vec![Unknown, Other]), Err(Unread::NoPath));
        assert_eq!(pick(vec![Unknown]), Err(Unread::NoPath));
        // An empty slot is no entry.
        assert_eq!(pick(vec![Empty, This(("one", true))]), Ok(("one", true)));
        assert_eq!(pick(vec![This(("one", true)), Empty, Other]), Ok(("one", true)));
        // Other windows only, or nothing: gone.
        assert_eq!(pick(vec![Other, Other]), Err(Unread::Gone));
        assert_eq!(pick(vec![Empty]), Err(Unread::Gone));
        assert_eq!(pick(vec![]), Err(Unread::Gone));
        // Several of this window's entries, all told apart: several tabs.
        assert_eq!(pick(vec![This(("one", true)), Other, This(("two", true))]), Err(Unread::SeveralTabs));
        // An unknown entry wins over several tabs: it is not known to be that.
        assert_eq!(pick(vec![This(("one", true)), This(("two", true)), Unknown]), Err(Unread::NoPath));
    }
}
