//! Scans of the REQ-20 sources: shortcut folders and the packaged apps of the applications folder. Each scan
//! runs on a thread inside a COM apartment and returns raw items for the core catalog builder.

use std::path::{Path, PathBuf};

use ft_launcher_core::catalog::{RawItem, RawTarget, ScanOutcome, SourceId};
use windows::core::{w, Interface, GUID, HSTRING};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_REG_SZ};
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs,
    FOLDERID_PublicDesktop, IEnumShellItems, IShellItem, IShellItem2, IShellLinkW, IUniformResourceLocatorW,
    SHCreateItemFromParsingName, SHGetKnownFolderItem, SHGetKnownFolderPath, ShellLink, CLSID_InternetShortcut,
    KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

use crate::util::take_co_string;

/// Where a shortcut source lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Folder {
    /// Not scanned.
    Off,
    /// A known folder of this user, looked up on the thread that scans it, every time: a failed lookup is a
    /// failed scan that is tried again, never a source turned off (REQ-27).
    Known(GUID),
    /// A fixed folder (tests).
    Path(PathBuf),
}

impl Folder {
    /// The folder's path now. Can block on a redirected folder: call it on a scan thread only.
    pub fn resolve(&self) -> Option<PathBuf> {
        match self {
            Folder::Off => None,
            Folder::Path(p) => Some(p.clone()),
            // SAFETY: the returned string is ours and freed by `take_co_string`.
            Folder::Known(id) => unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }
                .ok()
                .map(|p| PathBuf::from(unsafe { take_co_string(p) }))
                .filter(|p| !p.as_os_str().is_empty()),
        }
    }
}

/// Where each source lives. Tests point the folders at temporary trees and turn the packaged apps off.
#[derive(Clone, Debug)]
pub struct SourceDirs {
    pub start_menu_user: Folder,
    pub start_menu_common: Folder,
    pub desktop_user: Folder,
    pub desktop_common: Folder,
    pub packaged: bool,
}

impl SourceDirs {
    /// The known folders of this user and the packaged apps. Looks nothing up: the scans do.
    pub fn system() -> SourceDirs {
        SourceDirs {
            start_menu_user: Folder::Known(FOLDERID_Programs),
            start_menu_common: Folder::Known(FOLDERID_CommonPrograms),
            desktop_user: Folder::Known(FOLDERID_Desktop),
            desktop_common: Folder::Known(FOLDERID_PublicDesktop),
            packaged: true,
        }
    }

    /// Every source off.
    pub fn none() -> SourceDirs {
        SourceDirs { start_menu_user: Folder::Off, start_menu_common: Folder::Off, desktop_user: Folder::Off, desktop_common: Folder::Off, packaged: false }
    }

    pub fn folder(&self, source: SourceId) -> &Folder {
        match source {
            SourceId::StartMenuUser => &self.start_menu_user,
            SourceId::StartMenuCommon => &self.start_menu_common,
            SourceId::DesktopUser => &self.desktop_user,
            SourceId::DesktopCommon => &self.desktop_common,
            SourceId::PackagedApps => &Folder::Off,
        }
    }

    pub fn folder_mut(&mut self, source: SourceId) -> Option<&mut Folder> {
        match source {
            SourceId::StartMenuUser => Some(&mut self.start_menu_user),
            SourceId::StartMenuCommon => Some(&mut self.start_menu_common),
            SourceId::DesktopUser => Some(&mut self.desktop_user),
            SourceId::DesktopCommon => Some(&mut self.desktop_common),
            SourceId::PackagedApps => None,
        }
    }

    pub fn enabled(&self, source: SourceId) -> bool {
        match source {
            SourceId::PackagedApps => self.packaged,
            s => *self.folder(s) != Folder::Off,
        }
    }
}

/// Start-menu folders include their subfolders; desktops only their top level (REQ-20).
pub fn recursive(source: SourceId) -> bool {
    matches!(source, SourceId::StartMenuUser | SourceId::StartMenuCommon)
}

