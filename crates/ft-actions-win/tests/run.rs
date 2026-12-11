//! Running an action against a fake system: what reaches the system, and what never does (REQ-317 to REQ-319,
//! REQ-324, SAFE-302, SAFE-304). The fake has its own home folder, variables and files; nothing here reads the
//! real profile, the environment or the disk, and nothing is opened.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ft_actions_core::content::{Attached, Context, FileRef, FrontWindow, ItemKind, Unread, WindowKind};
use ft_actions_core::offer::{offer, Offer};
use ft_actions_core::registry::ContentKind;
use ft_actions_core::settings::{decode, ActionSettings, TerminalSetting};
use ft_actions_core::terminal::Terminal;
use ft_actions_win::{is_test_helper, run, Action, Failure, Kind, Outcome, Start, System};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Kind(String),
    Address(String),
    Folder(String),
    Select(String),
    Explorer(String),
    Copy(String),
    Find(String),
    Identify(String),
    Start { exe: String, args: Vec<String>, dir: String, custom: bool },
}

#[derive(Default)]
struct Fake {
    home: Option<String>,
    vars: HashMap<String, String>,
    kinds: HashMap<String, Kind>,
    calls: Mutex<Vec<Call>>,
    /// What every call that opens something answers.
    answer: Option<Outcome>,
    /// Preset program files and where they are found.
    found: HashMap<String, String>,
    /// Program words and the file each identifies, with its name.
    identified: HashMap<String, (String, String)>,
    /// What each start answers in turn; `Done` once they run out.
    starts: Mutex<Vec<Outcome>>,
    /// `go_ahead` says no.
    stopped: bool,
    /// `wt_dot` is false.
    no_dot: bool,
}

impl Fake {
    fn new() -> Fake {
        Fake { home: Some(r"C:\Users\someone".into()), ..Fake::default() }
    }

    fn var(mut self, name: &str, value: &str) -> Fake {
        self.vars.insert(name.into(), value.into());
        self
    }

    fn folder(mut self, path: &str) -> Fake {
        self.kinds.insert(path.into(), Kind::Folder);
        self
    }

    fn file(mut self, path: &str) -> Fake {
        self.kinds.insert(path.into(), Kind::File);
        self
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, c: Call) -> Outcome {
        self.calls.lock().unwrap().push(c);
        self.answer.unwrap_or(Outcome::Done)
    }

    fn found(mut self, file: &str, at: &str) -> Fake {
        self.found.insert(file.into(), at.into());
        self
    }

    fn identifies(mut self, word: &str, path: &str) -> Fake {
        let name = path.rsplit('\\').next().unwrap().to_owned();
        self.identified.insert(word.into(), (path.into(), name));
        self
    }

    /// Only the start requests, in order.
    fn starts(&self) -> Vec<Call> {
        self.calls().into_iter().filter(|c| matches!(c, Call::Start { .. })).collect()
    }
}

fn text(p: &Path) -> String {
    p.to_str().expect("a path from a str").to_owned()
}

impl System for Fake {
    fn home(&self) -> Option<String> {
        self.home.clone()
    }
    fn variable(&self, name: &str) -> Option<String> {
        self.vars.get(name).cloned()
    }
    fn kind(&self, path: &Path) -> Option<Kind> {
        self.calls.lock().unwrap().push(Call::Kind(text(path)));
        self.kinds.get(&text(path)).copied()
    }
    fn open_address(&self, address: &str) -> Outcome {
        self.record(Call::Address(address.into()))
    }
    fn open_folder(&self, folder: &Path) -> Outcome {
        self.record(Call::Folder(text(folder)))
    }
    fn select_in_folder(&self, file: &Path) -> Outcome {
        self.record(Call::Select(text(file)))
    }
    fn select_in_explorer(&self, path: &Path) -> Outcome {
        self.record(Call::Explorer(text(path)))
    }
    fn copy_text(&self, t: &str) -> Outcome {
        self.record(Call::Copy(t.into()))
    }
    fn find(&self, file: &str) -> Option<PathBuf> {
        self.calls.lock().unwrap().push(Call::Find(file.into()));
        self.found.get(file).map(PathBuf::from)
    }
    fn identify(&self, word: &str) -> Result<(PathBuf, String), Failure> {
        self.calls.lock().unwrap().push(Call::Identify(word.into()));
        self.identified.get(word).map(|(p, n)| (PathBuf::from(p), n.clone())).ok_or(Failure::NotInstalled)
    }
    fn start(&self, s: &Start) -> Outcome {
        let call = Call::Start { exe: text(&s.exe), args: s.launch.args.clone(), dir: s.launch.dir.clone(), custom: s.custom };
        self.calls.lock().unwrap().push(call);
        let mut answers = self.starts.lock().unwrap();
        if answers.is_empty() {
            Outcome::Done
        } else {
            answers.remove(0)
        }
    }
    fn go_ahead(&self) -> bool {
        !self.stopped
    }
    fn wt_dot(&self) -> bool {
        !self.no_dot
    }
}

