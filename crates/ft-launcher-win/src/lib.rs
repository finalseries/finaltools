//! Windows adapters for the launcher.

pub mod app;
pub mod copy;
pub mod dialogs;
pub mod front;
pub mod history;
pub mod icons;
pub mod indexer;
pub mod instance;
pub mod launch;
pub mod live;
pub mod paste_slot;
/// Test builds only: where the process's private bytes are, for the memory measurement.
#[cfg(feature = "desktop-tests")]
pub mod memprobe;
pub mod monitors;
pub mod render;
pub mod sources;
pub mod storage;
pub mod theme;

pub use ft_win_common::util;

/// Test builds only: the `windows` crate, for the probe and the desktop tests.
#[cfg(feature = "desktop-tests")]
pub use windows;
