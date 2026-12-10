//! The real calls. Each runs on a thread with a COM apartment. The two that hand something to another program
//! (an address to the browser, a network path to Explorer) do not exist in a `desktop-tests` build.

use std::path::{Path, PathBuf};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FOLDERID_Profile, SHGetKnownFolderPath, SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteExW, KF_FLAG_DONT_VERIFY,
    SEE_MASK_CLASSNAME, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::{Failure, Kind, Outcome};

pub(crate) fn home() -> Option<String> {
    known_folder(&FOLDERID_Profile)
}

pub(crate) fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub(crate) fn kind(path: &Path) -> Option<Kind> {
    std::fs::metadata(path).ok().map(|m| if m.is_dir() { Kind::Folder } else { Kind::File })
}

/// A preset terminal's program in its fixed places, in order (REQ-332): Windows Terminal's app execution alias,
/// PowerShell 7 installed or as an alias, Windows PowerShell, Command Prompt. Presence is `present`, the check the
/// bare-name lookup uses too.
pub(crate) fn find(file: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_System};
    let at = |id: &windows::core::GUID, rest: &str| known_folder(id).map(|f| Path::new(&f).join(rest));
    let places = match file.to_ascii_lowercase().as_str() {
        "wt.exe" => vec![at(&FOLDERID_LocalAppData, r"Microsoft\WindowsApps\wt.exe")],
        "pwsh.exe" => vec![at(&FOLDERID_ProgramFiles, r"PowerShell\7\pwsh.exe"), at(&FOLDERID_LocalAppData, r"Microsoft\WindowsApps\pwsh.exe")],
        "powershell.exe" => vec![at(&FOLDERID_System, r"WindowsPowerShell\v1.0\powershell.exe")],
        "cmd.exe" => vec![at(&FOLDERID_System, "cmd.exe")],
        _ => Vec::new(),
    };
    places.into_iter().flatten().find(|p| present(p))
}

/// What a candidate program path leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    /// A file, directly or through links.
    File,
    /// An app execution alias: a reparse point `metadata` cannot follow (error 1920).
    Alias,
    /// A folder, directly or through links.
    Folder,
    /// A link whose target is not there.
    Dangling,
    Missing,
}

fn entry(p: &Path) -> Entry {
    match std::fs::metadata(p) {
        Ok(m) if m.is_file() => Entry::File,
        Ok(_) => Entry::Folder,
        Err(e) if e.raw_os_error() == Some(1920) && is_reparse_point(p) => Entry::Alias,
        Err(_) if std::fs::symlink_metadata(p).is_ok() => Entry::Dangling,
        Err(_) => Entry::Missing,
    }
}

/// Whether an entry can be a program: it leads to a file, or is an app execution alias that cannot be followed. A
/// dangling link, a folder and a link to a folder are skipped, and the lookup goes on to the next place.
fn is_program(e: Entry) -> bool {
    matches!(e, Entry::File | Entry::Alias)
}

/// Whether a program file is there, by [`is_program`]; the preset's `find` and the bare-name lookup share it.
fn present(p: &Path) -> bool {
    is_program(entry(p))
}

/// The file a custom command's program word names, without starting it (REQ-333): a bare name is looked for in
/// the system folder, the Windows folder and each local absolute `PATH` folder (never the current folder, ours, or
/// a network folder), with `.exe` added when it has none; then the path is resolved through links, short names and
/// alternate spellings. An app execution alias cannot be resolved (error 1920); it is taken as its resolved folder
/// and its own name. A file that resolves to anything but a drive path (a link to a share) is refused, and so is a
/// resolved path that is not a file (a folder, or a link to one), before anything is asked to start. The word was
/// checked by `refused_spelling` before.
pub(crate) fn identify(word: &str) -> Result<(PathBuf, String), Failure> {
    let found = if word.contains(['\\', '/']) { Some(PathBuf::from(word)) } else { look_up(word) };
    let Some(path) = found else { return Err(Failure::NotInstalled) };
    let resolved = match std::fs::canonicalize(&path) {
        Ok(p) if std::fs::metadata(&p).is_ok_and(|m| m.is_file()) => p,
        Ok(_) => return Err(Failure::CommandRefused),
        Err(e) if e.raw_os_error() == Some(1920) && is_reparse_point(&path) => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return Err(Failure::NotInstalled) };
            std::fs::canonicalize(parent).map_err(|_| Failure::NotInstalled)?.join(name)
        }
        Err(_) => return Err(Failure::NotInstalled),
    };
    let text = resolved.to_str().ok_or(Failure::NotInstalled)?;
    let plain = PathBuf::from(on_a_drive(text).ok_or(Failure::CommandRefused)?);
    let name = plain.file_name().and_then(|n| n.to_str()).ok_or(Failure::NotInstalled)?.to_owned();
    Ok((plain, name))
}

