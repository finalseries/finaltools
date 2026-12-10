//! Running an action against a fake system: what reaches the system, and what never does (REQ-317 to REQ-319,
//! REQ-324, SAFE-302, SAFE-304). The fake has its own home folder, variables and files; nothing here reads the
//! real profile, the environment or the disk, and nothing is opened.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use ft_actions_core::content::{Attached, Context, FileRef, ItemKind};
use ft_actions_core::offer::{offer, ContentAction, Offer};
use ft_actions_core::registry::ContentKind;
use ft_actions_core::settings::ActionSettings;
use ft_actions_win::{run, Action, Failure, Kind, Outcome, System};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Kind(String),
    Address(String),
    Folder(String),
    Select(String),
    Explorer(String),
}

#[derive(Default)]
struct Fake {
    home: Option<String>,
    vars: HashMap<String, String>,
    kinds: HashMap<String, Kind>,
    calls: Mutex<Vec<Call>>,
    /// What every call that opens something answers.
    answer: Option<Outcome>,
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

/// Nothing offers these before PRs 4 and 5; run refuses them rather than guess, and reaches no system call.
#[test]
fn the_file_actions_are_refused_until_they_are_built() {
    let files = Attached::Files(vec![FileRef { path: r"D:\资料".into(), kind: ItemKind::Folder }]);
    let Offer::Attached(list) = offer(&Context { attached: Some(&files), typed: "", window: None }, &ActionSettings::default()) else {
        panic!("attached files");
    };
    assert_eq!(list.iter().map(ContentAction::kind).collect::<Vec<_>>(), [ContentKind::CopyPath, ContentKind::OpenInTerminal]);
    let fake = Fake::new().folder(r"D:\资料");
    for c in list {
        assert_eq!(run(&Action::Content(c), &fake), Outcome::Failed(Failure::Refused));
    }
    assert_eq!(fake.calls(), []);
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

/// Clear usage history is the session's own, and the four tools come later: none reaches the system.
#[test]
fn the_other_named_actions_never_reach_the_system() {
    use ft_actions_core::registry::Named;
    let fake = PowerFake::default();
    for n in [Named::ClearUsageHistory, Named::WindowInfo, Named::ClipboardHistory, Named::Screenshot, Named::ColorPicker] {
        assert_eq!(run(&Action::Named(n), &fake), Outcome::Failed(Failure::Refused), "{n:?}");
    }
    assert!(fake.asked.lock().unwrap().is_empty());
}
