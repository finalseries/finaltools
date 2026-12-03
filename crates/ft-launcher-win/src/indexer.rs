//! Keeps the catalog current (REQ-26 to REQ-28, PERF-05). One thread owns the catalog builder, the directory
//! watches and the retry times; each scan runs on a worker thread of its own and is abandoned at its deadline.
//! Nothing runs on a timer while the window is hidden and every source is healthy.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ft_launcher_core::catalog::{CatalogBuilder, CatalogSnapshot, EntryKey, ScanOutcome, SourceId, SOURCES};
use windows::core::HSTRING;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_FAILED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::sources::{path_exists, recursive, scan, SourceDirs};
use crate::util::{guarded, log, take_co_string, Apartment};

/// PERF-05: the declared bound for every source.
pub const REFRESH_BOUND: Duration = Duration::from_secs(10);
/// A change signal starts this quiet period; the source is scanned when it ends.
const QUIET: Duration = Duration::from_millis(750);
/// A scan that has not finished by then counts as timed out (REQ-27).
const SCAN_DEADLINE: Duration = Duration::from_secs(5);
/// Retry times of a failed source, then the last one repeated, only while it stays failed.
const RETRY: [Duration; 4] = [Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(20), Duration::from_secs(60)];

pub enum ToIndexer {
    /// The window was summoned (or the program started): rescan the sources no signal covers if their last
    /// scan is older than the bound, and check that these user items still exist.
    Summoned { user_items: Vec<(EntryKey, String)> },
    /// Whether the window is shown; while shown, the sources no signal covers are kept within the bound.
    Shown(bool),
}

pub enum FromIndexer {
    Catalog(Arc<CatalogSnapshot>),
    UserItems(Vec<(EntryKey, bool)>),
}

pub struct Indexer {
    tx: Sender<ToIndexer>,
    wake: isize,
}

impl Indexer {
    pub fn send(&self, m: ToIndexer) {
        if self.tx.send(m).is_ok() {
            // SAFETY: the event handle lives as long as the process.
            unsafe {
                let _ = SetEvent(HANDLE(self.wake as *mut _));
            }
        }
    }
}

/// Starts the indexer. Results are sent back and announced with `msg` posted to `hwnd`.
pub fn spawn(dirs: SourceDirs, hwnd: isize, msg: u32) -> (Indexer, Receiver<FromIndexer>) {
    let (tx, rx) = channel::<ToIndexer>();
    let (out_tx, out_rx) = channel::<FromIndexer>();
    // SAFETY: an unnamed auto-reset event, kept for the life of the process.
    let wake = unsafe { CreateEventW(None, false, false, None) }.map(|h| h.0 as isize).unwrap_or(0);
    let _ = std::thread::Builder::new().name("indexer".into()).spawn(move || {
        let _apartment = Apartment::enter();
        let post = move |m: FromIndexer| {
            if out_tx.send(m).is_ok() {
                // SAFETY: posting to a window of this process.
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
                }
            }
        };
        let mut state = State::new(dirs);
        loop {
            if guarded("indexer", || state.turn(&rx, wake, &post)).is_none_or(|go_on| !go_on) {
                break;
            }
        }
    });
    (Indexer { tx, wake }, out_rx)
}

struct Watch {
    handle: HANDLE,
    source: SourceId,
}

struct SourceState {
    last_scan: Option<Instant>,
    /// Set by a change signal or a retry: scan when this time comes.
    due: Option<Instant>,
    failures: usize,
    watched: bool,
}

struct State {
    dirs: SourceDirs,
    builder: CatalogBuilder,
    sources: BTreeMap<SourceId, SourceState>,
    watches: Vec<Watch>,
    shown: bool,
    started: bool,
}

/// `%LOCALAPPDATA%\Packages`: a folder appears there when a packaged app is registered for this user. Its
/// changes are taken as a hint to rescan the packaged apps; the bound does not rely on it.
fn packages_folder() -> Option<PathBuf> {
    // SAFETY: the returned string is ours and freed by `take_co_string`.
    let base = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }.ok().map(|p| unsafe { take_co_string(p) })?;
    Some(PathBuf::from(base).join("Packages"))
}

fn watch(dir: &std::path::Path, subtree: bool, filter: FILE_NOTIFY_CHANGE) -> Option<HANDLE> {
    // SAFETY: the handle is closed in `Drop for State` or when replaced.
    unsafe { FindFirstChangeNotificationW(&HSTRING::from(dir.as_os_str()), subtree, filter) }.ok()
}

impl State {
    fn new(dirs: SourceDirs) -> State {
        let sources = SOURCES
            .iter()
            .map(|&s| (s, SourceState { last_scan: None, due: None, failures: 0, watched: false }))
            .collect();
        State { dirs, builder: CatalogBuilder::new(), sources, watches: Vec::new(), shown: false, started: false }
    }

    fn start(&mut self, post: &impl Fn(FromIndexer)) {
        self.started = true;
        for s in SOURCES {
            if !self.dirs.enabled(s) {
                // A source that is turned off counts as scanned and empty.
                self.builder.apply(s, ScanOutcome::Ok(Vec::new()));
                continue;
            }
            self.add_watch(s);
            self.scan(s);
            // Each source is searchable as soon as it is scanned (REQ-28).
            post(FromIndexer::Catalog(Arc::new(self.builder.build())));
        }
        // The last snapshot says every source has been scanned once, sources turned off included.
        post(FromIndexer::Catalog(Arc::new(self.builder.build())));
    }

