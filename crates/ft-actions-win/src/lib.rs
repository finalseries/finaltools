//! Every operating-system effect of a built-in action, and every read one needs, behind [`System`]. [`run`] is the
//! only caller; tests hand it a fake. A `desktop-tests` build has no [`Shell`]: the program uses [`Recorder`],
//! which keeps the addresses and network paths it is handed instead of handing them to a browser or to Explorer,
//! every terminal start but one of the test helpers a test names, and every screenshot instead of starting the
//! snipping tool.
//! This line names `Shell`; it compiles in every build but a `desktop-tests` one:
//!
#![cfg_attr(feature = "desktop-tests", doc = "```compile_fail")]
#![cfg_attr(not(feature = "desktop-tests"), doc = "```")]
#![doc = "let _: &dyn ft_actions_win::System = &ft_actions_win::Shell;"]
#![doc = "```"]

use std::path::{Path, PathBuf};

use ft_actions_core::content::Unread;
use ft_actions_core::offer::{ContentAction, OpenInTerminal, StartAt};
use ft_actions_core::recognize::{expand_path, PathForm};
use ft_actions_core::registry::Named;
use ft_actions_core::terminal::{launches, refused_spelling, start_folder, CustomCommand, Launch, Refusal, Started, Terminal};

pub use ft_actions_core::action::{Action, Failure, Outcome, Power};
pub use clipboard::{write_text, Seen};
pub use explorer::folder_of;
pub use start::is_test_helper;

mod clipboard;
mod explorer;
mod path;
mod shell;
mod start;

/// Whether Windows Terminal opens in its start folder when given `-d .`, in a new window and in an existing one.
/// Probe R3 measured both on the operator's machine: it does.
pub const WT_DOT: bool = true;

/// The longest start folder a process starts in, in UTF-16 units. Probe R1: 258 started, 259 did not (error 267).
pub const MAX_START_FOLDER: usize = 258;

/// A terminal to start: the file found or identified, its launch, and whether it is the user's custom command.
#[derive(Clone, PartialEq, Eq)]
pub struct Start {
    pub exe: PathBuf,
    pub launch: Launch,
    pub custom: bool,
}

use path::Place;

/// What a path names on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
}

/// The operating system as an action sees it. Every path given to it is absolute and normalized: `\` only, no `.`,
/// `..` or doubled separator.
pub trait System: Send + Sync {
    /// The user's own folder, for `~` (REQ-318 ③).
    fn home(&self) -> Option<String>;
    /// An environment variable's value, for `%名称%` (REQ-318 ④).
    fn variable(&self, name: &str) -> Option<String>;
    /// What a local path names; `None` when it does not exist or cannot be read.
    fn kind(&self, path: &Path) -> Option<Kind>;
    /// An `http://` or `https://` address in the default browser (REQ-317, REQ-324).
    fn open_address(&self, address: &str) -> Outcome;
    /// A folder in the file manager (REQ-319).
    fn open_folder(&self, folder: &Path) -> Outcome;
    /// The folder that holds a file, with the file selected (REQ-319).
    fn select_in_folder(&self, file: &Path) -> Outcome;
    /// A network path handed to Explorer, a process of its own, to select; `Done` once it has started (SAFE-304).
    fn select_in_explorer(&self, path: &Path) -> Outcome;
    /// Lock, sleep, sign out, restart or shut down (REQ-312 to REQ-314). Refused unless a system provides it: no
    /// library of the workspace does, only the program's own binary and, in test builds, [`Recorder`].
    fn power(&self, p: Power) -> Outcome {
        let _ = p;
        Outcome::Failed(Failure::Refused)
    }
    /// The system's snipping tool, asked for a rectangle capture (REQ-336). Refused unless a system provides it:
    /// [`Shell`] calls the tool, and [`Recorder`] keeps it in a test build.
    fn snip(&self) -> Outcome {
        Outcome::Failed(Failure::Refused)
    }
    /// The text on the clipboard for copy path (REQ-331).
    fn copy_text(&self, text: &str) -> Outcome {
        let _ = text;
        Outcome::Failed(Failure::ClipboardBusy)
    }
    /// A preset terminal's program file in its fixed places, in order; `None` when it is in none of them.
    fn find(&self, file: &str) -> Option<PathBuf> {
        let _ = file;
        None
    }
    /// The file a custom command's program word names, without starting it: its full path and its file name.
    fn identify(&self, word: &str) -> Result<(PathBuf, String), Failure> {
        let _ = word;
        Err(Failure::NotInstalled)
    }
    /// Starts a terminal (REQ-332).
    fn start(&self, s: &Start) -> Outcome {
        let _ = s;
        Outcome::Failed(Failure::Refused)
    }
    /// Whether the run may still act: false once its deadline passed or the launcher was summoned again.
    fn go_ahead(&self) -> bool {
        true
    }
    /// [`WT_DOT`]; tests ask for the other value.
    fn wt_dot(&self) -> bool {
        WT_DOT
    }
}

