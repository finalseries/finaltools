//! Windows adapters of the clipboard history (`specs/02-clipboard.md`, plan 1.1): the store of the history on
//! real files ([`store`]), the clipboard thread that reads and writes the system clipboard (`io`, plan 1.4),
//! and the engine thread that owns the history and the store ([`engine`]).
//!
//! Content is never logged: the log lines of this crate carry sequence numbers, ids, kinds, sizes, durations and
//! error codes only (REQ-299).

pub mod diag;
pub mod engine;
mod io;
mod paths;
pub mod ops;
pub mod paste;
mod source;
pub mod store;
mod sys;

pub use io::{IoHooks, WriteFault};
