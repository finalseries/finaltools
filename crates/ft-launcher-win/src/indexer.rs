//! Keeps the catalog current (REQ-26 to REQ-28, PERF-05). One thread owns the catalog builder, the change
//! watches and the deadlines, and never calls anything that can block on a drive: every scan, folder lookup,
//! watch creation and existence check runs on a worker thread of its own and reports back through a channel.
//! Nothing runs on a timer while the window is hidden and every source is healthy.
//!
//! The refresh guarantee (PERF-05), from a change to the entry being searchable while the window is shown:
//! - a watched folder is scanned once its changes have been quiet for `quiet`, and never later than
//!   `quiet_cap` after the first change of a burst;
//! - a source without a reliable signal (the packaged apps) is scanned again `shown_rescan` after its last scan
//!   started while the window is shown, and at a summon when its last scan started longer ago than that;
//! - each source's result is published as soon as its scan finishes, sources scan in parallel, and a source
//!   has at most one scan running.
//!
//! `shown_rescan` is the bound minus the longest a scan may take (`WORST_SCAN`, which is also the scan
//! deadline), so a scan that starts by then has finished, or timed out, within the bound; a watched folder is
//! scanned by `quiet_cap` after its first change, well inside the bound.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ft_launcher_core::catalog::{CatalogBuilder, CatalogSnapshot, EntryKey, ScanOutcome, SourceId, SOURCES};
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_FAILED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::sources::{path_exists, recursive, scan_folder, scan_packaged, Folder, SourceDirs};
use crate::util::{guarded, log, take_co_string, Apartment};

/// The timing of the refresh. `Default` is what the launcher uses; tests shorten it.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// PERF-05: the declared bound for every source.
    pub bound: Duration,
    /// A change starts this quiet period; the source is scanned when it ends.
    pub quiet: Duration,
    /// However long a burst of changes goes on, the scan starts at most this long after its first change.
    pub quiet_cap: Duration,
    /// While shown, a source without a reliable signal is scanned again this long after its last scan started.
    pub shown_rescan: Duration,
    /// A scan that has not finished by then counts as timed out (REQ-27); it is not started again until its
    /// worker has returned.
    pub scan_deadline: Duration,
    /// Retry times of a failed source, then the last one repeated, only while it stays failed.
    pub retry: [Duration; 4],
}

/// The longest a scan may take: the slowest one measured on the development machine was 4.24 s (the packaged
/// apps, see design.md), and a scan that runs longer than this counts as timed out (REQ-27).
pub const WORST_SCAN: Duration = Duration::from_secs(5);

impl Default for Timing {
    fn default() -> Timing {
        let bound = REFRESH_BOUND;
        Timing {
            bound,
            quiet: Duration::from_millis(750),
            quiet_cap: Duration::from_secs(2),
            shown_rescan: bound - WORST_SCAN,
            scan_deadline: WORST_SCAN,
            retry: [Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(20), Duration::from_secs(60)],
        }
    }
}

/// PERF-05: the declared bound for every source.
pub const REFRESH_BOUND: Duration = Duration::from_secs(10);

/// A directory change watch, closed when dropped.
pub struct OwnedWatch(HANDLE);

// SAFETY: a change-notification handle may be waited on and closed from any thread of the process.
unsafe impl Send for OwnedWatch {}

impl OwnedWatch {
    /// A watch on `dir`; `None` when it cannot be made. Can block on a slow drive: call it on a worker.
    pub fn new(dir: &std::path::Path, subtree: bool, filter: FILE_NOTIFY_CHANGE) -> Option<OwnedWatch> {
        // SAFETY: the handle is owned by the returned value and closed in its `drop`.
        unsafe { FindFirstChangeNotificationW(&HSTRING::from(dir.as_os_str()), subtree, filter) }.ok().map(OwnedWatch)
    }
}

impl OwnedWatch {
    pub fn handle(&self) -> HANDLE {
        self.0
    }

