//! Every operating-system effect of a built-in action, and every read one needs, behind [`System`]. [`run`] is the
//! only caller; tests hand it a fake. A `desktop-tests` build has no [`Shell`]: the program uses [`Recorder`],
//! which keeps the addresses and network paths it is handed instead of handing them to a browser or to Explorer.
//! This line names `Shell`; it compiles in every build but a `desktop-tests` one:
//!
#![cfg_attr(feature = "desktop-tests", doc = "```compile_fail")]
#![cfg_attr(not(feature = "desktop-tests"), doc = "```")]
#![doc = "let _: &dyn ft_actions_win::System = &ft_actions_win::Shell;"]
#![doc = "```"]

use std::path::Path;

use ft_actions_core::offer::ContentAction;
use ft_actions_core::recognize::{expand_path, PathForm};

pub use ft_actions_core::action::{Action, Failure, Outcome, Power};

mod path;
mod shell;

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
}

/// Runs an action. Recognition never touched the disk (REQ-310); this does, through `system` only, and a network
/// path not even then.
pub fn run(action: &Action, system: &dyn System) -> Outcome {
    let c = match action {
        Action::Content(c) => c,
        // Clear usage history is the launcher's own, and the tools come later: neither reaches the system here.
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
        // Offered only with attached files or a file manager in front, which PRs 4 and 5 bring with their runs.
        ContentAction::CopyPath(_) | ContentAction::OpenInTerminal(_) => Outcome::Failed(Failure::Refused),
    }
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
}

/// What a [`Recorder`] was handed instead of a browser or Explorer.
#[cfg(feature = "desktop-tests")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handed {
    Address(String),
    Explorer(String),
    Power(Power),
}

/// The system of a `desktop-tests` build: real reads and real file manager windows on local paths, and a record in
/// place of every address, network path and power call, so a test never starts a browser, contacts a host, or locks,
/// sleeps, signs out, restarts or shuts down the machine. Clones share the record.
#[cfg(feature = "desktop-tests")]
#[derive(Clone, Default)]
pub struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<Handed>>>);

#[cfg(feature = "desktop-tests")]
impl Recorder {
    /// Everything handed so far, oldest first.
    pub fn handed(&self) -> Vec<Handed> {
        self.0.lock().map(|h| h.clone()).unwrap_or_default()
    }

    fn keep(&self, h: Handed) -> Outcome {
        if let Ok(mut list) = self.0.lock() {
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
}