    fn add_watch(&mut self, s: SourceId) {
        let all = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
        let handle = match s {
            SourceId::PackagedApps => packages_folder().and_then(|p| watch(&p, false, FILE_NOTIFY_CHANGE_DIR_NAME)),
            _ => self.dirs.folder(s).and_then(|d| watch(d, recursive(s), all)),
        };
        if let Some(handle) = handle {
            self.watches.push(Watch { handle, source: s });
            // The packaged apps' hint is not proven to fire on every change, so they stay unwatched.
            if s != SourceId::PackagedApps {
                if let Some(st) = self.sources.get_mut(&s) {
                    st.watched = true;
                }
            }
        }
    }

    /// One scan, on a worker thread, given up at the deadline.
    fn scan(&mut self, s: SourceId) {
        let dirs = self.dirs.clone();
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new().name("scan".into()).spawn(move || {
            let _apartment = Apartment::enter();
            let outcome = guarded("scan", || scan(s, &dirs)).unwrap_or(ScanOutcome::Failed);
            let _ = tx.send(outcome);
        });
        let outcome = match spawned {
            Ok(_) => rx.recv_timeout(SCAN_DEADLINE).unwrap_or(ScanOutcome::TimedOut),
            Err(_) => ScanOutcome::Failed,
        };
        let now = Instant::now();
        let failed = !matches!(outcome, ScanOutcome::Ok(_));
        if failed {
            log(&format!("scan of {s:?}: {outcome:?}"));
        }
        self.builder.apply(s, outcome);
        if let Some(st) = self.sources.get_mut(&s) {
            st.last_scan = Some(now);
            if failed {
                st.due = Some(now + RETRY[st.failures.min(RETRY.len() - 1)]);
                st.failures += 1;
            } else {
                st.due = None;
                st.failures = 0;
            }
        }
        if !failed && !self.watches.iter().any(|w| w.source == s) {
            // The folder may have been missing at start; watch it once it reads again.
            self.add_watch(s);
        }
    }

    /// Drops the watch at `index`; its source is rescanned after the quiet period and watched again once it
    /// reads.
    fn drop_watch(&mut self, index: usize) {
        let w = self.watches.remove(index);
        // SAFETY: closing a watch handle we own, once.
        unsafe {
            let _ = FindCloseChangeNotification(w.handle);
        }
        if let Some(st) = self.sources.get_mut(&w.source) {
            st.watched = false;
            st.due = Some(Instant::now() + QUIET);
        }
    }

    /// Sources no signal covers and whose last scan is older than the bound.
    fn stale_unwatched(&self, now: Instant) -> Vec<SourceId> {
        self.sources
            .iter()
            .filter(|(s, st)| self.dirs.enabled(**s) && !st.watched && st.last_scan.is_none_or(|t| now.duration_since(t) >= REFRESH_BOUND))
            .map(|(s, _)| *s)
            .collect()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let mut next = self.sources.values().filter_map(|st| st.due).min();
        if self.shown {
            let oldest = self
                .sources
                .iter()
                .filter(|(s, st)| self.dirs.enabled(**s) && !st.watched)
                .filter_map(|(_, st)| st.last_scan.map(|t| t + REFRESH_BOUND))
                .min();
            next = match (next, oldest) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        next
    }

    /// Waits for one signal, message or deadline and acts on it. `false` ends the thread.
    fn turn(&mut self, rx: &Receiver<ToIndexer>, wake: isize, post: &impl Fn(FromIndexer)) -> bool {
        if !self.started {
            self.start(post);
        }
        let mut handles: Vec<HANDLE> = vec![HANDLE(wake as *mut _)];
        handles.extend(self.watches.iter().map(|w| w.handle));
        let now = Instant::now();
        let timeout = self.next_deadline().map_or(u32::MAX, |d| d.saturating_duration_since(now).as_millis().min(u128::from(u32::MAX - 1)) as u32);
        // SAFETY: every handle in the list is open for the length of the wait.
        let r = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
        let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        let mut changed = Vec::new();
        if i == 0 {
            loop {
                match rx.try_recv() {
                    Ok(ToIndexer::Summoned { user_items }) => {
                        let checked = user_items.into_iter().map(|(k, p)| (k, path_exists(&p))).collect();
                        post(FromIndexer::UserItems(checked));
                        changed.extend(self.stale_unwatched(Instant::now()));
                    }
                    Ok(ToIndexer::Shown(v)) => self.shown = v,
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return false,
                }
            }
        } else if i < handles.len() {
            let w = &self.watches[i - 1];
            // SAFETY: re-arming a watch handle we own.
            let rearmed = unsafe { FindNextChangeNotification(w.handle) }.is_ok();
            let source = w.source;
            if rearmed {
                let due = Instant::now() + QUIET;
                if let Some(st) = self.sources.get_mut(&source) {
                    st.due = Some(st.due.map_or(due, |d| d.max(due)));
                }
            } else {
                // The folder went away: a dead watch would wake this thread without end.
                self.drop_watch(i - 1);
            }
        } else if r == WAIT_FAILED {
            log("waiting on the watches failed; dropping them");
            while !self.watches.is_empty() {
                self.drop_watch(0);
            }
        }
        let now = Instant::now();
        for (s, st) in &mut self.sources {
            if st.due.is_some_and(|d| d <= now) {
                st.due = None;
                changed.push(*s);
            }
        }
        if self.shown {
            changed.extend(self.stale_unwatched(now));
        }
        changed.sort();
        changed.dedup();
        for s in &changed {
            self.scan(*s);
        }
        if !changed.is_empty() {
            post(FromIndexer::Catalog(Arc::new(self.builder.build())));
        }
        true
    }
}

impl Drop for State {
    fn drop(&mut self) {
        for w in &self.watches {
            // SAFETY: closing watch handles we own, once.
            unsafe {
                let _ = FindCloseChangeNotification(w.handle);
            }
        }
    }
}