/// A resolved identity as a plain drive path: `\\?\X:\…` loses its prefix, `X:\…` stays; anything else (a share
/// as `\\?\UNC\…`, a volume or device name, a relative text) is `None`, so a canonical path never turns relative.
fn on_a_drive(text: &str) -> Option<&str> {
    let plain = text.strip_prefix(r"\\?\").unwrap_or(text);
    let b = plain.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\').then_some(plain)
}

/// A bare program name in the folders Windows itself would look in, then `PATH`.
fn look_up(name: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_System, FOLDERID_Windows};
    let ours = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = [&FOLDERID_System, &FOLDERID_Windows].into_iter().filter_map(known_folder).map(PathBuf::from).collect();
    folders.extend(std::env::split_paths(&path).filter(|f| {
        let text = f.to_string_lossy();
        let local_absolute = text.len() > 2 && text.as_bytes()[1] == b':' && text[2..].starts_with(['\\', '/']);
        local_absolute && Some(f) != ours.as_ref()
    }));
    first_present(&folders, name, &entry)
}

/// The first of `folders` holding a program `name`, with `.exe` tried first when it has none: what `entry` says of
/// each candidate is judged by [`is_program`].
fn first_present(folders: &[PathBuf], name: &str, entry: &dyn Fn(&Path) -> Entry) -> Option<PathBuf> {
    let names: Vec<String> =
        if name.to_ascii_lowercase().ends_with(".exe") { vec![name.to_owned()] } else { vec![format!("{name}.exe"), name.to_owned()] };
    folders.iter().flat_map(|f| names.iter().map(move |n| f.join(n))).find(|p| is_program(entry(p)))
}

fn is_reparse_point(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// A known folder's path, as recorded: not verified, so a redirected folder's host is not contacted to find it.
fn known_folder(id: &windows::core::GUID) -> Option<String> {
    // SAFETY: the string comes from the shell and is freed once with the COM allocator.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// `open` on `file`, with no dialog of the shell's own. `class` pins the handler: with `Folder`, a file put in
/// the folder's place after the check is not started (SAFE-302).
fn execute(file: &str, class: Option<PCWSTR>) -> Outcome {
    let file = HSTRING::from(file);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | if class.is_some() { SEE_MASK_CLASSNAME } else { Default::default() },
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpClass: class.unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string the structure points at outlives the call.
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => Outcome::Done,
        Err(_) => Outcome::Failed(Failure::Refused),
    }
}

/// An `http://` or `https://` address in the default browser (REQ-317, REQ-324). Anything else is refused here
/// too, so no other kind of address reaches the shell (SAFE-302).
#[cfg(not(feature = "desktop-tests"))]
pub(crate) fn open_address(address: &str) -> Outcome {
    let web = ["http://", "https://"].iter().any(|s| address.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)));
    if !web {
        return Outcome::Failed(Failure::Refused);
    }
    execute(address, None)
}

pub(crate) fn open_folder(folder: &Path) -> Outcome {
    execute(&folder.to_string_lossy(), Some(w!("Folder")))
}

/// The folder that holds `file`, opened with `file` selected.
pub(crate) fn select_in_folder(file: &Path) -> Outcome {
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: the item list comes from the shell and is freed once with the COM allocator.
    unsafe {
        if SHParseDisplayName(&HSTRING::from(file.as_os_str()), None, &mut pidl, 0, None).is_err() || pidl.is_null() {
            return Outcome::Failed(Failure::Missing);
        }
        let r = SHOpenFolderAndSelectItems(pidl, None, 0);
        CoTaskMemFree(Some(pidl as *const _));
        if r.is_ok() {
            Outcome::Done
        } else {
            Outcome::Failed(Failure::Refused)
        }
    }
}

