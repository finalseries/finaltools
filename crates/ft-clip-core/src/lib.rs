//! Clipboard history logic that needs no operating-system call (`specs/02-clipboard.md`).
//!
//! The history keeps an index of its items, never their content. Content lives behind [`history::Store`],
//! and the system clipboard behind [`capture::Clipboard`]; the Windows crate implements both.
//!
//! Content types ([`content::TextBody`], [`content::ImageBody`], [`content::FilesBody`], [`content::Content`])
//! implement neither `Debug` nor `Display`, so no text, pixel or path can be formatted into a log line or a
//! panic message (REQ-299).
#![forbid(unsafe_code)]

pub mod capture;
pub mod content;
pub mod dib;
pub mod history;
pub mod model;
pub mod search;
pub mod session;
pub mod settings;
pub mod store;
