//! Scans of the REQ-20 sources: shortcut folders and the packaged apps of the applications folder. Each scan
//! runs on a thread inside a COM apartment and returns raw items for the core catalog builder.

use std::path::{Path, PathBuf};

use ft_launcher_core::catalog::{RawItem, RawTarget, ScanOutcome, SourceId};
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Foundation::{MAX_PATH, PROPERTYKEY};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_REG_SZ};
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs,
    FOLDERID_PublicDesktop, IEnumShellItems, IShellItem, IShellItem2, IShellLinkW, IUniformResourceLocatorW,
    SHCreateItemFromParsingName, SHGetKnownFolderItem, SHGetKnownFolderPath, ShellLink, CLSID_InternetShortcut,
    KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

use crate::util::{from_wide, take_co_string};

/// Where each source lives. Tests point the folders at temporary trees and turn the packaged apps off.
#[derive(Clone, Debug, Default)]
pub struct SourceDirs {
    pub start_menu_user: Option<PathBuf>,
    pub start_menu_common: Option<PathBuf>,
    pub desktop_user: Option<PathBuf>,
    pub desktop_common: Option<PathBuf>,
    pub packaged: bool,
}

impl SourceDirs {
    /// The known folders of this machine and the packaged apps.
    pub fn system() -> SourceDirs {
        let known = |id| {
            // SAFETY: the returned string is ours and freed by `take_co_string`.
            unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok().map(|p| PathBuf::from(unsafe { take_co_string(p) }))
        };
        SourceDirs {
            start_menu_user: known(&FOLDERID_Programs),
            start_menu_common: known(&FOLDERID_CommonPrograms),
            desktop_user: known(&FOLDERID_Desktop),
            desktop_common: known(&FOLDERID_PublicDesktop),
            packaged: true,
        }
    }

    pub fn folder(&self, source: SourceId) -> Option<&Path> {
        match source {
            SourceId::StartMenuUser => self.start_menu_user.as_deref(),
            SourceId::StartMenuCommon => self.start_menu_common.as_deref(),
            SourceId::DesktopUser => self.desktop_user.as_deref(),
            SourceId::DesktopCommon => self.desktop_common.as_deref(),
            SourceId::PackagedApps => None,
        }
    }

    pub fn enabled(&self, source: SourceId) -> bool {
        match source {
            SourceId::PackagedApps => self.packaged,
            s => self.folder(s).is_some(),
        }
    }
}

/// Start-menu folders include their subfolders; desktops only their top level (REQ-20).
pub fn recursive(source: SourceId) -> bool {
    matches!(source, SourceId::StartMenuUser | SourceId::StartMenuCommon)
}

/// One scan of one source. Call on a thread with a COM apartment.
pub fn scan(source: SourceId, dirs: &SourceDirs) -> ScanOutcome {
    match source {
        SourceId::PackagedApps => scan_packaged(),
        s => match dirs.folder(s) {
            Some(dir) => scan_folder(s, dir, recursive(s)),
            None => ScanOutcome::Ok(Vec::new()),
        },
    }
}

/// A folder that cannot be read, or one of whose subfolders cannot be read, fails as a whole so the last
/// good items stay (REQ-27).
pub fn scan_folder(source: SourceId, dir: &Path, recurse: bool) -> ScanOutcome {
    let mut files = Vec::new();
    if walk(dir, recurse, &mut files).is_err() {
        return ScanOutcome::Failed;
    }
    let mut items = Vec::with_capacity(files.len());
    for f in files {
        if let Some(item) = read_item(source, &f) {
            items.push(item);
        }
    }
    ScanOutcome::Ok(items)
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

/// A shortcut or Internet shortcut as a raw item; `None` when the file cannot be read as one.
pub fn read_item(source: SourceId, file: &Path) -> Option<RawItem> {
    let file_s = file.to_string_lossy().to_string();
    let display_name = display_name(&file_s).unwrap_or_else(|| file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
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

/// Target path (environment variables expanded), arguments and start directory of a shortcut file.
pub fn read_link(path: &str) -> Option<Link> {
    // SAFETY: COM calls on objects created here; buffers outlive the calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut target = vec![0u16; 32768];
        let _ = link.GetPath(&mut target, std::ptr::null_mut(), 0);
        let mut args = vec![0u16; 32768];
        let _ = link.GetArguments(&mut args);
        let mut wd = vec![0u16; MAX_PATH as usize * 4];
        let _ = link.GetWorkingDirectory(&mut wd);
        Some(Link { target: from_wide(&target), arguments: from_wide(&args), working_dir: from_wide(&wd) })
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
            if en.Next(&mut one, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = one[0].take() else { break };
            let family = item.cast::<IShellItem2>().ok().and_then(|i2| i2.GetString(&key).ok()).map(|s| take_co_string(s));
            if family.is_none_or(|f| f.is_empty()) {
                continue;
            }
            let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).map(|s| take_co_string(s)).unwrap_or_default();
            let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).map(|s| take_co_string(s)).unwrap_or_default();
            if name.is_empty() || id.is_empty() {
                continue;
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