/// Explorer, as a process of its own started from the Windows folder, selects `path`; this process never reads it
/// (SAFE-304). `path` is one quoted argument: it holds no quote and does not end in `\`, so no text in it can end
/// the argument or add another, and `/select` only ever selects, never opens (SAFE-302).
#[cfg(not(feature = "desktop-tests"))]
pub(crate) fn select_in_explorer(path: &Path) -> Outcome {
    use std::os::windows::process::CommandExt;
    use windows::Win32::UI::Shell::FOLDERID_Windows;

    let text = path.to_string_lossy();
    if text.contains('"') || text.ends_with('\\') {
        return Outcome::Failed(Failure::Missing);
    }
    let Some(windows) = known_folder(&FOLDERID_Windows) else { return Outcome::Failed(Failure::Refused) };
    let started = std::process::Command::new(Path::new(&windows).join("explorer.exe")).raw_arg(format!("/select,\"{text}\"")).spawn();
    match started {
        Ok(_) => Outcome::Done,
        Err(_) => Outcome::Failed(Failure::Refused),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_verbatim_drive_path_loses_its_prefix() {
        assert_eq!(on_a_drive(r"\\?\C:\Tools\term.exe"), Some(r"C:\Tools\term.exe"));
        assert_eq!(on_a_drive(r"\\?\d:\x.exe"), Some(r"d:\x.exe"));
        assert_eq!(on_a_drive(r"C:\Tools\term.exe"), Some(r"C:\Tools\term.exe"));
        for refused in [
            r"\\?\UNC\host\share\term.exe",
            r"\\?\unc\host\share\term.exe",
            r"\\?\Volume{0b1c2d3e-0000-0000-0000-000000000000}\term.exe",
            r"\\?\GLOBALROOT\Device\HarddiskVolume2\term.exe",
            r"\\.\C:\term.exe",
            r"\\host\share\term.exe",
            r"\\?\C:",
            r"\\?\C:term.exe",
            r"\\?\\\?\C:\term.exe",
            r"UNC\host\share\term.exe",
            r"term.exe",
            "",
        ] {
            assert_eq!(on_a_drive(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_bare_name_finds_an_alias_metadata_cannot_follow() {
        // The alias is an entry `metadata` cannot follow; nothing at these paths exists on disk.
        let folders = [PathBuf::from(r"Q:\nowhere\System32"), PathBuf::from(r"Q:\nowhere\WindowsApps")];
        let alias = PathBuf::from(r"Q:\nowhere\WindowsApps\wt.exe");
        let only = |hit: PathBuf, e: Entry| move |p: &Path| if p == hit { e } else { Entry::Missing };
        assert_eq!(first_present(&folders, "wt", &only(alias.clone(), Entry::Alias)), Some(alias.clone()));
        let upper = PathBuf::from(r"Q:\nowhere\WindowsApps\WT.EXE");
        assert_eq!(first_present(&folders, "WT.EXE", &only(upper.clone(), Entry::Alias)), Some(upper));
        assert_eq!(first_present(&folders, "pwsh", &only(alias.clone(), Entry::Alias)), None);
        // `.exe` is tried before the name as typed, folder by folder.
        let both = |p: &Path| if p == Path::new(r"Q:\nowhere\System32\wt") || p == alias { Entry::File } else { Entry::Missing };
        assert_eq!(first_present(&folders, "wt", &both), Some(PathBuf::from(r"Q:\nowhere\System32\wt")));
        // The lookup's check is the preset's: a folder is no program, a missing file is not there.
        let dir = std::env::temp_dir();
        assert!(!present(&dir));
        assert!(!present(&dir.join("ft-no-such-program-4f1c.exe")));
        let exe = std::env::current_exe().unwrap();
        assert!(present(&exe));
    }

    #[test]
    fn what_cannot_be_a_program_is_skipped_and_the_lookup_goes_on() {
        let folders = [PathBuf::from(r"Q:\early"), PathBuf::from(r"Q:\late")];
        let early = PathBuf::from(r"Q:\early\term.exe");
        let late = PathBuf::from(r"Q:\late\term.exe");
        // A dangling entry, a folder or a link to one in an earlier place: the working program in the later one.
        for skipped in [Entry::Dangling, Entry::Folder, Entry::Missing] {
            let e = |p: &Path| if p == early { skipped } else if p == late { Entry::File } else { Entry::Missing };
            assert_eq!(first_present(&folders, "term", &e), Some(late.clone()), "{skipped:?}");
        }
        // A link to a folder named `x.exe`, alone: not found.
        let folder_link = |p: &Path| if p == Path::new(r"Q:\early\x.exe") { Entry::Folder } else { Entry::Missing };
        assert_eq!(first_present(&folders, "x", &folder_link), None);
        assert!(is_program(Entry::File) && is_program(Entry::Alias));
        // On disk: a folder named `x.exe` is a folder; links when this account may make them.
        let root = std::env::temp_dir().join(format!("ft-entry-{}", std::process::id()));
        let folder = root.join("x.exe");
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(entry(&folder), Entry::Folder);
        assert_eq!(entry(&root.join("none.exe")), Entry::Missing);
        assert_eq!(entry(&std::env::current_exe().unwrap()), Entry::File);
        if std::os::windows::fs::symlink_dir(&folder, root.join("link.exe")).is_ok() {
            assert_eq!(entry(&root.join("link.exe")), Entry::Folder);
        }
        if std::os::windows::fs::symlink_file(root.join("gone.exe"), root.join("dangling.exe")).is_ok() {
            assert_eq!(entry(&root.join("dangling.exe")), Entry::Dangling);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
