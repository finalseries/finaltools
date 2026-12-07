//! What a result row runs and how it ended, shared by the launcher's pure session and the crate that makes the
//! operating-system calls, which must not depend on each other.

use std::borrow::Cow;

use crate::offer::ContentAction;

/// What an action row runs (REQ-304). Every match on it is exhaustive, so a new kind is handled everywhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Content(ContentAction),
}

impl Action {
    /// The name its row shows.
    pub fn display(&self) -> Cow<'static, str> {
        match self {
            Action::Content(c) => c.display(),
        }
    }

    /// It hands its target to a window of its own (a browser, the file manager); when it does not, the focus goes
    /// back to the window in front at summon (REQ-306).
    pub fn opens_window(&self) -> bool {
        match self {
            Action::Content(_) => true,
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
}
