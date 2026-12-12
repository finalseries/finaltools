//! Changes that reach the running launcher from outside its window (REQ-60, 02's REQ-297): new settings, the
//! launcher's or the clipboard history's, from a settings module in this process or from their files in the data
//! folder, 03's action settings from `actions.json`, and the outcomes of launches and actions from their threads. Each is kept in a shared mailbox and announced with a posted message; when posting fails, the
//! mailbox is still drained on the next message the window thread handles.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use ft_actions_core::action::Outcome as ActionOutcome;
use ft_actions_core::settings::{self as actions, ActionSettings};
use ft_clip_core::settings::ClipSettings;
use ft_launcher_core::session::LaunchOutcome;
use ft_launcher_core::settings::Settings;
use ft_prefs_core::groups::{Group, Value};
use ft_prefs_core::prefs::Prefs;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::indexer::OwnedWatch;
use crate::storage::Checker;
use crate::util::{guarded, log};

/// Posted to the launcher window when new settings wait in its `SettingsLink`.
pub const WM_SETTINGS: u32 = WM_APP + 5;
/// Posted to the launcher window when new clipboard history settings wait in its `ClipSettingsLink`.
pub const WM_CLIP_SETTINGS: u32 = WM_APP + 8;
/// Posted to the launcher window when new action settings wait in its `ActionSettingsLink`.
pub const WM_ACTION_SETTINGS: u32 = WM_APP + 11;
/// Posted to the launcher window when the store kept a settings file under another name while running.
pub const WM_STORE: u32 = WM_APP + 19;
/// Posted to the launcher window when new preferences wait in its `PrefsLink`.
pub const WM_PREFS: u32 = WM_APP + 20;

struct LinkState<T> {
    hwnd: isize,
    msg: u32,
    pending: Option<T>,
}

/// The in-process entry point for settings: a later settings module calls `apply` from any thread, and the
/// running launcher applies the settings without a restart. Cheap to clone; every clone reaches the same
/// launcher.
pub struct Link<T>(Arc<Mutex<LinkState<T>>>);

/// The launcher's settings (REQ-60).
pub type SettingsLink = Link<Settings>;
/// The clipboard history's settings (02's REQ-297).
pub type ClipSettingsLink = Link<ClipSettings>;
/// 03's settings (spec 2.8): 04-preferences calls this one.
pub type ActionSettingsLink = Link<ActionSettings>;
/// 04's settings (spec 2.9).
pub type PrefsLink = Link<Prefs>;

/// The four groups' links. The store delivers each value it accepts from a settings file to its group's link.
#[derive(Clone, Default)]
pub struct Links {
    pub settings: SettingsLink,
    pub clip: ClipSettingsLink,
    pub actions: ActionSettingsLink,
    pub prefs: PrefsLink,
}

impl Links {
    pub fn new() -> Links {
        Links::default()
    }

    /// Hands a group's value to that group's link.
    pub(crate) fn deliver(&self, v: Value) {
        match v {
            Value::Launcher(s) => self.settings.apply(s),
            Value::Clipboard(c) => self.clip.apply(c),
            Value::Actions(a) => self.actions.apply(a),
            Value::Preferences(p) => self.prefs.apply(p),
        }
    }
}

impl<T> Clone for Link<T> {
    fn clone(&self) -> Self {
        Link(self.0.clone())
    }
}

impl<T> Default for Link<T> {
    fn default() -> Self {
        Link(Arc::new(Mutex::new(LinkState { hwnd: 0, msg: 0, pending: None })))
    }
}

impl<T> Link<T> {
    pub fn new() -> Link<T> {
        Link::default()
    }

    /// Hands new settings to the launcher. Settings given before the launcher window exists are applied
    /// when it does; of several given quickly, the newest wins.
    pub fn apply(&self, settings: T) {
        let (hwnd, msg) = match self.0.lock() {
            Ok(mut s) => {
                s.pending = Some(settings);
                (s.hwnd, s.msg)
            }
            Err(_) => return,
        };
        post(hwnd, msg);
    }

    /// From now on, new settings are announced to `hwnd` with `msg`.
    pub(crate) fn attach(&self, hwnd: HWND, msg: u32) {
        let pending = match self.0.lock() {
            Ok(mut s) => {
                s.hwnd = hwnd.0 as isize;
                s.msg = msg;
                s.pending.is_some()
            }
            Err(_) => false,
        };
        if pending {
            post(hwnd.0 as isize, msg);
        }
    }

    /// The settings waiting to be applied; the launcher takes them itself when announced.
    pub fn take(&self) -> Option<T> {
        self.0.lock().ok().and_then(|mut s| s.pending.take())
    }
}

fn post(hwnd: isize, msg: u32) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: posting to a window of this process.
    unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0)).is_ok() }
}

/// Outcomes waiting for the window thread, by ticket, in the order they finished.
pub struct Mailbox<T>(Arc<Mutex<VecDeque<(u64, T)>>>);

/// Launch outcomes.
pub type LaunchMailbox = Mailbox<LaunchOutcome>;
/// Action outcomes.
pub type ActionMailbox = Mailbox<ActionOutcome>;

impl<T> Clone for Mailbox<T> {
    fn clone(&self) -> Self {
        Mailbox(self.0.clone())
    }
}

impl<T> Default for Mailbox<T> {
    fn default() -> Self {
        Mailbox(Arc::new(Mutex::new(VecDeque::new())))
    }
}

