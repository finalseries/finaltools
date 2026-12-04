//! Clipboard history logic that needs no operating-system call (`specs/02-clipboard.md`).
//!
//! Content types ([`content::TextBody`], [`content::ImageBody`], [`content::FilesBody`], [`content::Content`])
//! implement neither `Debug` nor `Display`, so no text, pixel or path can be formatted into a log line or a
//! panic message (REQ-299).
#![forbid(unsafe_code)]

pub mod content;
pub mod model;
pub mod settings;
