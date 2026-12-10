//! The diagnostic trace's stand-in when the `diag` feature is off, as in every release build: the same calls,
//! empty, so no trace code, line or watcher thread is compiled into the program (see `diag.rs`).

pub(crate) fn on() -> bool {
    false
}

pub(crate) fn now() -> f64 {
    0.0
}

pub(crate) fn mono() -> f64 {
    0.0
}

pub(crate) fn line(_text: impl FnOnce() -> String) {}

pub(crate) fn held(_why: &str, _from: f64) {}

pub(crate) fn refused(_why: &str) {}

pub(crate) fn watch_after_write() {}

pub(crate) fn foreground_state() -> String {
    String::new()
}