/// One scan of one source. Call on a scan thread with a COM apartment.
pub fn scan(source: SourceId, dirs: &SourceDirs) -> ScanOutcome {
    match source {
        SourceId::PackagedApps => scan_packaged(),
        s => match dirs.folder(s) {
            Folder::Off => ScanOutcome::Ok(Vec::new()),
            f => match f.resolve() {
                Some(dir) => scan_folder(s, &dir, recursive(s)),
                None => ScanOutcome::Failed,
            },
        },
    }
}

/// A folder that cannot be read, or one of whose subfolders cannot be read, fails as a whole so the last
/// good items stay (REQ-27). A shortcut file in it that cannot be read is reported as such and keeps the item
/// it gave before; the scan is then partial and is tried again.
pub fn scan_folder(source: SourceId, dir: &Path, recurse: bool) -> ScanOutcome {
    let mut files = Vec::new();
    if walk(dir, recurse, &mut files).is_err() {
        return ScanOutcome::Failed;
    }
    let mut items = Vec::with_capacity(files.len());
    let mut unreadable = Vec::new();
    for f in files {
        match read_item(source, &f) {
            Some(item) => items.push(item),
            None => unreadable.push(f.to_string_lossy().to_string()),
        }
    }
    if unreadable.is_empty() {
        ScanOutcome::Ok(items)
    } else {
        ScanOutcome::Partial { items, unreadable }
    }
}

fn walk(dir: &Path, recurse: bool, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let ft = e.file_type()?;
        if ft.is_dir() {
            if recurse {
                walk(&p, recurse, out)?;
            }
        } else if matches!(extension(&p).as_deref(), Some("lnk" | "url")) {
            out.push(p);
        }
    }
    Ok(())
}

fn extension(p: &Path) -> Option<String> {
    p.extension().map(|e| e.to_string_lossy().to_lowercase())
}

/// A shortcut or Internet shortcut as a raw item; `None` when the file, its name or its data could not be read.
pub fn read_item(source: SourceId, file: &Path) -> Option<RawItem> {
    let file_s = file.to_string_lossy().to_string();
    let display_name = display_name(&file_s)?;
    let target = match extension(file).as_deref() {
        Some("lnk") => {
            let link = read_link(&file_s)?;
            RawTarget::File { path: link.target, arguments: link.arguments, working_dir: link.working_dir }
        }
        Some("url") => {
            let url = read_url(&file_s)?;
            let has = scheme_of(&url).is_some_and(has_handler);
            RawTarget::Url { url, scheme_has_handler: has }
        }
        _ => return None,
    };
    Some(RawItem { source, file: Some(file_s), display_name, target })
}

/// The name the shell shows for a file, localized names applied (REQ-23).
pub fn display_name(path: &str) -> Option<String> {
    // SAFETY: COM calls on a valid item; the returned string is freed by `take_co_string`.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let s = take_co_string(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?);
        (!s.is_empty()).then_some(s)
    }
}

pub struct Link {
    pub target: String,
    pub arguments: String,
    pub working_dir: String,
}

/// The longest path the system handles, in UTF-16 units with the terminating NUL; it also covers the
/// documented limits of a shortcut's arguments and start directory.
const LONGEST: usize = 32_768;

/// The text of a buffer a getter filled; `None` when it filled the whole buffer, so the text may be cut.
fn whole(buf: &[u16]) -> Option<String> {
    buf.iter().position(|&c| c == 0).map(|n| String::from_utf16_lossy(&buf[..n]))
}

/// Target path (environment variables expanded), arguments and start directory of a shortcut file; `None`
/// when any of them could not be read whole.
pub fn read_link(path: &str) -> Option<Link> {
    // SAFETY: COM calls on objects created here; buffers outlive the calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut target = vec![0u16; LONGEST];
        // A shortcut to something that is not a file has no path: that is an empty target, not an error.
        link.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        let mut args = vec![0u16; LONGEST];
        link.GetArguments(&mut args).ok()?;
        let mut wd = vec![0u16; LONGEST];
        link.GetWorkingDirectory(&mut wd).ok()?;
        Some(Link { target: whole(&target)?, arguments: whole(&args)?, working_dir: whole(&wd)? })
    }
}

