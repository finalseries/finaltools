//! Launcher logic that needs no operating-system call.
#![forbid(unsafe_code)]

pub mod bench;
pub mod catalog;
pub mod chip;
pub mod filter;
pub mod persist;
pub mod placement;
pub mod search;
pub mod session;
mod system_names;
pub mod settings;
pub mod user;

pub use ft_common::{matcher, name, pathkey, reading, surface, text};