/// The content action of this kind offered for typed text.
fn offered(typed: &str, kind: ContentKind) -> Action {
    let Offer::Query { after, .. } = offer(&Context { attached: None, typed, window: None }, &ActionSettings::default()) else {
        panic!("{typed:?} is a query");
    };
    let found = after.into_iter().find(|c| c.kind() == kind).unwrap_or_else(|| panic!("{typed:?} offers no {kind:?}"));
    Action::Content(found)
}

fn go(typed: &str) -> Action {
    offered(typed, ContentKind::GoToPath)
}

#[test]
fn go_to_path_opens_a_folder() {
    let fake = Fake::new().folder(r"D:\资料");
    assert_eq!(run(&go(r"D:\资料"), &fake), Outcome::Done);
    assert_eq!(fake.calls(), [Call::Kind(r"D:\资料".into()), Call::Folder(r"D:\资料".into())]);
}

#[test]
fn go_to_path_selects_a_file() {
    let fake = Fake::new().file(r"D:\资料\周报.txt");
    assert_eq!(run(&go(r"D:\资料\周报.txt"), &fake), Outcome::Done);
    assert_eq!(fake.calls(), [Call::Kind(r"D:\资料\周报.txt".into()), Call::Select(r"D:\资料\周报.txt".into())]);
}

#[test]
fn a_missing_path_fails_without_opening_anything() {
    let fake = Fake::new();
    assert_eq!(run(&go(r"Z:\不存在"), &fake), Outcome::Failed(Failure::Missing));
    assert_eq!(fake.calls(), [Call::Kind(r"Z:\不存在".into())]);
}