/// Runs an action. Recognition never touched the disk (REQ-310); this does, through `system` only, and a network
/// path not even then.
pub fn run(action: &Action, system: &dyn System) -> Outcome {
    let c = match action {
        Action::Content(c) => c,
        // Screenshot hands over to the system's snipping tool. Clear usage history is the launcher's own, and window
        // info, clipboard history and the colour picker are the launcher's windows: none of them reaches the system.
        Action::Named(Named::Screenshot) => return system.snip(),
        Action::Named(n) => return n.power().map_or(Outcome::Failed(Failure::Refused), |p| system.power(p)),
    };
    match c {
        ContentAction::OpenUrl(u) => system.open_address(u.address()),
        ContentAction::WebSearch(s) => system.open_address(s.url()),
        ContentAction::GoToPath(p) => {
            let home = match p.form() {
                PathForm::Home => system.home(),
                _ => Some(String::new()),
            };
            let place = home.and_then(|home| expand_path(p.text(), &home, |name| system.variable(name))).and_then(|e| path::place(&e));
            match place {
                None => Outcome::Failed(Failure::Missing),
                Some(Place::Network(path)) => system.select_in_explorer(Path::new(&path)),
                Some(Place::Local(path)) => {
                    let path = Path::new(&path);
                    match system.kind(path) {
                        Some(Kind::Folder) => system.open_folder(path),
                        Some(Kind::File) => system.select_in_folder(path),
                        None => Outcome::Failed(Failure::Missing),
                    }
                }
            }
        }
        ContentAction::CopyPath(p) => match p.text() {
            Err(u) => Outcome::Failed(unread(u)),
            Ok(_) if !system.go_ahead() => Outcome::Failed(Failure::TooLate),
            Ok(text) => system.copy_text(text),
        },
        ContentAction::OpenInTerminal(t) => terminal(t, system),
    }
}

fn unread(u: Unread) -> Failure {
    match u {
        Unread::NoPath => Failure::NoFolder,
        Unread::SeveralTabs => Failure::SeveralTabs,
        Unread::NoAnswer => Failure::NoAnswer,
        Unread::Gone => Failure::Gone,
    }
}

/// Open in terminal (REQ-332, REQ-333). With the custom terminal chosen, the line is checked first: the settings file
/// keeps it as written, and a line [`CustomCommand::parse`] refuses stops here with its own failure, before the target
/// is resolved or anything reaches `system` (SAFE-302). A network folder is refused before anything touches it
/// (SAFE-304); an attached item's kind is read now; a folder longer than [`MAX_START_FOLDER`] cannot be a start folder.
fn terminal(t: &OpenInTerminal, system: &dyn System) -> Outcome {
    let command = match t.terminal().choice() {
        Terminal::Custom => match CustomCommand::parse(t.terminal().custom_command()) {
            Ok(command) => Some(command),
            Err(_) => return Outcome::Failed(Failure::CommandRefused),
        },
        _ => None,
    };
    let at = match t.at() {
        Err(u) => return Outcome::Failed(unread(u)),
        Ok(at) => at,
    };
    let (StartAt::Folder(path) | StartAt::Item(path)) = at;
    let local = match path::place(path) {
        None => return Outcome::Failed(Failure::Missing),
        Some(path::Place::Network(_)) => return Outcome::Failed(Failure::Unsupported),
        Some(path::Place::Local(p)) => p,
    };
    let dir = match at {
        StartAt::Folder(_) => local,
        StartAt::Item(_) => match system.kind(Path::new(&local)) {
            Some(Kind::Folder) => local,
            Some(Kind::File) => match start_folder(&local, false) {
                Some(parent) => parent,
                None => return Outcome::Failed(Failure::Missing),
            },
            None => return Outcome::Failed(Failure::Missing),
        },
    };
    if dir.encode_utf16().count() > MAX_START_FOLDER {
        return Outcome::Failed(Failure::TooLong);
    }
    match command {
        Some(command) => custom(&command, &dir, system),
        None => presets(t.terminal().choice(), &dir, system),
    }
}

