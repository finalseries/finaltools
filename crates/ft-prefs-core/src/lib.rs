//! The settings model of 04-preferences that needs no operating-system call (`specs/04-preferences.md`).
//!
//! - [`groups`]: the four settings groups (01's, 02's, 03's and this module's), each with its file and its own
//!   decoder and encoder, and the checks that decide when a whole group starts from its defaults (REQ-408, SAFE-403).
//! - [`prefs`]: this module's own settings in `preferences.json` (spec 2.9).
//! - [`hotkey`]: the form a stored hotkey must have to be registered (REQ-414, REQ-416 ③).
//! - [`notice`]: the store's notices, and how notices placed close together are held and joined.
//!
//! A type that holds an ft-common [`Hotkey`](ft_common::summon::Hotkey) derives at most `Clone, Copy, Debug,
//! PartialEq, Eq`, the derives `Hotkey` itself has:
//!
//! ```compile_fail
//! #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
//! struct Keyed(ft_common::summon::Hotkey);
//! ```
//!
//! ```
//! #[derive(Clone, Copy, Debug, PartialEq, Eq)]
//! struct Keyed(ft_common::summon::Hotkey);
//! ```
#![forbid(unsafe_code)]

pub mod groups;
pub mod hotkey;
pub mod notice;
pub mod prefs;