    /// Arms the watch for the next change; `false` when the folder can no longer be watched.
    pub fn rearm(&self) -> bool {
        // SAFETY: re-arming a watch handle we own.
        unsafe { FindNextChangeNotification(self.0) }.is_ok()
    }
}

impl Drop for OwnedWatch {
    fn drop(&mut self) {
        // SAFETY: closing a watch handle we own, once.
        unsafe {
            let _ = FindCloseChangeNotification(self.0);
        }
    }
}

/// What one scan worker brings back.
pub struct Scanned {
    pub outcome: ScanOutcome,
    /// A new watch, when one was asked for and could be made.
    pub watch: Option<OwnedWatch>,
    /// Whether that watch reliably reports every change of the source. A hint watch only makes the next scan
    /// come sooner; the source keeps its timed rescans.
    pub watch_covers: bool,
}

/// The work done on worker threads. Every call but `build` may block; none of those runs on the indexer thread.
pub trait Scanner: Send + Sync + 'static {
    fn enabled(&self, source: SourceId) -> bool;
    /// One scan, and a new change watch for the source when `want_watch`.
    fn scan(&self, source: SourceId, want_watch: bool) -> Scanned;
    /// Whether a user item's path exists (REQ-32).
    fn exists(&self, path: &str) -> bool;
    /// Makes the catalog from the scans so far, on the indexer thread. A test replaces it to make a build fail.
    fn build(&self, builder: &CatalogBuilder) -> CatalogSnapshot {
        builder.build()
    }
}

/// The sources of this machine (or the folders a test build injects).
pub struct SystemScanner(pub SourceDirs);

/// `%LOCALAPPDATA%\Packages`: a folder appears there when a packaged app is registered for this user. Its
/// changes are taken as a hint to rescan the packaged apps; the bound does not rely on it.
fn packages_folder() -> Option<PathBuf> {
    // SAFETY: the returned string is ours and freed by `take_co_string`.
    let base = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }.ok().map(|p| unsafe { take_co_string(p) })?;
    Some(PathBuf::from(base).join("Packages"))
}

impl Scanner for SystemScanner {
    fn enabled(&self, source: SourceId) -> bool {
        self.0.enabled(source)
    }

    fn scan(&self, source: SourceId, want_watch: bool) -> Scanned {
        let _apartment = Apartment::enter();
        if source == SourceId::PackagedApps {
            let watch = if want_watch { packages_folder().and_then(|p| OwnedWatch::new(&p, false, FILE_NOTIFY_CHANGE_DIR_NAME)) } else { None };
            return Scanned { outcome: scan_packaged(), watch, watch_covers: false };
        }
        let folder = self.0.folder(source);
        if *folder == Folder::Off {
            return Scanned { outcome: ScanOutcome::Ok(Vec::new()), watch: None, watch_covers: false };
        }
        // A failed lookup of a known folder is a failed scan, tried again (REQ-27).
        let Some(dir) = folder.resolve() else {
            return Scanned { outcome: ScanOutcome::Failed, watch: None, watch_covers: false };
        };
        let all = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
        // The watch is made before the scan, so a change during the scan is not missed.
        let watch = if want_watch { OwnedWatch::new(&dir, recursive(source), all) } else { None };
        Scanned { outcome: scan_folder(source, &dir, recursive(source)), watch, watch_covers: true }
    }

    fn exists(&self, path: &str) -> bool {
        path_exists(path)
    }
}

pub enum ToIndexer {
    /// The window was summoned (or the program started): rescan the sources no signal covers if their last
    /// scan is older than the rescan time, and check that these user items still exist.
    Summoned { user_items: Vec<(EntryKey, String)> },
    /// Whether the window is shown; while shown, the sources no signal covers are kept within the bound.
    Shown(bool),
}

pub enum FromIndexer {
    Catalog(Arc<CatalogSnapshot>),
    UserItems(Vec<(EntryKey, bool)>),
}

enum Msg {
    App(ToIndexer),
    Scanned { source: SourceId, started: Instant, done: Scanned },
    Checked(Vec<(EntryKey, bool)>),
    Stop,
}