/// The preset's launches in order: each whose program is found is started, and the next is tried when a start
/// fails. Nothing found is "not installed".
fn presets(preset: Terminal, dir: &str, system: &dyn System) -> Outcome {
    let list = launches(preset, dir, system.wt_dot());
    if list.is_empty() {
        // Only Windows Terminal, handed a folder holding `;`.
        return Outcome::Failed(Failure::Semicolon);
    }
    let mut outcome = Outcome::Failed(Failure::NotInstalled);
    for launch in list {
        let Some(exe) = system.find(&launch.program) else { continue };
        if !system.go_ahead() {
            return Outcome::Failed(Failure::TooLate);
        }
        outcome = system.start(&Start { exe, launch, custom: false });
        if outcome == Outcome::Done {
            break;
        }
    }
    outcome
}

/// The custom command [`terminal`] parsed, checked when it runs: `%NAME%` expanded in the program word, its
/// spelling, the file it names identified without starting it, an `.exe`, then the line planned for that file
/// (SAFE-302).
fn custom(command: &CustomCommand, dir: &str, system: &dyn System) -> Outcome {
    let refused = |r: Refusal| Outcome::Failed(if r == Refusal::Semicolon { Failure::Semicolon } else { Failure::CommandRefused });
    let word = match expand_variables(command.program(), system) {
        Some(word) => word,
        None => return refused(Refusal::Undefined),
    };
    if let Some(r) = refused_spelling(&word) {
        return refused(r);
    }
    let (exe, name) = match system.identify(&word) {
        Ok(found) => found,
        Err(f) => return Outcome::Failed(f),
    };
    let is_exe = name.len() > 4 && name.is_char_boundary(name.len() - 4) && name[name.len() - 4..].eq_ignore_ascii_case(".exe");
    let Some(path) = exe.to_str().filter(|_| is_exe) else { return refused(Refusal::NotExe) };
    let launch = match command.plan(&Started { path, name: &name }, dir, system.wt_dot()) {
        Ok(launch) => launch,
        Err(r) => return refused(r),
    };
    if !system.go_ahead() {
        return Outcome::Failed(Failure::TooLate);
    }
    system.start(&Start { exe, launch, custom: true })
}

/// Every `%NAME%` in `word` replaced by its value; `None` when one is undefined. A `%` with no closing `%` stays.
fn expand_variables(word: &str, system: &dyn System) -> Option<String> {
    let mut out = String::new();
    let mut rest = word;
    while let Some(open) = rest.find('%') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('%').filter(|&c| c > 0) else { break };
        out.push_str(&rest[..open]);
        out.push_str(&system.variable(&after[..close])?);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// The real system.
#[cfg(not(feature = "desktop-tests"))]
pub struct Shell;

#[cfg(not(feature = "desktop-tests"))]
impl System for Shell {
    fn home(&self) -> Option<String> {
        shell::home()
    }
    fn variable(&self, name: &str) -> Option<String> {
        shell::variable(name)
    }
    fn kind(&self, path: &Path) -> Option<Kind> {
        shell::kind(path)
    }
    fn open_address(&self, address: &str) -> Outcome {
        shell::open_address(address)
    }
    fn open_folder(&self, folder: &Path) -> Outcome {
        shell::open_folder(folder)
    }
    fn select_in_folder(&self, file: &Path) -> Outcome {
        shell::select_in_folder(file)
    }
    fn select_in_explorer(&self, path: &Path) -> Outcome {
        shell::select_in_explorer(path)
    }
    fn find(&self, file: &str) -> Option<PathBuf> {
        shell::find(file)
    }
    fn identify(&self, word: &str) -> Result<(PathBuf, String), Failure> {
        shell::identify(word)
    }
    fn start(&self, s: &Start) -> Outcome {
        start::start(s)
    }
    fn snip(&self) -> Outcome {
        shell::snip()
    }
}

/// What a [`Recorder`] was handed instead of a browser or Explorer. Its `Debug` names the kind only.
#[cfg(feature = "desktop-tests")]
#[derive(Clone, PartialEq, Eq)]
pub enum Handed {
    Address(String),
    Explorer(String),
    Power(Power),
    /// A terminal start that was not a test helper's: the file, the arguments, the start folder, and whether it
    /// came from the custom command.
    Start { exe: String, args: Vec<String>, dir: String, custom: bool },
    /// A screenshot: the snipping tool would have been asked for a capture.
    Snip,
}

#[cfg(feature = "desktop-tests")]
impl std::fmt::Debug for Handed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Handed::Address(_) => f.write_str("Address(..)"),
            Handed::Explorer(_) => f.write_str("Explorer(..)"),
            Handed::Power(p) => write!(f, "Power({p:?})"),
            Handed::Start { custom, .. } => f.debug_struct("Start").field("custom", custom).finish_non_exhaustive(),
            Handed::Snip => f.write_str("Snip"),
        }
    }
}