/// Amendment 1: `/`, `.`, `..` and doubled separators are resolved by text before the system sees the path, so a
/// `/` form behaves as its `\` form does (REQ-318, REQ-319).
#[test]
fn every_spelling_of_a_path_reaches_the_system_as_one_normal_form() {
    let file = r"D:\资料\周报.txt";
    for typed in [
        r"D:\资料\周报.txt",
        "D:/资料/周报.txt",
        r"D:\资料/周报.txt",
        r"D:\资料\.\周报.txt",
        r"D:\其他\..\资料\周报.txt",
        r"D:\\资料\\周报.txt",
        r"D:\资料\周报.txt\",
        r"D:\..\资料\周报.txt",
        "%ROOT%/资料/周报.txt",
        r"%ROOT_SLASH%\资料\周报.txt",
    ] {
        let fake = Fake::new().var("ROOT", "D:").var("ROOT_SLASH", r"D:\").file(file);
        assert_eq!(run(&go(typed), &fake), Outcome::Done, "{typed}");
        assert_eq!(fake.calls(), [Call::Kind(file.into()), Call::Select(file.into())], "{typed}");
    }
}

/// Amendment 5: `~` is the system's home folder, never the real profile.
#[test]
fn home_forms_expand_from_the_systems_home() {
    for typed in [r"~\x", "~/x", r"~\.\x\"] {
        let fake = Fake::new().folder(r"C:\Users\someone\x");
        assert_eq!(run(&go(typed), &fake), Outcome::Done, "{typed}");
        assert_eq!(fake.calls(), [Call::Kind(r"C:\Users\someone\x".into()), Call::Folder(r"C:\Users\someone\x".into())], "{typed}");
    }
    let fake = Fake::new().folder(r"C:\Users\someone");
    assert_eq!(run(&go("~"), &fake), Outcome::Done);
    assert_eq!(fake.calls(), [Call::Kind(r"C:\Users\someone".into()), Call::Folder(r"C:\Users\someone".into())]);
    let homeless = Fake { home: None, ..Fake::new() };
    assert_eq!(run(&go(r"~\x"), &homeless), Outcome::Failed(Failure::Missing));
    assert_eq!(homeless.calls(), []);
}

/// Amendment 2: what a variable expands to must be absolute. A bare drive is its root; anything that would
/// resolve against the working directory fails before anything touches the disk.
#[test]
fn a_variable_that_is_not_an_absolute_path_fails_before_the_disk() {
    let vars = |f: Fake| f.var("SystemDrive", "C:").var("HOMEDRIVE", "C:").var("OS", "Windows_NT").var("ROOTED", r"\Windows");
    for typed in ["%SystemDrive%", "%HOMEDRIVE%", r"%SystemDrive%\"] {
        let fake = vars(Fake::new()).folder(r"C:\");
        assert_eq!(run(&go(typed), &fake), Outcome::Done, "{typed}");
        assert_eq!(fake.calls(), [Call::Kind(r"C:\".into()), Call::Folder(r"C:\".into())], "{typed}");
    }
    for typed in ["%SystemDrive%src", "%SystemDrive%Cargo.toml", r"%OS%\..", "%OS%", r"%ROOTED%\System32", "%UNSET%"] {
        let fake = vars(Fake::new());
        assert_eq!(run(&go(typed), &fake), Outcome::Failed(Failure::Missing), "{typed}");
        assert_eq!(fake.calls(), [], "{typed}: nothing reaches the system");
    }
}

/// Amendment 3 (SAFE-304): a network path, however it was written, is never read by this process: it goes to
/// Explorer to select, and the kind is never asked.
#[test]
fn a_network_path_goes_to_explorer_and_is_never_read() {
    for (typed, handed) in [
        (r"\\host\share", r"\\host\share"),
        (r"\\host\share\a\..\b\.\c\", r"\\host\share\b\c"),
        (r"\\host\share\..\..", r"\\host\share"),
        (r"\\attacker.example@SSL@443\DavWWWRoot\x", r"\\attacker.example@SSL@443\DavWWWRoot\x"),
        (r"%LOGONSERVER%\netlogon", r"\\DC01\netlogon"),
        ("%SLASHED%/x", r"\\host\share\x"),
    ] {
        let fake = Fake::new().var("LOGONSERVER", r"\\DC01").var("SLASHED", "//host/share").folder(handed);
        assert_eq!(run(&go(typed), &fake), Outcome::Done, "{typed}");
        assert_eq!(fake.calls(), [Call::Explorer(handed.into())], "{typed}");
    }
}

/// A network path with no share, or with a character no path holds, cannot exist and is not handed on: a quote
/// could end Explorer's argument early (SAFE-302).
#[test]
fn a_network_path_that_cannot_exist_is_not_handed_on() {
    for typed in [r#"\\host\share\a" /root,C:\Windows"#, "%NOSHARE%", r"%DOTS%\x"] {
        let fake = Fake::new().var("NOSHARE", r"\\host").var("DOTS", r"\\..\..");
        assert_eq!(run(&go(typed), &fake), Outcome::Failed(Failure::Missing), "{typed}");
        assert_eq!(fake.calls(), [], "{typed}");
    }
}

#[test]
fn open_url_and_web_search_hand_over_their_address() {
    let fake = Fake::new();
    assert_eq!(run(&offered("github.com/rust-lang", ContentKind::OpenUrl), &fake), Outcome::Done);
    assert_eq!(run(&offered("a&b #1 中文", ContentKind::WebSearch), &fake), Outcome::Done);
    assert_eq!(
        fake.calls(),
        [
            Call::Address("https://github.com/rust-lang".into()),
            Call::Address("https://www.bing.com/search?q=a%26b%20%231%20%E4%B8%AD%E6%96%87".into()),
        ]
    );
}

#[test]
fn what_the_system_answers_is_the_outcome() {
    let refused = Fake { answer: Some(Outcome::Failed(Failure::Refused)), ..Fake::new().folder(r"D:\资料") };
    assert_eq!(run(&offered("github.com", ContentKind::OpenUrl), &refused), Outcome::Failed(Failure::Refused));
    assert_eq!(run(&go(r"D:\资料"), &refused), Outcome::Failed(Failure::Refused));
}

/// A system that answers power calls and keeps what it was asked; every other call fails the test.
#[derive(Default)]
struct PowerFake {
    asked: Mutex<Vec<ft_actions_win::Power>>,
}

impl System for PowerFake {
    fn home(&self) -> Option<String> {
        panic!("a power action reads no home folder")
    }
    fn variable(&self, _: &str) -> Option<String> {
        panic!("a power action reads no variable")
    }
    fn kind(&self, _: &Path) -> Option<Kind> {
        panic!("a power action reads no disk")
    }
    fn open_address(&self, _: &str) -> Outcome {
        panic!("a power action opens no address")
    }
    fn open_folder(&self, _: &Path) -> Outcome {
        panic!("a power action opens no folder")
    }
    fn select_in_folder(&self, _: &Path) -> Outcome {
        panic!("a power action selects no file")
    }
    fn select_in_explorer(&self, _: &Path) -> Outcome {
        panic!("a power action hands nothing to Explorer")
    }
    fn power(&self, p: ft_actions_win::Power) -> Outcome {
        self.asked.lock().unwrap().push(p);
        Outcome::Done
    }
}

/// REQ-312 to REQ-314: each of the five reaches `System::power` with its own call, and nothing else.
#[test]
fn a_power_action_reaches_only_system_power() {
    use ft_actions_core::registry::Named;
    use ft_actions_win::Power;
    let fake = PowerFake::default();
    for n in [Named::Lock, Named::Sleep, Named::SignOut, Named::Restart, Named::ShutDown] {
        assert_eq!(run(&Action::Named(n), &fake), Outcome::Done, "{n:?}");
    }
    assert_eq!(*fake.asked.lock().unwrap(), [Power::Lock, Power::Sleep, Power::SignOut, Power::Restart, Power::ShutDown]);
}

/// A system that does not provide power calls refuses them: the default is inert. In a build without the test
/// switches the same holds for the real `Shell`, which does not provide them either; only the program's own binary
/// does.
#[test]
fn a_system_without_power_is_inert() {
    use ft_actions_core::registry::Named;
    let fake = Fake::new();
    for n in [Named::Lock, Named::Sleep, Named::SignOut, Named::Restart, Named::ShutDown] {
        assert_eq!(run(&Action::Named(n), &fake), Outcome::Failed(Failure::Refused), "{n:?}");
    }
    assert_eq!(fake.calls(), []);
    #[cfg(not(feature = "desktop-tests"))]
    assert_eq!(run(&Action::Named(Named::ShutDown), &ft_actions_win::Shell), Outcome::Failed(Failure::Refused));
}

/// Clear usage history is the session's own, and window info, clipboard history and the colour picker are the
/// launcher's windows: none reaches the system.
#[test]
fn the_other_named_actions_never_reach_the_system() {
    use ft_actions_core::registry::Named;
    let fake = PowerFake::default();
    for n in [Named::ClearUsageHistory, Named::WindowInfo, Named::ClipboardHistory, Named::ColorPicker] {
        assert_eq!(run(&Action::Named(n), &fake), Outcome::Failed(Failure::Refused), "{n:?}");
    }
    assert!(fake.asked.lock().unwrap().is_empty());
}

/// A system that answers only the snipping call and counts it; every other call fails the test.
#[derive(Default)]
struct SnipFake {
    snips: Mutex<usize>,
    answer: Option<Failure>,
}

impl System for SnipFake {
    fn home(&self) -> Option<String> {
        panic!("a screenshot reads no home folder")
    }
    fn variable(&self, _: &str) -> Option<String> {
        panic!("a screenshot reads no variable")
    }
    fn kind(&self, _: &Path) -> Option<Kind> {
        panic!("a screenshot reads no disk")
    }
    fn open_address(&self, _: &str) -> Outcome {
        panic!("a screenshot opens no address")
    }
    fn open_folder(&self, _: &Path) -> Outcome {
        panic!("a screenshot opens no folder")
    }
    fn select_in_folder(&self, _: &Path) -> Outcome {
        panic!("a screenshot selects no file")
    }
    fn select_in_explorer(&self, _: &Path) -> Outcome {
        panic!("a screenshot hands nothing to Explorer")
    }
    fn power(&self, _: ft_actions_win::Power) -> Outcome {
        panic!("a screenshot makes no power call")
    }
    fn snip(&self) -> Outcome {
        *self.snips.lock().unwrap() += 1;
        self.answer.map_or(Outcome::Done, Outcome::Failed)
    }
}

/// REQ-336: screenshot reaches `System::snip` once and nothing else, and what the system answers is the outcome.
#[test]
fn screenshot_reaches_only_snip() {
    use ft_actions_core::registry::Named;
    let fake = SnipFake::default();
    assert_eq!(run(&Action::Named(Named::Screenshot), &fake), Outcome::Done);
    assert_eq!(*fake.snips.lock().unwrap(), 1);
    for f in [Failure::NotInstalled, Failure::Disabled, Failure::Refused] {
        let fake = SnipFake { answer: Some(f), ..SnipFake::default() };
        assert_eq!(run(&Action::Named(Named::Screenshot), &fake), Outcome::Failed(f));
        assert_eq!(*fake.snips.lock().unwrap(), 1);
    }
}

/// A system that does not provide the snipping call refuses a screenshot and is asked nothing else. No test calls
/// the real `Shell` here: that would start the snipping tool.
#[test]
fn screenshot_is_refused_by_a_system_without_it() {
    use ft_actions_core::registry::Named;
    let fake = Fake::new();
    assert_eq!(run(&Action::Named(Named::Screenshot), &fake), Outcome::Failed(Failure::Refused));
    assert_eq!(fake.calls(), []);
}

/// A file action offered for what is attached or for the window in front, with this terminal setting.
fn file_action(attached: Option<Attached>, window: Option<FrontWindow>, kind: ContentKind, terminal: Terminal, custom: &str) -> Action {
    let settings = ActionSettings { terminal: TerminalSetting::new(terminal, custom).expect("a setting the settings keep"), ..Default::default() };
    let list = match offer(&Context { attached: attached.as_ref(), typed: "", window: window.as_ref() }, &settings) {
        Offer::Attached(list) | Offer::Idle(list) => list,
        other => panic!("{other:?}"),
    };
    Action::Content(list.into_iter().find(|c| c.kind() == kind).unwrap_or_else(|| panic!("no {kind:?}")))
}

fn items(paths: &[&str], kind: ItemKind) -> Option<Attached> {
    Some(Attached::Files(paths.iter().map(|p| FileRef { path: (*p).into(), kind }).collect()))
}

/// Open in terminal on one attached item whose kind is read when it runs.
fn terminal_on(path: &str, terminal: Terminal, custom: &str) -> Action {
    file_action(items(&[path], ItemKind::Unknown), None, ContentKind::OpenInTerminal, terminal, custom)
}

/// Open in terminal on one attached folder.
fn terminal_in(folder: &str, terminal: Terminal, custom: &str) -> Action {
    file_action(items(&[folder], ItemKind::Folder), None, ContentKind::OpenInTerminal, terminal, custom)
}

fn explorer(folder: Result<String, Unread>) -> Option<FrontWindow> {
    Some(FrontWindow { program: "explorer.exe".into(), kind: WindowKind::FileManager { folder } })
}

fn start(exe: &str, args: &[&str], dir: &str, custom: bool) -> Call {
    Call::Start { exe: exe.into(), args: args.iter().map(|a| (*a).to_owned()).collect(), dir: dir.into(), custom }
}

const CMD: &str = r"C:\Windows\System32\cmd.exe";
const WT: &str = r"C:\Users\someone\AppData\Local\Microsoft\WindowsApps\wt.exe";
const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";

/// REQ-331, K-18: the paths, one per line, or the window's folder, are handed over as they are.
#[test]
fn copy_path_hands_the_text_over() {
    let fake = Fake::new();
    let two = file_action(items(&[r"D:\a.txt", r"E:\工程 A&B"], ItemKind::Unknown), None, ContentKind::CopyPath, Terminal::SystemDefault, "");
    assert_eq!(run(&two, &fake), Outcome::Done);
    let window = file_action(None, explorer(Ok(r"D:\资料".into())), ContentKind::CopyPath, Terminal::SystemDefault, "");
    assert_eq!(run(&window, &fake), Outcome::Done);
    assert_eq!(fake.calls(), [Call::Copy("D:\\a.txt\r\nE:\\工程 A&B".into()), Call::Copy(r"D:\资料".into())]);
}

/// REQ-331, REQ-307: a window that gave no folder fails each action with its reason and touches nothing.
#[test]
fn window_row_without_folder_fails_each_way() {
    for (unread, failure) in [
        (Unread::NoPath, Failure::NoFolder),
        (Unread::SeveralTabs, Failure::SeveralTabs),
        (Unread::NoAnswer, Failure::NoAnswer),
        (Unread::Gone, Failure::Gone),
    ] {
        for kind in [ContentKind::CopyPath, ContentKind::OpenInTerminal] {
            let fake = Fake::new().found("cmd.exe", CMD);
            let action = file_action(None, explorer(Err(unread)), kind, Terminal::CommandPrompt, "");
            assert_eq!(run(&action, &fake), Outcome::Failed(failure), "{unread:?} {kind:?}");
            assert_eq!(fake.calls(), [], "{unread:?} {kind:?}");
        }
    }
}

/// REQ-332: an attached file's terminal starts in the folder that holds it; a folder starts in itself.
#[test]
fn terminal_on_a_file_starts_in_its_parent() {
    let fake = Fake::new().file(r"D:\资料\周报.txt").found("cmd.exe", CMD);
    assert_eq!(run(&terminal_on(r"D:\资料\周报.txt", Terminal::CommandPrompt, ""), &fake), Outcome::Done);
    let file = r"D:\资料\周报.txt";
    assert_eq!(fake.calls(), [Call::Kind(file.into()), Call::Find("cmd.exe".into()), start(CMD, &[], r"D:\资料", false)]);
    let fake = Fake::new().folder(r"D:\工程 A&B").found("cmd.exe", CMD);
    assert_eq!(run(&terminal_on(r"D:\工程 A&B", Terminal::CommandPrompt, ""), &fake), Outcome::Done);
    assert_eq!(fake.starts(), [start(CMD, &[], r"D:\工程 A&B", false)]);
}

#[test]
fn missing_item_fails_missing() {
    let fake = Fake::new().found("cmd.exe", CMD);
    assert_eq!(run(&terminal_on(r"D:\不存在", Terminal::CommandPrompt, ""), &fake), Outcome::Failed(Failure::Missing));
    assert_eq!(fake.calls(), [Call::Kind(r"D:\不存在".into())]);
}

/// REQ-332: each preset's programs are looked for in order, and the first found is started.
#[test]
fn presets_are_looked_for_in_order() {
    let fake = Fake::new().found("powershell.exe", POWERSHELL).found("cmd.exe", CMD);
    assert_eq!(run(&terminal_in(r"D:\x", Terminal::SystemDefault, ""), &fake), Outcome::Done);
    let finds = |f: &Fake| f.calls().into_iter().filter(|c| matches!(c, Call::Find(_))).collect::<Vec<_>>();
    assert_eq!(finds(&fake), [Call::Find("wt.exe".into()), Call::Find("pwsh.exe".into()), Call::Find("powershell.exe".into())]);
    assert_eq!(fake.starts(), [start(POWERSHELL, &[], r"D:\x", false)]);

    let fake = Fake::new().found("pwsh.exe", PWSH).found("powershell.exe", POWERSHELL);
    assert_eq!(run(&terminal_in(r"D:\x", Terminal::PowerShell, ""), &fake), Outcome::Done);
    assert_eq!(fake.starts(), [start(PWSH, &[], r"D:\x", false)]);

    let fake = Fake::new().found("wt.exe", WT);
    assert_eq!(run(&terminal_in(r"D:\a;b", Terminal::WindowsTerminal, ""), &fake), Outcome::Done);
    assert_eq!(fake.starts(), [start(WT, &["-d", "."], r"D:\a;b", false)]);
}

#[test]
fn system_default_falls_through_a_failed_start() {
    let fake = Fake { starts: Mutex::new(vec![Outcome::Failed(Failure::Refused)]), ..Fake::new().found("wt.exe", WT).found("pwsh.exe", PWSH) };
    assert_eq!(run(&terminal_in(r"D:\x", Terminal::SystemDefault, ""), &fake), Outcome::Done);
    assert_eq!(fake.starts(), [start(WT, &["-d", "."], r"D:\x", false), start(PWSH, &[], r"D:\x", false)]);
    let fake = Fake { starts: Mutex::new(vec![Outcome::Failed(Failure::Refused)]), ..Fake::new().found("wt.exe", WT) };
    assert_eq!(run(&terminal_in(r"D:\x", Terminal::WindowsTerminal, ""), &fake), Outcome::Failed(Failure::Refused));
}

#[test]
fn nothing_found_is_not_installed() {
    for terminal in [Terminal::SystemDefault, Terminal::WindowsTerminal, Terminal::PowerShell, Terminal::CommandPrompt] {
        let fake = Fake::new();
        assert_eq!(run(&terminal_in(r"D:\x", terminal, ""), &fake), Outcome::Failed(Failure::NotInstalled), "{terminal:?}");
        assert_eq!(fake.starts(), [], "{terminal:?}");
    }
}

/// Operator items 9 and 10: a network folder is refused before anything touches it, so Command Prompt, which cannot
/// start there, never does; no kind is asked and no program looked for.
#[test]
fn cmd_never_in_a_unc_folder() {
    let unc = r"\\host\share\x";
    for action in [
        terminal_in(unc, Terminal::CommandPrompt, ""),
        terminal_in(unc, Terminal::SystemDefault, ""),
        terminal_on(unc, Terminal::CommandPrompt, ""),
        file_action(None, explorer(Ok(unc.into())), ContentKind::OpenInTerminal, Terminal::CommandPrompt, ""),
    ] {
        let fake = Fake::new().found("cmd.exe", CMD).found("wt.exe", WT).folder(unc);
        assert_eq!(run(&action, &fake), Outcome::Failed(Failure::Unsupported));
        assert_eq!(fake.calls(), []);
    }
}

/// Probe R1: 258 UTF-16 units start, 259 do not.
#[test]
fn long_folder_is_too_long() {
    let longest = format!(r"D:\{}", "x".repeat(255));
    assert_eq!(longest.encode_utf16().count(), 258);
    let fake = Fake::new().found("cmd.exe", CMD);
    assert_eq!(run(&terminal_in(&longest, Terminal::CommandPrompt, ""), &fake), Outcome::Done);
    let fake = Fake::new().found("cmd.exe", CMD);
    let longer = format!("{longest}y");
    assert_eq!(run(&terminal_in(&longer, Terminal::CommandPrompt, ""), &fake), Outcome::Failed(Failure::TooLong));
    assert_eq!(fake.calls(), []);
}

/// Once the run's time is over or the launcher was summoned again, nothing is written and nothing started.
#[test]
fn no_start_and_no_write_once_go_ahead_is_false() {
    let fake = Fake { stopped: true, ..Fake::new().found("cmd.exe", CMD).identifies("term.exe", r"C:\Tools\term.exe") };
    let copy = file_action(items(&[r"D:\x"], ItemKind::Unknown), None, ContentKind::CopyPath, Terminal::SystemDefault, "");
    assert_eq!(run(&copy, &fake), Outcome::Failed(Failure::TooLate));
    assert_eq!(run(&terminal_in(r"D:\x", Terminal::CommandPrompt, ""), &fake), Outcome::Failed(Failure::TooLate));
    assert_eq!(run(&terminal_in(r"D:\x", Terminal::Custom, "term.exe --cwd {path}"), &fake), Outcome::Failed(Failure::TooLate));
    assert!(fake.calls().iter().all(|c| !matches!(c, Call::Copy(_) | Call::Start { .. })), "{:?}", fake.calls());
}

/// The start says whether it came from a preset or from the custom command, and the custom one starts the file
/// its word identified, with the line planned for it.
#[test]
fn start_says_preset_or_custom() {
    let fake = Fake::new().found("cmd.exe", CMD).identifies("term.exe", r"C:\Tools\term.exe");
    assert_eq!(run(&terminal_in(r"D:\a & calc", Terminal::CommandPrompt, ""), &fake), Outcome::Done);
    assert_eq!(run(&terminal_in(r"D:\a & calc", Terminal::Custom, "term.exe --cwd {path}"), &fake), Outcome::Done);
    assert_eq!(
        fake.starts(),
        [start(CMD, &[], r"D:\a & calc", false), start(r"C:\Tools\term.exe", &["--cwd", r"D:\a & calc"], r"D:\a & calc", true)]
    );
}

/// REQ-333, SAFE-302: every refusal of a custom line, and a folder Windows Terminal cannot be handed, starts nothing
/// and says why.
#[test]
fn every_refusal_starts_nothing() {
    let setup = || {
        Fake::new()
            .var("TOOLS", r"C:\Tools")
            .identifies("term.exe", r"C:\Tools\term.exe")
            .identifies("go", r"C:\Tools\go.bat")
            .identifies("c.exe", CMD)
            .identifies("wt.exe", WT)
            .identifies(r"C:\Tools\term.exe", r"C:\Tools\term.exe")
            .found("wt.exe", WT)
            .found("pwsh.exe", PWSH)
    };
    let refused = Outcome::Failed(Failure::CommandRefused);
    let cases: [(&str, &str, bool, Outcome); 12] = [
        ("cmd.exe. /k {path}", r"D:\x", true, refused),
        ("C:x.exe --cwd {path}", r"D:\x", true, refused),
        ("term.exe --x a\0b {path}", r"D:\x", true, refused),
        ("go --cwd {path}", r"D:\x", true, refused),
        ("%NOPE%\\t.exe --cwd {path}", r"D:\x", true, refused),
        ("c.exe /k {path}", r"D:\x", true, refused),
        ("wt.exe nt x{path}", r"D:\x", true, refused),
        ("wt.exe -d={path}", r"D:\x", true, refused),
        ("wt.exe -d {path} pwsh", r"D:\x", false, refused),
        ("wt.exe -d {path}", r"D:\a;b", false, Outcome::Failed(Failure::Semicolon)),
        ("missing.exe --cwd {path}", r"D:\x", true, Outcome::Failed(Failure::NotInstalled)),
        ("%TOOLS%\\term.exe --cwd {path}", r"D:\x", true, Outcome::Done),
    ];
    for (line, dir, dot, outcome) in cases {
        let fake = Fake { no_dot: !dot, ..setup() };
        assert_eq!(run(&terminal_in(dir, Terminal::Custom, line), &fake), outcome, "{line:?}");
        let started = if outcome == Outcome::Done { 1 } else { 0 };
        assert_eq!(fake.starts().len(), started, "{line:?}");
    }
    let fake = Fake { no_dot: true, ..setup() };
    assert_eq!(run(&terminal_in(r"D:\a;b", Terminal::WindowsTerminal, ""), &fake), Outcome::Failed(Failure::Semicolon));
    assert_eq!(fake.calls(), []);
    let fake = Fake { no_dot: true, ..setup() };
    assert_eq!(run(&terminal_in(r"D:\a;b", Terminal::SystemDefault, ""), &fake), Outcome::Done);
    assert_eq!(fake.starts(), [start(PWSH, &[], r"D:\a;b", false)]);
}

/// A system every call to which fails the test.
struct NoCall;

impl System for NoCall {
    fn home(&self) -> Option<String> {
        panic!("home was asked")
    }
    fn variable(&self, _: &str) -> Option<String> {
        panic!("a variable was asked")
    }
    fn kind(&self, _: &Path) -> Option<Kind> {
        panic!("a kind was read")
    }
    fn open_address(&self, _: &str) -> Outcome {
        panic!("an address was opened")
    }
    fn open_folder(&self, _: &Path) -> Outcome {
        panic!("a folder was opened")
    }
    fn select_in_folder(&self, _: &Path) -> Outcome {
        panic!("a file was selected")
    }
    fn select_in_explorer(&self, _: &Path) -> Outcome {
        panic!("Explorer was handed a path")
    }
    fn power(&self, _: ft_actions_win::Power) -> Outcome {
        panic!("a power call was made")
    }
    fn copy_text(&self, _: &str) -> Outcome {
        panic!("text was copied")
    }
    fn find(&self, _: &str) -> Option<PathBuf> {
        panic!("a preset was looked for")
    }
    fn identify(&self, _: &str) -> Result<(PathBuf, String), Failure> {
        panic!("a program was identified")
    }
    fn start(&self, _: &Start) -> Outcome {
        panic!("a terminal was started")
    }
    fn go_ahead(&self) -> bool {
        panic!("the deadline was asked")
    }
    fn wt_dot(&self) -> bool {
        panic!("the Windows Terminal switch was asked")
    }
}

/// REQ-333, SAFE-302 and the operator's decision 3: the settings file keeps a custom command the check refuses, so
/// the check when it runs is the one that stops it. It comes first, before the target is resolved: whatever the
/// target (a folder, an item whose kind is read only when it runs, one that is gone, a network folder, the File
/// Explorer window in front, one that gave no folder), the refusal is `CommandRefused` and no call reaches the
/// system. The last line names a program that is no shell and hands the folder to `cmd` after it.
#[test]
fn req_333_a_kept_command_the_check_refuses_is_refused_when_it_runs() {
    let targets = [
        (items(&[r"D:\a & calc"], ItemKind::Folder), None),
        (items(&[r"D:\a & calc"], ItemKind::Unknown), None),
        (items(&[r"D:\gone\a.txt"], ItemKind::Unknown), None),
        (items(&[r"\\host\share\x"], ItemKind::Unknown), None),
        (None, explorer(Ok(r"D:\a & calc".into()))),
        (None, explorer(Err(Unread::NoPath))),
    ];
    for (json, line) in [
        (r#""""#, ""),
        (r#""term.exe""#, "term.exe"),
        (r#""term.exe\n{path}""#, "term.exe\n{path}"),
        (r#""{path}\\t.exe""#, r"{path}\t.exe"),
        (r#""cmd /k cd {path}""#, "cmd /k cd {path}"),
        (r#""C:\\Tools\\tool.exe cmd /c {path}""#, r"C:\Tools\tool.exe cmd /c {path}"),
    ] {
        let text = format!(r#"{{ "v": 1, "data": {{ "terminal": "custom", "custom_command": {json} }} }}"#);
        let settings = decode(&text).unwrap_or_else(|e| panic!("{line:?}: {e:?}"));
        assert_eq!(settings.terminal.custom_command(), line, "kept as written");
        for (n, (attached, window)) in targets.iter().enumerate() {
            let list = match offer(&Context { attached: attached.as_ref(), typed: "", window: window.as_ref() }, &settings) {
                Offer::Attached(list) | Offer::Idle(list) => list,
                other => panic!("{other:?}"),
            };
            let action = Action::Content(list.into_iter().find(|c| c.kind() == ContentKind::OpenInTerminal).expect("open in terminal"));
            assert_eq!(run(&action, &NoCall), Outcome::Failed(Failure::CommandRefused), "{line:?}, target {n}");
        }
    }
}

/// A desktop-tests build starts a terminal only when its file is exactly one of the test's helpers.
#[test]
fn is_test_helper_needs_an_exact_handed_path() {
    let dir = std::env::temp_dir().join(format!("ft-actions-win-helper-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let helper = dir.join("helper.exe");
    let other = dir.join("other.exe");
    let longer = dir.join("helper.exe2");
    for f in [&helper, &other, &longer] {
        std::fs::write(f, b"").unwrap();
    }
    let helpers = [helper.clone()];
    assert!(is_test_helper(&helper, &helpers), "the handed path");
    assert!(is_test_helper(&dir.join(".").join("helper.exe"), &helpers), "the same file spelled otherwise");
    assert!(!is_test_helper(&other, &helpers), "same folder, other file");
    assert!(!is_test_helper(&longer, &helpers), "a path the helper's starts");
    assert!(!is_test_helper(&helper, std::slice::from_ref(&dir)), "its folder");
    assert!(!is_test_helper(&dir.join("absent.exe"), &[dir.join("absent.exe")]), "a file that does not exist");
    std::fs::remove_dir_all(&dir).unwrap();
}