/// An auto-reset event shared by everything that wakes the indexer; closed when the last holder lets go.
struct Wake(HANDLE);

// SAFETY: an event handle may be signalled and closed from any thread of the process.
unsafe impl Send for Wake {}
// SAFETY: as above; signalling is thread-safe.
unsafe impl Sync for Wake {}

impl Wake {
    fn new() -> Option<Wake> {
        // SAFETY: an unnamed auto-reset event, owned by the returned value.
        unsafe { CreateEventW(None, false, false, None) }.ok().map(Wake)
    }
    fn signal(&self) {
        // SAFETY: the handle stays open while `self` lives.
        unsafe {
            let _ = SetEvent(self.0);
        }
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        // SAFETY: closing the event we own, once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Clone)]
struct Mailbox {
    tx: Sender<Msg>,
    wake: Arc<Wake>,
}

impl Mailbox {
    fn send(&self, m: Msg) {
        if self.tx.send(m).is_ok() {
            self.wake.signal();
        }
    }
}

/// The app's handle on the indexer. Dropping it stops the indexer thread and waits for it.
pub struct Indexer {
    mailbox: Option<Mailbox>,
    thread: Option<JoinHandle<()>>,
}

impl Indexer {
    pub fn send(&self, m: ToIndexer) {
        if let Some(mb) = &self.mailbox {
            mb.send(Msg::App(m));
        }
    }
}

impl Drop for Indexer {
    fn drop(&mut self) {
        if let Some(mb) = self.mailbox.take() {
            mb.send(Msg::Stop);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts the indexer on this machine's sources. Results are sent back and announced with `msg` posted to
/// `hwnd`.
pub fn spawn(dirs: SourceDirs, hwnd: isize, msg: u32) -> (Indexer, Receiver<FromIndexer>) {
    spawn_with(Arc::new(SystemScanner(dirs)), Timing::default(), hwnd, msg)
}

/// Starts the indexer with any scanner and timing.
pub fn spawn_with(scanner: Arc<dyn Scanner>, timing: Timing, hwnd: isize, msg: u32) -> (Indexer, Receiver<FromIndexer>) {
    let (out_tx, out_rx) = channel::<FromIndexer>();
    let post = move |m: FromIndexer| {
        if out_tx.send(m).is_ok() {
            // SAFETY: posting to a window of this process (or to nothing when `hwnd` is 0).
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    };
    let Some(wake) = Wake::new() else {
        // Without its event the indexer cannot wait for anything: every source counts as failed.
        log("indexer: the wake event could not be created; every source is failed");
        let mut builder = CatalogBuilder::new();
        for s in SOURCES {
            let _ = builder.apply(s, if scanner.enabled(s) { ScanOutcome::Failed } else { ScanOutcome::Ok(Vec::new()) });
        }
        post(FromIndexer::Catalog(Arc::new(scanner.build(&builder))));
        return (Indexer { mailbox: None, thread: None }, out_rx);
    };
    let (tx, rx) = channel::<Msg>();
    let mailbox = Mailbox { tx, wake: Arc::new(wake) };
    let inner = mailbox.clone();
    let thread = std::thread::Builder::new().name("indexer".into()).spawn(move || {
        let mut state = State::new(scanner, timing, inner);
        // Each job inside a turn is contained where it runs. A panic anywhere else in a turn is contained here
        // too: the thread goes on, after a pause on its wake event alone so that a panic that repeats cannot
        // spin it.
        loop {
            match guarded("indexer", || state.turn(&rx, &post)) {
                Some(true) => {}
                Some(false) => break,
                None => state.backoff = Some(state.backoff.map_or(Duration::from_secs(1), |b| (b * 2).min(Duration::from_secs(60)))),
            }
        }
    });
    match thread {
        Ok(t) => (Indexer { mailbox: Some(mailbox), thread: Some(t) }, out_rx),
        Err(e) => {
            log(&format!("indexer: thread could not start: {e}"));
            (Indexer { mailbox: None, thread: None }, out_rx)
        }
    }
}

struct Run {
    started: Instant,
    timed_out: bool,
}

#[derive(Default)]
struct SourceState {
    /// When the last finished scan started: what the catalog holds is at least that recent.
    last_scan: Option<Instant>,
    /// Scan when this time comes.
    due: Option<Instant>,
    /// The first change of the current burst.
    burst: Option<Instant>,
    failures: usize,
    running: Option<Run>,
    watch: Option<OwnedWatch>,
    /// The watch reports every change of the source.
    covered: bool,
}

struct State {
    scanner: Arc<dyn Scanner>,
    timing: Timing,
    mailbox: Mailbox,
    builder: CatalogBuilder,
    sources: BTreeMap<SourceId, SourceState>,
    shown: bool,
    started: bool,
    checking: bool,
    check_next: Option<Vec<(EntryKey, String)>>,
    /// After a failed wait: wait on the wake event alone this long, doubling up to a minute.
    backoff: Option<Duration>,
    /// The last build panicked, so the catalog sent last is older than what the builder holds.
    unpublished: bool,
}

impl State {
    fn new(scanner: Arc<dyn Scanner>, timing: Timing, mailbox: Mailbox) -> State {
        State {
            scanner,
            timing,
            mailbox,
            builder: CatalogBuilder::new(),
            sources: SOURCES.iter().map(|&s| (s, SourceState::default())).collect(),
            shown: false,
            started: false,
            checking: false,
            check_next: None,
            backoff: None,
            unpublished: false,
        }
    }

    /// Sends the catalog. A build that panics sends nothing, so the last good catalog stays in place; the next
    /// scan builds again.
    fn publish(&mut self, post: &impl Fn(FromIndexer)) {
        match guarded("catalog build", || self.scanner.build(&self.builder)) {
            Some(catalog) => {
                self.unpublished = false;
                post(FromIndexer::Catalog(Arc::new(catalog)));
            }
            None => self.unpublished = true,
        }
    }

    /// Sends the catalog when a scan changed what it holds, or when the last build failed. A rescan that
    /// finds everything as it was sends nothing, so the window does no work for it.
    fn publish_if(&mut self, changed: bool, post: &impl Fn(FromIndexer)) {
        if changed || self.unpublished {
            self.publish(post);
        }
    }

    fn start(&mut self, now: Instant, post: &impl Fn(FromIndexer)) {
        self.started = true;
        for s in SOURCES {
            if self.scanner.enabled(s) {
                self.state(s).due = Some(now);
            } else {
                // A source that is turned off counts as scanned and empty.
                let _ = self.builder.apply(s, ScanOutcome::Ok(Vec::new()));
            }
        }
        self.publish(post);
    }

    fn state(&mut self, s: SourceId) -> &mut SourceState {
        self.sources.get_mut(&s).expect("every source has a state")
    }

    /// Starts a scan worker for `s` unless one is still running.
    fn launch_scan(&mut self, s: SourceId, now: Instant) {
        let st = self.state(s);
        if st.running.is_some() {
            return;
        }
        st.due = None;
        st.burst = None;
        let want_watch = st.watch.is_none();
        st.running = Some(Run { started: now, timed_out: false });
        let scanner = self.scanner.clone();
        let mailbox = self.mailbox.clone();
        let spawned = std::thread::Builder::new().name("scan".into()).spawn(move || {
            let done = guarded("scan", || scanner.scan(s, want_watch)).unwrap_or(Scanned { outcome: ScanOutcome::Failed, watch: None, watch_covers: false });
            mailbox.send(Msg::Scanned { source: s, started: now, done });
        });
        if spawned.is_err() {
            log(&format!("scan of {s:?}: worker could not start"));
            let first_retry = self.timing.retry[0];
            let st = self.state(s);
            st.running = None;
            st.due = Some(now + first_retry);
        }
    }

    fn finish_scan(&mut self, s: SourceId, started: Instant, done: Scanned, post: &impl Fn(FromIndexer)) {
        let retry = self.timing.retry;
        let now = Instant::now();
        let st = self.state(s);
        let was_timed_out = st.running.as_ref().is_some_and(|r| r.timed_out);
        st.running = None;
        if let Some(w) = done.watch {
            st.watch = Some(w);
            st.covered = done.watch_covers;
        }
        let failed = matches!(done.outcome, ScanOutcome::Failed | ScanOutcome::TimedOut);
        if done.outcome.needs_retry() {
            log(&format!("scan of {s:?}: {:?}", outcome_name(&done.outcome)));
            st.due = Some(st.due.map_or(now + retry[st.failures.min(retry.len() - 1)], |d| d.min(now + retry[st.failures.min(retry.len() - 1)])));
            st.failures += 1;
        } else {
            st.failures = 0;
        }
        if !failed {
            st.last_scan = Some(started);
        }
        // A late result is still the newest look at the source, so it is used; a late failure was already
        // counted when the scan timed out.
        if !(failed && was_timed_out) {
            let changed = self.builder.apply(s, done.outcome);
            self.publish_if(changed, post);
        }
    }

    fn check_user_items(&mut self, items: Vec<(EntryKey, String)>) {
        if self.checking {
            self.check_next = Some(items);
            return;
        }
        self.checking = true;
        let scanner = self.scanner.clone();
        let mailbox = self.mailbox.clone();
        let spawned = std::thread::Builder::new().name("check".into()).spawn(move || {
            let checked = guarded("check", || items.into_iter().map(|(k, p)| (k, scanner.exists(&p))).collect()).unwrap_or_default();
            mailbox.send(Msg::Checked(checked));
        });
        if spawned.is_err() {
            self.checking = false;
        }
    }

    /// Unwatched sources whose last scan started at least `age` ago.
    fn stale_unwatched(&self, now: Instant, age: Duration) -> Vec<SourceId> {
        self.sources
            .iter()
            .filter(|(s, st)| self.scanner.enabled(**s) && !st.covered && st.last_scan.is_none_or(|t| now.duration_since(t) >= age))
            .map(|(s, _)| *s)
            .collect()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut take = |t: Instant| next = Some(next.map_or(t, |n| n.min(t)));
        for (s, st) in &self.sources {
            match &st.running {
                Some(r) if !r.timed_out => take(r.started + self.timing.scan_deadline),
                Some(_) => {}
                None => {
                    if let Some(d) = st.due {
                        take(d);
                    }
                    if self.shown && self.scanner.enabled(*s) && !st.covered {
                        if let Some(t) = st.last_scan {
                            take(t + self.timing.shown_rescan);
                        }
                    }
                }
            }
        }
        next
    }

    fn drop_watch(&mut self, s: SourceId, now: Instant) {
        let quiet = self.timing.quiet;
        let st = self.state(s);
        st.watch = None;
        st.covered = false;
        st.due = Some(st.due.map_or(now + quiet, |d| d.min(now + quiet)));
    }

    /// Waits for one signal, message or deadline and acts on it. `false` ends the thread.
    fn turn(&mut self, rx: &Receiver<Msg>, post: &impl Fn(FromIndexer)) -> bool {
        if !self.started {
            self.start(Instant::now(), post);
        }
        let wake = self.mailbox.wake.0;
        let now = Instant::now();
        let timeout = self.next_deadline().map_or(u32::MAX, |d| d.saturating_duration_since(now).as_millis().min(u128::from(u32::MAX - 1)) as u32);
        let watched: Vec<SourceId> = self.sources.iter().filter(|(_, st)| st.watch.is_some()).map(|(s, _)| *s).collect();
        let mut handles: Vec<HANDLE> = vec![wake];
        if let Some(backoff) = self.backoff {
            // After a failed wait, the watches are gone; wait on the wake event alone for a while.
            let ms = (backoff.as_millis() as u32).min(timeout);
            // SAFETY: the wake event is open while `self.mailbox` lives.
            unsafe {
                let _ = WaitForSingleObject(wake, ms);
            }
            self.backoff = None;
        } else {
            handles.extend(watched.iter().filter_map(|s| self.sources[s].watch.as_ref().map(|w| w.0)));
            // SAFETY: every handle in the list is open for the length of the wait.
            let r = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
            let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if r == WAIT_FAILED {
                log("indexer: waiting failed; dropping the watches and backing off");
                let now = Instant::now();
                for s in watched {
                    self.drop_watch(s, now);
                }
                self.backoff = Some(self.backoff.map_or(Duration::from_secs(1), |b| (b * 2).min(Duration::from_secs(60))));
                return true;
            } else if i > 0 && i < handles.len() {
                let s = watched[i - 1];
                let h = handles[i];
                let now = Instant::now();
                // SAFETY: re-arming a watch handle we own.
                if unsafe { FindNextChangeNotification(h) }.is_ok() {
                    let (quiet, cap) = (self.timing.quiet, self.timing.quiet_cap);
                    let st = self.state(s);
                    let first = *st.burst.get_or_insert(now);
                    let due = (now + quiet).min(first + cap);
                    st.due = Some(st.due.map_or(due, |d| d.max(due).min(first + cap)));
                } else {
                    // The folder went away: a dead watch would wake this thread without end.
                    self.drop_watch(s, now);
                }
            }
        }
        loop {
            match rx.try_recv() {
                Ok(Msg::Stop) => return false,
                // One message is one job: a panic while handling it is logged and the next one is handled.
                Ok(m) => {
                    let _ = guarded("indexer job", || self.handle(m, post));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return false,
            }
        }
        let now = Instant::now();
        let (deadline, retry) = (self.timing.scan_deadline, self.timing.retry);
        let mut timed_out = Vec::new();
        for (s, st) in &mut self.sources {
            if let Some(r) = &mut st.running {
                if !r.timed_out && now >= r.started + deadline {
                    r.timed_out = true;
                    st.due = Some(now + retry[st.failures.min(retry.len() - 1)]);
                    st.failures += 1;
                    timed_out.push(*s);
                }
            }
        }
        let mut changed = false;
        for s in &timed_out {
            log(&format!("scan of {s:?}: timed out; its worker is left to finish"));
            changed |= self.builder.apply(*s, ScanOutcome::TimedOut);
        }
        if !timed_out.is_empty() {
            self.publish_if(changed, post);
        }
        let mut start = Vec::new();
        for (s, st) in &self.sources {
            if st.running.is_none() && st.due.is_some_and(|d| d <= now) {
                start.push(*s);
            }
        }
        if self.shown {
            start.extend(self.stale_unwatched(now, self.timing.shown_rescan));
        }
        start.sort();
        start.dedup();
        for s in start {
            let _ = guarded("scan start", || {
                if self.scanner.enabled(s) {
                    self.launch_scan(s, now);
                }
            });
        }
        true
    }

    fn handle(&mut self, m: Msg, post: &impl Fn(FromIndexer)) {
        match m {
            Msg::App(ToIndexer::Summoned { user_items }) => {
                self.check_user_items(user_items);
                let now = Instant::now();
                for s in self.stale_unwatched(now, self.timing.shown_rescan) {
                    self.state(s).due = Some(now);
                }
            }
            Msg::App(ToIndexer::Shown(v)) => self.shown = v,
            Msg::Scanned { source, started, done } => self.finish_scan(source, started, done, post),
            Msg::Checked(list) => {
                self.checking = false;
                post(FromIndexer::UserItems(list));
                if let Some(next) = self.check_next.take() {
                    self.check_user_items(next);
                }
            }
            Msg::Stop => {}
        }
    }
}

fn outcome_name(o: &ScanOutcome) -> String {
    match o {
        ScanOutcome::Ok(items) => format!("ok, {} items", items.len()),
        ScanOutcome::Partial { items, unreadable } => format!("partial, {} items, unreadable {unreadable:?}", items.len()),
        ScanOutcome::Failed => "failed".into(),
        ScanOutcome::TimedOut => "timed out".into(),
    }
}
