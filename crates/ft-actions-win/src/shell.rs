//! The real calls. Each runs on a thread with a COM apartment. The two that hand something to another program
//! (an address to the browser, a network path to Explorer) do not exist in a `desktop-tests` build.

use std::path::{Path, PathBuf};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FileAttributeTagInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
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
pub(crate) enum Entry {
    /// A file, directly or through links.
    File,
    /// An app execution alias: an entry that cannot be opened through (error 1920) whose reparse tag is
    /// [`IO_REPARSE_TAG_APPEXECLINK`].
    Alias,
    /// A folder, directly or through links.
    Folder,
    /// An entry that is there but cannot be followed: a dangling link, or a reparse point of any other kind.
    Unfollowable,
    Missing,
}

/// The reparse tag of an app execution alias. Spelled here: the binding's constant is in
/// `Win32::System::SystemServices`, a feature this crate does not enable.
pub(crate) const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000_001B;

/// The reparse tag of the entry at `p` itself, not followed: read from its attribute-and-tag information on a handle
/// opened for its attributes only. `None` when it is no reparse point or cannot be read.
fn reparse_tag(p: &Path) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    let file = attributes_only(p, FILE_FLAG_OPEN_REPARSE_POINT).ok()?;
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: a handle `file` owns for the call; the structure is the one this class fills and outlives the call.
    let read = unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileAttributeTagInfo,
            (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    (read.is_ok() && info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0).then_some(info.ReparseTag)
}

/// What a candidate is, from what following it gave (`Ok(is_file)` or the error), its own reparse tag and whether
/// the entry itself is there; the last two are read only when needed.
fn classify(followed: std::io::Result<bool>, tag: impl FnOnce() -> Option<u32>, there: impl FnOnce() -> bool) -> Entry {
    match followed {
        Ok(true) => Entry::File,
        Ok(false) => Entry::Folder,
        Err(e) if e.raw_os_error() == Some(1920) && tag() == Some(IO_REPARSE_TAG_APPEXECLINK) => Entry::Alias,
        Err(_) if there() => Entry::Unfollowable,
        Err(_) => Entry::Missing,
    }
}

/// The entry at `p` opened for its attributes only (a folder too), with `flags` added.
fn attributes_only(p: &Path, flags: FILE_FLAGS_AND_ATTRIBUTES) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | flags).0)
        .open(p)
}

/// Follows the entry by opening it, so an entry that cannot be opened through gives its error (1920). Not
/// `std::fs::metadata`: for such an entry that is no link it reports the entry's own attributes, an empty file.
fn follow(p: &Path) -> std::io::Result<bool> {
    attributes_only(p, FILE_FLAGS_AND_ATTRIBUTES(0))?.metadata().map(|m| m.is_file())
}

fn entry(p: &Path) -> Entry {
    classify(follow(p), || reparse_tag(p), || std::fs::symlink_metadata(p).is_ok())
}

/// Whether an entry can be a program: it leads to a file, or is an app execution alias. A dangling link, any other
/// reparse point that cannot be followed, a folder and a link to a folder are skipped, and the lookup goes on.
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
/// and its own name. Any other entry that cannot be followed with error 1920 (its reparse tag is not the alias's) is
/// refused, as is a file that resolves to anything but a drive path (a link to a share) and a resolved path that is
/// not a file (a folder, or a link to one), before anything is asked to start. The word was checked by
/// `refused_spelling` before.
pub(crate) fn identify(word: &str) -> Result<(PathBuf, String), Failure> {
    identify_on(word, &Disk::REAL)
}

/// The disk as identification reads it; tests give their own.
pub(crate) struct Disk<'a> {
    pub canonicalize: &'a dyn Fn(&Path) -> std::io::Result<PathBuf>,
    pub is_file: &'a dyn Fn(&Path) -> bool,
    pub tag: &'a dyn Fn(&Path) -> Option<u32>,
    pub entry: &'a dyn Fn(&Path) -> Entry,
}

impl Disk<'static> {
    const REAL: Disk<'static> = Disk {
        canonicalize: &|p| std::fs::canonicalize(p),
        is_file: &|p| std::fs::metadata(p).is_ok_and(|m| m.is_file()),
        tag: &reparse_tag,
        entry: &entry,
    };
}