/// The address of an Internet shortcut file.
pub fn read_url(path: &str) -> Option<String> {
    // SAFETY: COM calls on objects created here; the returned string is freed by `take_co_string`.
    unsafe {
        let url: IUniformResourceLocatorW = CoCreateInstance(&CLSID_InternetShortcut, None, CLSCTX_INPROC_SERVER).ok()?;
        url.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let s = take_co_string(url.GetURL().ok()?);
        (!s.is_empty()).then_some(s)
    }
}

fn scheme_of(url: &str) -> Option<&str> {
    let (s, _) = url.split_once(':')?;
    (!s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))).then_some(s)
}

/// Whether a URL scheme is registered as a protocol on this machine (REQ-21).
pub fn has_handler(scheme: &str) -> bool {
    // SAFETY: a size query with no output buffer.
    unsafe {
        let mut size = 0u32;
        RegGetValueW(HKEY_CLASSES_ROOT, &HSTRING::from(scheme), w!("URL Protocol"), RRF_RT_REG_SZ, None, None, Some(&mut size)).is_ok()
    }
}

/// The packaged apps of the applications folder: items that carry a package family name (REQ-20).
pub fn scan_packaged() -> ScanOutcome {
    // SAFETY: COM enumeration on objects created here; returned strings are freed by `take_co_string`.
    unsafe {
        let mut key = PROPERTYKEY::default();
        if PSGetPropertyKeyFromName(w!("System.AppUserModel.PackageFamilyName"), &mut key).is_err() {
            return ScanOutcome::Failed;
        }
        let Ok(apps) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else {
            return ScanOutcome::Failed;
        };
        let Ok(en) = apps.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return ScanOutcome::Failed;
        };
        let mut items = Vec::new();
        loop {
            let mut one = [None];
            let mut fetched = 0u32;
            // An error partway is a failed scan, never a shorter list (REQ-27).
            if en.Next(&mut one, Some(&mut fetched)).is_err() {
                return ScanOutcome::Failed;
            }
            if fetched == 0 {
                break;
            }
            let Some(item) = one[0].take() else { return ScanOutcome::Failed };
            let family = item.cast::<IShellItem2>().ok().and_then(|i2| i2.GetString(&key).ok()).map(|s| take_co_string(s));
            if family.is_none_or(|f| f.is_empty()) {
                continue;
            }
            let (Ok(name), Ok(id)) = (item.GetDisplayName(SIGDN_NORMALDISPLAY), item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)) else {
                return ScanOutcome::Failed;
            };
            let (name, id) = (take_co_string(name), take_co_string(id));
            if name.is_empty() || id.is_empty() {
                return ScanOutcome::Failed;
            }
            items.push(RawItem { source: SourceId::PackagedApps, file: None, display_name: name, target: RawTarget::Packaged { app_id: id } });
        }
        ScanOutcome::Ok(items)
    }
}

/// The parsing name the shell uses for a packaged app, for its icon.
pub fn app_parsing_name(app_id: &str) -> String {
    format!("shell:AppsFolder\\{app_id}")
}

/// Whether a local path exists, without following anything over the network for longer than the system does.
pub fn path_exists(path: &str) -> bool {
    Path::new(path).exists()
}

#[cfg(test)]
mod tests {
    use super::whole;

    /// Finding 14: text that fills its whole buffer may have been cut, so it is not taken.
    #[test]
    fn a_filled_buffer_is_not_taken_as_whole_text() {
        let full: Vec<u16> = "abc".encode_utf16().collect();
        assert_eq!(whole(&full), None);
        let mut ended = full.clone();
        ended.push(0);
        assert_eq!(whole(&ended).as_deref(), Some("abc"));
    }
}
