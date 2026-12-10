//! Windows adapters of the clipboard history (`specs/02-clipboard.md`, plan 1.1): the store of the history on
//! real files ([`store`]), the clipboard thread that reads and writes the system clipboard (`io`, plan 1.4),
//! and the engine thread that owns the history and the store ([`engine`]).
//!
//! Content is never logged: the log lines of this crate carry sequence numbers, ids, kinds, sizes, durations and
//! error codes only (REQ-299).

// The diagnostic trace of the paste, in test builds only: `diag` is switched on by ft-launcher-win's
// `desktop-tests` feature; without it the empty stand-in is compiled instead, so no release build contains it.
#[cfg(feature = "diag")]
pub mod diag;
#[cfg(not(feature = "diag"))]
#[path = "diag_off.rs"]
mod diag;
pub mod engine;
mod io;
mod paths;
pub mod ops;
pub mod paste;
mod source;
pub mod store;
mod sys;
pub mod tap;

pub use io::{IoHooks, WriteFault};