/// [`identify`] on `disk`.
pub(crate) fn identify_on(word: &str, disk: &Disk) -> Result<(PathBuf, String), Failure> {
    let found = if word.contains(['\\', '/']) { Some(PathBuf::from(word)) } else { look_up(word, disk.entry) };
    let Some(path) = found else { return Err(Failure::NotInstalled) };
    let resolved = match (disk.canonicalize)(&path) {
        Ok(p) if (disk.is_file)(&p) => p,
        Ok(_) => return Err(Failure::CommandRefused),
        Err(e) if e.raw_os_error() == Some(1920) => {
            if (disk.tag)(&path) != Some(IO_REPARSE_TAG_APPEXECLINK) {
                return Err(Failure::CommandRefused);
            }
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return Err(Failure::NotInstalled) };
            (disk.canonicalize)(parent).map_err(|_| Failure::NotInstalled)?.join(name)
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
fn look_up(name: &str, entry: &dyn Fn(&Path) -> Entry) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_System, FOLDERID_Windows};
    let ours = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = [&FOLDERID_System, &FOLDERID_Windows].into_iter().filter_map(known_folder).map(PathBuf::from).collect();
    folders.extend(std::env::split_paths(&path).filter(|f| {
        let text = f.to_string_lossy();
        let local_absolute = text.len() > 2 && text.as_bytes()[1] == b':' && text[2..].starts_with(['\\', '/']);
        local_absolute && Some(f) != ours.as_ref()
    }));
    first_present(&folders, name, entry)
}

/// The first of `folders` holding a program `name`, with `.exe` tried first when it has none: what `entry` says of
/// each candidate is judged by [`is_program`].
fn first_present(folders: &[PathBuf], name: &str, entry: &dyn Fn(&Path) -> Entry) -> Option<PathBuf> {
    let names: Vec<String> =
        if name.to_ascii_lowercase().ends_with(".exe") { vec![name.to_owned()] } else { vec![format!("{name}.exe"), name.to_owned()] };
    folders.iter().flat_map(|f| names.iter().map(move |n| f.join(n))).find(|p| is_program(entry(p)))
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

/// The system's snipping tool, asked for a rectangle capture (REQ-336), unless policy switches it off. Only the
/// call's acceptance is known: the capture, and whether it reaches the clipboard, are the tool's. No `NOASYNC`: the
/// flag is not for addresses (SHELLEXECUTEINFOW).
#[cfg(not(feature = "desktop-tests"))]
pub(crate) fn snip() -> Outcome {
    use ft_actions_core::tools::{snip_failure, snip_policy_off};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    if snip_policy_off(policy(HKEY_CURRENT_USER), policy(HKEY_LOCAL_MACHINE)) {
        return Outcome::Failed(Failure::Disabled);
    }
    let address = w!("ms-screenclip://capture/image?rectangle&user-agent=FinalTools");
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: address,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string the structure points at is static.
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => Outcome::Done,
        Err(e) => {
            // A failure from the system's last error comes back as HRESULT_FROM_WIN32; the shell's own code is in
            // `hInstApp`, a value of 32 or less when the call failed.
            let hr = e.code().0 as u32;
            let last = (hr & 0xFFFF_0000 == 0x8007_0000).then_some(hr & 0xFFFF);
            let inst = sei.hInstApp.0 as usize;
            let inst = (inst <= 32).then_some(inst as u32);
            Outcome::Failed(snip_failure(last, inst))
        }
    }
}