/// The system of a `desktop-tests` build: real reads and real file manager windows on local paths, and a record in
/// place of every address, network path, power call and screenshot, so a test never starts a browser or the snipping
/// tool, contacts a host, or locks, sleeps, signs out, restarts or shuts down the machine. A terminal starts only when its file is one of `helpers`,
/// the test's own copies; every other start is recorded. Clones share the record.
#[cfg(feature = "desktop-tests")]
#[derive(Clone, Default)]
pub struct Recorder {
    handed: std::sync::Arc<std::sync::Mutex<Vec<Handed>>>,
    helpers: Vec<PathBuf>,
}

#[cfg(feature = "desktop-tests")]
impl Recorder {
    /// A recorder that lets only `helpers` start.
    pub fn with_helpers(helpers: Vec<PathBuf>) -> Recorder {
        Recorder { helpers, ..Recorder::default() }
    }

    /// Everything handed so far, oldest first.
    pub fn handed(&self) -> Vec<Handed> {
        self.handed.lock().map(|h| h.clone()).unwrap_or_default()
    }

    fn keep(&self, h: Handed) -> Outcome {
        if let Ok(mut list) = self.handed.lock() {
            list.push(h);
        }
        Outcome::Done
    }
}

#[cfg(feature = "desktop-tests")]
impl System for Recorder {
    fn home(&self) -> Option<String> {
        shell::home()
    }
    fn variable(&self, name: &str) -> Option<String> {
        shell::variable(name)
    }
    fn kind(&self, path: &Path) -> Option<Kind> {
        shell::kind(path)
    }
    fn open_address(&self, address: &str) -> Outcome {
        self.keep(Handed::Address(address.to_owned()))
    }
    fn open_folder(&self, folder: &Path) -> Outcome {
        shell::open_folder(folder)
    }
    fn select_in_folder(&self, file: &Path) -> Outcome {
        shell::select_in_folder(file)
    }
    fn select_in_explorer(&self, path: &Path) -> Outcome {
        self.keep(Handed::Explorer(path.to_string_lossy().into_owned()))
    }
    fn power(&self, p: Power) -> Outcome {
        self.keep(Handed::Power(p))
    }
    fn snip(&self) -> Outcome {
        self.keep(Handed::Snip)
    }
    fn find(&self, file: &str) -> Option<PathBuf> {
        shell::find(file)
    }
    fn identify(&self, word: &str) -> Result<(PathBuf, String), Failure> {
        shell::identify(word)
    }
    fn start(&self, s: &Start) -> Outcome {
        if is_test_helper(&s.exe, &self.helpers) {
            return start::start(s);
        }
        let exe = s.exe.to_string_lossy().into_owned();
        self.keep(Handed::Start { exe, args: s.launch.args.clone(), dir: s.launch.dir.clone(), custom: s.custom })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The custom command `line` as [`terminal`] runs it: parsed first, a refused line refused with no call.
    fn custom(line: &str, dir: &str, system: &dyn System) -> Outcome {
        match CustomCommand::parse(line) {
            Ok(command) => super::custom(&command, dir, system),
            Err(_) => Outcome::Failed(Failure::CommandRefused),
        }
    }

    /// One line on stderr past the test harness's capture, so a passing run shows which case did not run.
    fn say_skipped(what: std::fmt::Arguments) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "skipped: {what}");
    }

    #[test]
    fn each_reason_a_window_gave_no_folder_is_its_own_failure() {
        assert_eq!(unread(Unread::NoPath), Failure::NoFolder);
        assert_eq!(unread(Unread::SeveralTabs), Failure::SeveralTabs);
        assert_eq!(unread(Unread::NoAnswer), Failure::NoAnswer);
        assert_eq!(unread(Unread::Gone), Failure::Gone);
    }

    /// The real identification, and a count of start requests in place of starting anything.
    #[derive(Default)]
    struct Counting {
        starts: AtomicUsize,
    }

    impl System for Counting {
        fn home(&self) -> Option<String> {
            None
        }
        fn variable(&self, _: &str) -> Option<String> {
            None
        }
        fn kind(&self, _: &Path) -> Option<Kind> {
            None
        }
        fn open_address(&self, _: &str) -> Outcome {
            Outcome::Failed(Failure::Refused)
        }
        fn open_folder(&self, _: &Path) -> Outcome {
            Outcome::Failed(Failure::Refused)
        }
        fn select_in_folder(&self, _: &Path) -> Outcome {
            Outcome::Failed(Failure::Refused)
        }
        fn select_in_explorer(&self, _: &Path) -> Outcome {
            Outcome::Failed(Failure::Refused)
        }
        fn identify(&self, word: &str) -> Result<(PathBuf, String), Failure> {
            shell::identify(word)
        }
        fn start(&self, _: &Start) -> Outcome {
            self.starts.fetch_add(1, Ordering::SeqCst);
            Outcome::Done
        }
    }

    #[test]
    fn a_folder_named_like_a_program_is_refused_with_no_start() {
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let temp = PathBuf::from(temp.to_str().unwrap().trim_start_matches(r"\\?\"));
        let root = temp.join(format!("ft-folder-program-{}", std::process::id()));
        let folder = root.join("x.exe");
        std::fs::create_dir_all(&folder).unwrap();
        let mut programs = vec![folder.clone()];
        match std::os::windows::fs::symlink_dir(&folder, root.join("link.exe")) {
            Ok(()) => programs.push(root.join("link.exe")),
            Err(e) => say_skipped(format_args!("the on-disk link to a folder named x.exe case (no link could be made: {e})")),
        }
        let dir = root.to_str().unwrap();
        for program in &programs {
            let word = program.to_str().unwrap();
            assert_eq!(refused_spelling(word), None, "the spelling passes, so identification decides: {word}");
            assert_eq!(shell::identify(word).map(|_| ()), Err(Failure::CommandRefused), "{word}");
            let system = Counting::default();
            let outcome = custom(&format!("\"{word}\" {{path}}"), dir, &system);
            assert_eq!(outcome, Outcome::Failed(Failure::CommandRefused), "{word}");
            assert_eq!(system.starts.load(Ordering::SeqCst), 0, "{word}: no start request");
        }
        // A real program file passes identification.
        let exe = std::env::current_exe().unwrap();
        assert!(shell::identify(exe.to_str().unwrap()).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Identification on a made-up disk where `C:\Tools\term.exe` cannot be followed (error 1920) and carries `tag`,
    /// and a count of start requests.
    struct Unfollowable {
        tag: u32,
        starts: AtomicUsize,
    }

    impl System for Unfollowable {
        fn home(&self) -> Option<String> {
            None
        }
        fn variable(&self, _: &str) -> Option<String> {
            None
        }
        fn kind(&self, _: &Path) -> Option<Kind> {
            None
        }
        fn open_address(&self, _: &str) -> Outcome {
            Outcome::Failed(Failure::Refused)
        }
        fn open_folder(&self, _: &Path) -> Outcome {
            Outcome::Failed(Failure::Refused)
        }
        fn select_in_folder(&self, _: &Path) -> Outcome {
            Outcome::Failed(Failure::Refused)
        }
        fn select_in_explorer(&self, _: &Path) -> Outcome {
            Outcome::Failed(Failure::Refused)
        }
        fn identify(&self, word: &str) -> Result<(PathBuf, String), Failure> {
            let target = Path::new(r"C:\Tools\term.exe");
            let canonicalize = |p: &Path| if p == target { Err(std::io::Error::from_raw_os_error(1920)) } else { Ok(p.to_path_buf()) };
            let tag = |p: &Path| (p == target).then_some(self.tag);
            let disk = shell::Disk { canonicalize: &canonicalize, is_file: &|_| false, tag: &tag, entry: &|_| shell::Entry::Missing };
            shell::identify_on(word, &disk)
        }
        fn start(&self, _: &Start) -> Outcome {
            self.starts.fetch_add(1, Ordering::SeqCst);
            Outcome::Done
        }
    }

    #[test]
    fn an_unfollowable_entry_that_is_no_alias_is_refused_with_no_start() {
        let line = r#""C:\Tools\term.exe" {path}"#;
        for tag in [0xA000_000C, 0xA000_0003, 0x9000_101A, 0x8000_0017] {
            let system = Unfollowable { tag, starts: AtomicUsize::new(0) };
            assert_eq!(custom(line, r"C:\work", &system), Outcome::Failed(Failure::CommandRefused), "{tag:x}");
            assert_eq!(system.starts.load(Ordering::SeqCst), 0, "{tag:x}: no start request");
        }
        // The app execution alias, the one exception: identified as its folder and name, and asked to start.
        let system = Unfollowable { tag: shell::IO_REPARSE_TAG_APPEXECLINK, starts: AtomicUsize::new(0) };
        assert_eq!(custom(line, r"C:\work", &system), Outcome::Done);
        assert_eq!(system.starts.load(Ordering::SeqCst), 1);
    }
}
