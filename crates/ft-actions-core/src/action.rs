//! What a result row runs and how it ended, shared by the launcher's pure session and the crate that makes the
//! operating-system calls, which must not depend on each other.

use std::borrow::Cow;

use crate::offer::ContentAction;
use crate::registry::Named;

/// What an action row runs (REQ-304). Every match on it is exhaustive, so a new kind is handled everywhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Content(ContentAction),
    /// Found by its names (REQ-308); the only kind that can be pinned, recent or learned (REQ-305).
    Named(Named),
}

impl Action {
    /// The name its row shows.
    pub fn display(&self) -> Cow<'static, str> {
        match self {
            Action::Content(c) => c.display(),
            Action::Named(n) => Cow::Borrowed(n.row().display),
        }
    }

    /// It hands its target to a window of its own (a browser, the file manager, a terminal); when it does not, the
    /// focus goes back to the window in front at summon (REQ-306). Copy path opens none.
    pub fn opens_window(&self) -> bool {
        match self {
            Action::Content(ContentAction::CopyPath(_)) => false,
            Action::Content(_) => true,
            Action::Named(_) => false,
        }
    }
}

/// How running an action ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed(Failure),
}

/// Why an action failed (REQ-307).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The path does not exist, cannot be read, or is not an absolute path (REQ-319).
    Missing,
    /// The system refused: no program handles the address, or the shell call failed.
    Refused,
    /// This machine cannot do it: it has no sleep state (REQ-313), never replaced by another state. For a file
    /// action: a terminal in a network folder, which is refused before anything touches it.
    Unsupported,
    /// The launcher's data could not be written in time, so an action that ends the session did not run.
    Unsaved,
    /// This copy of the program sits in a build folder of the development tools: it runs no power action.
    DevelopmentBuild,
    /// The file manager window shows a place with no folder (REQ-331).
    NoFolder,
    /// The file manager window has several tabs, and which one is in front cannot be told (REQ-331).
    SeveralTabs,
    /// File Explorer did not say which folder it showed in time.
    NoAnswer,
    /// The file manager window closed while it was read.
    Gone,
    /// No program of the chosen terminal is installed (REQ-332).
    NotInstalled,
    /// The custom terminal command was refused when it ran (REQ-333, SAFE-302).
    CommandRefused,
    /// The folder is longer than a process can start in.
    TooLong,
    /// Windows Terminal cannot be handed this folder's name: it holds `;`, its command separator.
    Semicolon,
    /// The clipboard was held by another program, or the copy could not be made; it is unchanged.
    ClipboardBusy,
    /// The clipboard was emptied and the write after it failed: it is left empty (SAFE-305's exception).
    ClipboardEmptied,
    /// The copy was handed over but did not answer in time: the clipboard may still change.
    ClipboardLate,
    /// The action's time ran out, or the launcher was summoned again, before it acted.
    TooLate,
}

/// The system calls behind the five power and session actions (REQ-312 to REQ-314).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
}

impl Power {
    /// It ends the user's session: every program is asked to close, so the launcher's data must be on disk first.
    pub fn ends_session(self) -> bool {
        match self {
            Power::SignOut | Power::Restart | Power::ShutDown => true,
            Power::Lock | Power::Sleep => false,
        }
    }
}