/// `DisableSnippingTool` under one root's policy key, if it is there as a number.
#[cfg(not(feature = "desktop-tests"))]
fn policy(root: windows::Win32::System::Registry::HKEY) -> Option<u32> {
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_DWORD};

    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the buffer is a u32 and `size` says so; the strings are static.
    let r = unsafe {
        RegGetValueW(
            root,
            w!(r"SOFTWARE\Policies\Microsoft\TabletPC"),
            w!("DisableSnippingTool"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One line on stderr past the test harness's capture, so a passing run shows which case did not run.
    fn say_skipped(what: std::fmt::Arguments) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "skipped: {what}");
    }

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
    fn a_bare_name_finds_an_alias_that_cannot_be_opened_through() {
        // The alias is an entry that cannot be opened through; nothing at these paths exists on disk.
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
        // An entry that cannot be followed (a dangling link, a reparse point other than an alias), a folder or a link
        // to one in an earlier place: the working program in the later one.
        for skipped in [Entry::Unfollowable, Entry::Folder, Entry::Missing] {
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
        match std::os::windows::fs::symlink_dir(&folder, root.join("link.exe")) {
            Ok(()) => assert_eq!(entry(&root.join("link.exe")), Entry::Folder),
            Err(e) => say_skipped(format_args!("the on-disk link to a folder case (no link could be made: {e})")),
        }
        match std::os::windows::fs::symlink_file(root.join("gone.exe"), root.join("dangling.exe")) {
            Ok(()) => assert_eq!(entry(&root.join("dangling.exe")), Entry::Unfollowable),
            Err(e) => say_skipped(format_args!("the on-disk dangling link case (no link could be made: {e})")),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_an_app_execution_link_is_an_alias() {
        let cannot = || Err(std::io::Error::from_raw_os_error(1920));
        // Cannot be followed (1920) and tagged as an app execution link: an alias.
        assert_eq!(classify(cannot(), || Some(IO_REPARSE_TAG_APPEXECLINK), || true), Entry::Alias);
        // Any other reparse point that cannot be followed, whatever its tag, is no program.
        for tag in [Some(0xA000_000C), Some(0xA000_0003), Some(0x9000_101A), Some(0x8000_0017), None] {
            assert_eq!(classify(cannot(), || tag, || true), Entry::Unfollowable, "{tag:x?}");
        }
        // A dangling link: not found when followed, but there.
        assert_eq!(classify(Err(std::io::Error::from_raw_os_error(2)), || Some(0xA000_000C), || true), Entry::Unfollowable);
        assert_eq!(classify(Err(std::io::Error::from_raw_os_error(2)), || None, || false), Entry::Missing);
        assert_eq!(classify(Ok(true), || unreachable!(), || unreachable!()), Entry::File);
        assert_eq!(classify(Ok(false), || unreachable!(), || unreachable!()), Entry::Folder);
        assert!(!is_program(Entry::Unfollowable));
        // Such an entry in an earlier place is skipped by the lookup, which goes on to the program in the later one.
        let folders = [PathBuf::from(r"Q:\nowhere\first"), PathBuf::from(r"Q:\nowhere\second")];
        let later = PathBuf::from(r"Q:\nowhere\second\term.exe");
        let disk = |p: &Path| match p.parent().and_then(|f| f.file_name()).and_then(|f| f.to_str()) {
            Some("first") => classify(cannot(), || Some(0xA000_000C), || true),
            Some("second") => classify(Ok(true), || None, || true),
            _ => Entry::Missing,
        };
        assert_eq!(first_present(&folders, "term", &disk), Some(later));
    }

    #[test]
    fn the_real_windows_terminal_alias_is_an_alias() {
        // Reads only file metadata of the alias; starts nothing.
        let Some(local) = std::env::var_os("LOCALAPPDATA") else {
            say_skipped(format_args!("the real Windows Terminal alias case (LOCALAPPDATA is not set)"));
            return;
        };
        let alias = Path::new(&local).join(r"Microsoft\WindowsApps\wt.exe");
        if std::fs::symlink_metadata(&alias).is_err() {
            say_skipped(format_args!("the real Windows Terminal alias case (no wt.exe in the WindowsApps folder)"));
            return;
        }
        assert_eq!(reparse_tag(&alias), Some(IO_REPARSE_TAG_APPEXECLINK));
        assert_eq!(follow(&alias).map_err(|e| e.raw_os_error()), Err(Some(1920)), "cannot be opened through");
        assert_eq!(entry(&alias), Entry::Alias);
        assert!(present(&alias));
        // An ordinary file and a folder carry no reparse tag.
        assert_eq!(reparse_tag(&std::env::current_exe().unwrap()), None);
        assert_eq!(reparse_tag(&std::env::temp_dir()), None);
    }
}