impl<T> Mailbox<T> {
    /// Queues an outcome and announces it with `msg`; returns whether the announcement was posted. The outcome
    /// stays queued either way.
    pub fn deliver(&self, hwnd: isize, msg: u32, ticket: u64, outcome: T) -> bool {
        if let Ok(mut q) = self.0.lock() {
            q.push_back((ticket, outcome));
        }
        post(hwnd, msg)
    }

    pub fn drain(&self) -> Vec<(u64, T)> {
        self.0.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
    }
}

/// An unnamed manual-reset event, closed when dropped.
struct StopEvent(HANDLE);

// SAFETY: event handles may be signalled, waited on and closed from any thread of the process.
unsafe impl Send for StopEvent {}
// SAFETY: as above.
unsafe impl Sync for StopEvent {}

impl Drop for StopEvent {
    fn drop(&mut self) {
        // SAFETY: closing the event we own, once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Watches a settings file in the data folder: when it changes and parses, its settings go through the
/// link like any other change. A file that does not parse while running is left alone (an editor may be in
/// the middle of writing it) and logged. Stops when dropped.
pub struct SettingsFileWatch {
    stop: Arc<StopEvent>,
    thread: Option<JoinHandle<()>>,
}

/// After a change, wait this long for the writer to finish before reading.
const SETTLE: Duration = Duration::from_millis(200);

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// What a settings file was when the launcher read it at start. A watch started from it applies any change saved
/// since, even one saved before the watch began (spec 2.8).
#[derive(Clone, Copy, Debug)]
pub struct Baseline(Option<(SystemTime, u64)>);

impl Baseline {
    /// Taken right before the file is read, so a change saved during the read counts as a change.
    pub fn of(path: &Path) -> Baseline {
        Baseline(stamp(path))
    }
}

impl SettingsFileWatch {
    /// Watches a settings group's file through the store's check: a change the store did not write itself reaches the
    /// group's link. Once the folder is watched, or could not be, runs one check on this thread: a change saved since
    /// the store loaded the file applies too (the start check). A check that fails is logged like a watched change.
    pub fn start_group(dir: &Path, g: Group, checker: Checker) -> Option<SettingsFileWatch> {
        let what = match g {
            Group::Launcher => "settings",
            Group::Clipboard => "clipboard settings",
            Group::Actions => "action settings",
            Group::Preferences => "preferences",
        };
        let inner = checker.clone();
        let watch = Self::watch(dir, g.file(), what, None, move |_| inner.check(g));
        if let Err(e) = checker.check(g) {
            log(&format!("{what} file changed but could not be used ({e}); left as it is"));
        }
        watch
    }

    /// Watches `actions.json`, 03's settings (spec 2.8), from what was read at start: an edit saved since applies.
    pub fn start_actions(dir: &Path, link: ActionSettingsLink, read: Baseline) -> Option<SettingsFileWatch> {
        Self::watch(dir, actions::FILE, "action settings", Some(read), move |file| {
            std::fs::read_to_string(file).map_err(|e| e.to_string()).and_then(|t| actions::decode(&t).map(|s| link.apply(s)).map_err(|e| format!("{e:?}")))
        })
    }

    fn watch(
        dir: &Path,
        name: &'static str,
        what: &'static str,
        read: Option<Baseline>,
        apply: impl Fn(&Path) -> Result<(), String> + Send + 'static,
    ) -> Option<SettingsFileWatch> {
        // SAFETY: an unnamed manual-reset event, owned by `StopEvent`.
        let stop = Arc::new(StopEvent(unsafe { CreateEventW(None, true, false, None) }.ok()?));
        let watch = OwnedWatch::new(dir, false, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME)?;
        let file: PathBuf = dir.join(name);
        let inner = stop.clone();
        // With no baseline, the file as it is now; taken before the thread starts, so a change made as soon as this
        // returns is always a change.
        let from_read = read.is_some();
        let mut seen = read.map_or_else(|| stamp(&file), |b| b.0);
        let thread = std::thread::Builder::new()
            .name(format!("{what} watch").replace(' ', "-"))
            .spawn(move || {
                // A change saved after the baseline but before the folder was watched sent no notification.
                let mut unseen = from_read && stamp(&file) != seen;
                loop {
                    if !unseen {
                        let handles = [inner.0, watch.handle()];
                        // SAFETY: both handles stay open while this thread runs.
                        let r = unsafe { WaitForMultipleObjects(&handles, false, u32::MAX) };
                        if r != WAIT_OBJECT_0 && r.0 != WAIT_OBJECT_0.0 + 1 {
                            log(&format!("{what} watch: waiting failed; the file is no longer watched"));
                            return;
                        }
                        if r == WAIT_OBJECT_0 {
                            return;
                        }
                        if !watch.rearm() {
                            log(&format!("{what} watch: the data folder can no longer be watched"));
                            return;
                        }
                    }
                    unseen = false;
                    // SAFETY: waiting on our own event; returns early when stopping.
                    if unsafe { WaitForSingleObject(inner.0, SETTLE.as_millis() as u32) } == WAIT_OBJECT_0 {
                        return;
                    }
                    let now = stamp(&file);
                    if now.is_none() || now == seen {
                        continue;
                    }
                    seen = now;
                    // One change is one job: a panic while reading or applying it is logged and the watch goes on.
                    let _ = guarded("settings watch", || {
                        if let Err(e) = apply(&file) {
                            log(&format!("{what} file changed but could not be used ({e}); left as it is"));
                        }
                    });
                }
            })
            .ok()?;
        Some(SettingsFileWatch { stop, thread: Some(thread) })
    }
}

impl Drop for SettingsFileWatch {
    fn drop(&mut self) {
        // SAFETY: signalling our own event.
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
