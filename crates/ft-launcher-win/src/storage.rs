//! The data folder: settings and user data files, and the clipboard history's and the actions' settings, which this crate only reads. A file that does not parse is set aside under another
//! name, never deleted, and the program starts from defaults; a file that exists but cannot be read is never
//! replaced either. Writes go through a temporary file and an atomic replace, on a writer thread that holds at
//! most the newest snapshot of each file and tries a failed write again.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ft_launcher_core::persist::{
    decode_settings, decode_user_data, encode_settings, encode_user_data, LoadError, SETTINGS_FILE, USER_DATA_FILE,
};
use ft_actions_core::settings::{self as actions, ActionSettings};
use ft_clip_core::settings::{self as clip, ClipSettings};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;
use ft_win_common::files::write_replace;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::util::{guarded, log, take_co_string};

pub use ft_win_common::files::set_aside;

/// `%LOCALAPPDATA%\FinalTools\launcher`.
pub fn default_data_dir() -> PathBuf {
    // SAFETY: the returned string is owned by us and freed by `take_co_string`.
    let base = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }
        .map(|p| unsafe { take_co_string(p) })
        .unwrap_or_default();
    PathBuf::from(base).join("FinalTools").join("launcher")
}

/// The newest contents not yet on disk, one per file, for the writer thread.
#[derive(Clone)]
enum Snapshot {
    Settings(Settings),
    UserData(UserData),
}

impl Snapshot {
    fn encode(&self) -> String {
        match self {
            Snapshot::Settings(s) => encode_settings(s),
            Snapshot::UserData(u) => encode_user_data(u),
        }
    }
}

#[derive(Default)]
struct Pending {
    /// At most one snapshot per file: a newer save replaces the one waiting.
    files: BTreeMap<&'static str, Snapshot>,
    /// Files that exist but could not be read or set aside at start: before the first write over one, it is
    /// set aside under another name, so data that could not be read is never replaced.
    protect: BTreeSet<&'static str>,
    stop: bool,
    /// The writer holds a batch it has not finished.
    busy: bool,
    /// A flush waits: a writer in back-off tries again now.
    hurry: bool,
    /// The writer stopped with a save it could not write: no flush succeeds after it.
    lost: bool,
    /// The files this run wrote since a flush last forced them to disk, each with the number of its last write.
    unsynced: BTreeMap<&'static str, u64>,
    /// Writes so far.
    writes: u64,
}

impl Pending {
    /// Every save made so far is written, none is being written, and none was lost.
    fn written(&self) -> bool {
        self.files.is_empty() && !self.busy && !self.lost
    }

    /// `name` was written: the next flush forces it to disk.
    fn wrote(&mut self, name: &'static str) {
        self.writes += 1;
        self.unsynced.insert(name, self.writes);
    }
}

struct Shared {
    /// The data folder, whose files a flush puts on disk.
    dir: PathBuf,
    /// A helper forcing files to disk is alive; at most one is.
    syncing: AtomicBool,
    pending: Mutex<Pending>,
    wake: Condvar,
    /// Signalled whenever the writer finishes a batch.
    written: Condvar,
}

/// After a failed write, the writer tries again after this long, doubling up to `RETRY_MAX`.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);

pub struct Store {
    dir: PathBuf,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Store {
    pub fn open(dir: &Path) -> io::Result<Store> {
        std::fs::create_dir_all(dir)?;
        let shared = Arc::new(Shared {
            dir: dir.to_path_buf(),
            syncing: AtomicBool::new(false),
            pending: Mutex::new(Pending::default()),
            wake: Condvar::new(),
            written: Condvar::new(),
        });
        let inner = shared.clone();
        let folder = dir.to_path_buf();
        let thread = std::thread::Builder::new().name("writer".into()).spawn(move || writer(&folder, &inner))?;
        Ok(Store { dir: dir.to_path_buf(), shared, thread: Some(thread) })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn load_settings(&self) -> Settings {
        self.load_file(SETTINGS_FILE, decode_settings)
    }

    pub fn load_user_data(&self) -> UserData {
        self.load_file(USER_DATA_FILE, decode_user_data)
    }

    /// The clipboard history's settings, `clipboard.json` (02's REQ-297). The launcher never writes this file; one
    /// that does not parse, or holds a value out of its range, is set aside like the others.
    pub fn load_clip_settings(&self) -> ClipSettings {
        load(&self.dir.join(clip::FILE), |t| {
            clip::decode(t).map_err(|e| {
                log(&format!("clipboard settings: {e:?}"));
                match e {
                    clip::LoadError::Version(v) => LoadError::Version(v),
                    clip::LoadError::Unreadable | clip::LoadError::OutOfRange(_) => LoadError::Unreadable,
                }
            })
        })
        .0
    }

    /// 03's settings, `actions.json` (spec 2.8). The launcher never writes this file; one that cannot be used is
    /// set aside like the others.
    pub fn load_action_settings(&self) -> ActionSettings {
        load(&self.dir.join(actions::FILE), |t| {
            actions::decode(t).map_err(|e| {
                log(&format!("action settings: {e:?}"));
                match e {
                    actions::LoadError::Version(v) => LoadError::Version(v),
                    _ => LoadError::Unreadable,
                }
            })
        })
        .0
    }

    pub fn save_settings(&self, s: &Settings) {
        self.write(SETTINGS_FILE, Snapshot::Settings(s.clone()));
    }

    pub fn save_user_data(&self, u: &UserData) {
        self.write(USER_DATA_FILE, Snapshot::UserData(u.clone()));
    }

    /// Waits until every save made so far is on disk, at most `within`; see [`Flusher::flush`].
    pub fn flush(&self, within: Duration) -> bool {
        self.flusher().flush(within)
    }

    /// A handle that flushes this store from any thread.
    pub fn flusher(&self) -> Flusher {
        Flusher(self.shared.clone())
    }

    fn write(&self, name: &'static str, snapshot: Snapshot) {
        if let Ok(mut p) = self.shared.pending.lock() {
            p.files.insert(name, snapshot);
            self.shared.wake.notify_one();
        }
    }

    fn load_file<T: Default>(&self, name: &'static str, decode: fn(&str) -> Result<T, LoadError>) -> T {
        let (value, protect) = load(&self.dir.join(name), decode);
        if protect {
            if let Ok(mut p) = self.shared.pending.lock() {
                p.protect.insert(name);
            }
        }
        value
    }
}

impl Drop for Store {
    /// Finishes every pending write, trying a failed one once more.
    fn drop(&mut self) {
        if let Ok(mut p) = self.shared.pending.lock() {
            p.stop = true;
            self.shared.wake.notify_one();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Flushes a store from another thread: an action that ends the Windows session waits for the data first (03).
#[derive(Clone)]
pub struct Flusher(Arc<Shared>);

impl Flusher {
    /// Waits until every save made so far is on disk, at most `within`; whether it is. A writer waiting to try a
    /// failed write again tries at once. Once nothing waits, the files this run wrote since they were last forced
    /// are forced to disk, out of the system's cache; with none, nothing is opened. An error forcing one of them, or
    /// the deadline (fixed at the start) passing before they are forced, is a failed flush. A save that a stopped
    /// writer could not write fails every flush after it.
    pub fn flush(&self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        let shared = &self.0;
        let Ok(mut p) = shared.pending.lock() else { return false };
        if !p.written() {
            p.hurry = true;
            shared.wake.notify_one();
            let left = deadline.saturating_duration_since(Instant::now());
            match shared.written.wait_timeout_while(p, left, |p| !p.lost && (!p.files.is_empty() || p.busy)) {
                Ok((g, _)) if g.written() => p = g,
                _ => return false,
            }
        }
        let unsynced = p.unsynced.clone();
        drop(p);
        if unsynced.is_empty() {
            return Instant::now() <= deadline;
        }
        if !on_disk(shared, unsynced.keys().copied().collect(), deadline) {
            return false;
        }
        // Forced: what was not written again meanwhile is on disk.
        if let Ok(mut p) = shared.pending.lock() {
            p.unsynced.retain(|name, n| unsynced.get(name) != Some(n));
        }
        true
    }
}

/// Forces `names` to disk on a helper thread, so a slow disk costs the caller at most until `deadline`. At most one
/// helper is alive: while an earlier one is stuck in the file system, this fails at once instead of starting another.
fn on_disk(shared: &Arc<Shared>, names: Vec<&'static str>, deadline: Instant) -> bool {
    if shared.syncing.swap(true, Ordering::AcqRel) {
        log("data not forced to disk: an earlier attempt is still running");
        return false;
    }
    let (done, outcome) = mpsc::channel();
    let helper = shared.clone();
    let spawned = std::thread::Builder::new().name("sync".into()).spawn(move || {
        let forced = guarded("sync", || sync_files(&helper.dir, &names, sync_folder)).unwrap_or_else(|| Err(io::Error::other("the sync panicked")));
        let finished = Instant::now();
        helper.syncing.store(false, Ordering::Release);
        let _ = done.send((forced, finished));
    });
    if spawned.is_err() {
        shared.syncing.store(false, Ordering::Release);
        log("data not forced to disk: no thread for it");
        return false;
    }
    match outcome.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok((forced, finished)) => in_time(forced, finished, deadline),
        Err(_) => {
            log("data not forced to disk in time");
            false
        }
    }
}

/// Whether a force counts: it succeeded, and finished by the deadline.
fn in_time(forced: io::Result<()>, finished: Instant, deadline: Instant) -> bool {
    match forced {
        Ok(()) if finished <= deadline => true,
        Ok(()) => {
            log("data forced to disk after the deadline");
            false
        }
        Err(e) => {
            log(&format!("data not forced to disk: {:?}", e.kind()));
            false
        }
    }
}

/// Forces each of `names`, which this run wrote, to disk: an error is a failed force. Then the folder, through
/// `folder`, at best effort: forcing the renamed file itself is what the operator's decision asks for, sign out,
/// restart and shut down then go through the system's own orderly shutdown, and a folder cannot be opened for
/// writing, or forced, on every file system and share. A folder error is logged by its kind only.
fn sync_files(dir: &Path, names: &[&'static str], folder: fn(&Path) -> io::Result<()>) -> io::Result<()> {
    for name in names {
        std::fs::OpenOptions::new().write(true).open(dir.join(name))?.sync_all()?;
    }
    if !names.is_empty() {
        if let Err(e) = folder(dir) {
            log(&format!("data folder not forced to disk: {:?}", e.kind()));
        }
    }
    Ok(())
}

/// Forces the folder's entries, the names the replaces changed, to disk.
fn sync_folder(dir: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    std::fs::OpenOptions::new().write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(dir)?.sync_all()
}

/// Writes one file; a protected file is set aside first.
fn write_one(dir: &Path, name: &str, text: &str, protected: bool) -> io::Result<()> {
    let path = dir.join(name);
    if protected && path.exists() {
        let aside = set_aside(&path);
        if aside == path {
            return Err(io::Error::other("the unreadable file could not be set aside"));
        }
        log(&format!("{} was set aside as {} before the first save", path.display(), aside.display()));
    }
    write_replace(&path, text)
}

fn writer(dir: &Path, shared: &Shared) {
    let mut retry: Option<Duration> = None;
    loop {
        let (batch, protect, stop) = {
            let Ok(mut p) = shared.pending.lock() else { return };
            while p.files.is_empty() && !p.stop {
                p = match shared.wake.wait(p) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            p.busy = true;
            p.hurry = false;
            (std::mem::take(&mut p.files), p.protect.clone(), p.stop)
        };
        let mut failed = Vec::new();
        for (name, snapshot) in batch {
            // One file is one job: a panic while writing it counts as a failed write, kept to try again.
            match guarded("write", || write_one(dir, name, &snapshot.encode(), protect.contains(name))).unwrap_or_else(|| Err(io::Error::other("the write panicked"))) {
                Ok(()) => {
                    if let Ok(mut p) = shared.pending.lock() {
                        p.protect.remove(name);
                        p.wrote(name);
                    }
                }
                Err(e) => {
                    log(&format!("write {name} failed: {e}; kept to try again"));
                    failed.push((name, snapshot));
                }
            }
        }
        let last_try = stop && !failed.is_empty();
        if let Ok(mut p) = shared.pending.lock() {
            for (name, snapshot) in failed.iter().cloned() {
                // A newer snapshot saved meanwhile wins.
                p.files.entry(name).or_insert(snapshot);
            }
            // At shutdown with a failed write, the writer is still busy: the last try comes next.
            if !last_try {
                p.busy = false;
                shared.written.notify_all();
            }
        }
        if stop {
            if last_try {
                // At shutdown: one more try of whatever is still pending, still busy, so no flush sees it idle.
                let (last, protect) = shared
                    .pending
                    .lock()
                    .map(|mut p| (std::mem::take(&mut p.files), p.protect.clone()))
                    .unwrap_or_default();
                let mut lost = false;
                let mut wrote = Vec::new();
                for (name, snapshot) in last {
                    let written = guarded("write", || write_one(dir, name, &snapshot.encode(), protect.contains(name)));
                    match written.unwrap_or_else(|| Err(io::Error::other("the write panicked"))) {
                        Ok(()) => wrote.push(name),
                        Err(e) => {
                            log(&format!("write {name} failed at shutdown: {e}; the change is lost"));
                            lost = true;
                        }
                    }
                }
                if let Ok(mut p) = shared.pending.lock() {
                    for name in wrote {
                        p.wrote(name);
                    }
                    p.lost |= lost;
                    p.busy = false;
                    shared.written.notify_all();
                }
            }
            return;
        }
        if failed.is_empty() {
            retry = None;
        } else {
            let wait = retry.map_or(RETRY_FIRST, |r| (r * 2).min(RETRY_MAX));
            retry = Some(wait);
            if let Ok(p) = shared.pending.lock() {
                // Wakes early only to stop or for a flush; a save made meanwhile is written with the retry.
                let _ = shared.wake.wait_timeout_while(p, wait, |p| !p.stop && !p.hurry);
            }
        }
    }
}

/// The stored value, and whether the file exists but could neither be used nor set aside, so the first save
/// must set it aside first.
fn load<T: Default>(path: &Path, decode: fn(&str) -> Result<T, LoadError>) -> (T, bool) {
    let text = match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| LoadError::Unreadable),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (T::default(), false),
        Err(e) => {
            log(&format!("read {} failed: {e}; starting from defaults; the file is kept", path.display()));
            return (T::default(), true);
        }
    };
    match text.and_then(|t| decode(&t)) {
        Ok(v) => (v, false),
        Err(why) => {
            let aside = set_aside(path);
            if aside == path {
                log(&format!("{} could not be used ({why:?}) nor set aside yet; starting from defaults", path.display()));
                return (T::default(), true);
            }
            log(&format!("{} could not be used ({why:?}); kept as {}; starting from defaults", path.display(), aside.display()));
            (T::default(), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(syncing: bool) -> Arc<Shared> {
        Arc::new(Shared {
            dir: std::env::temp_dir().join("ft-no-such-data-folder"),
            syncing: AtomicBool::new(syncing),
            pending: Mutex::new(Pending::default()),
            wake: Condvar::new(),
            written: Condvar::new(),
        })
    }

    /// Review B6: with nothing this run wrote, nothing is opened, not even a folder that does not exist.
    #[test]
    fn nothing_written_forces_nothing() {
        let dir = std::env::temp_dir().join("ft-no-such-data-folder");
        assert!(sync_files(&dir, &[], |_| Err(io::Error::other("opened"))).is_ok());
        assert!(Flusher(store(false)).flush(Duration::from_secs(1)), "a clean store flushes at once");
    }

    /// Review B6: a folder that cannot be forced alone does not fail the force; a written file that cannot be does.
    #[test]
    fn a_folder_error_alone_is_best_effort() {
        let dir = std::env::temp_dir().join(format!("ft-sync-folder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(USER_DATA_FILE), "{}").unwrap();
        assert!(sync_files(&dir, &[USER_DATA_FILE], |_| Err(io::Error::from(io::ErrorKind::PermissionDenied))).is_ok());
        assert!(sync_files(&dir, &[USER_DATA_FILE, SETTINGS_FILE], |_| Ok(())).is_err(), "a written file that is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review B5: a force that finished after the deadline fails, however it went.
    #[test]
    fn a_force_after_the_deadline_fails() {
        let deadline = Instant::now();
        assert!(in_time(Ok(()), deadline, deadline));
        assert!(!in_time(Ok(()), deadline + Duration::from_millis(1), deadline));
        assert!(!in_time(Err(io::Error::other("x")), deadline, deadline));
    }

    /// Review B5: while an earlier helper is alive, a flush with files to force fails at once and starts no other.
    #[test]
    fn one_sync_helper_at_a_time() {
        let shared = store(true);
        let start = Instant::now();
        assert!(!on_disk(&shared, vec![USER_DATA_FILE], start + Duration::from_secs(5)));
        assert!(start.elapsed() < Duration::from_secs(1), "at once");
        assert!(shared.syncing.load(Ordering::Acquire), "the earlier helper's flag is left to it");
        shared.pending.lock().unwrap().wrote(USER_DATA_FILE);
        assert!(!Flusher(shared).flush(Duration::from_secs(5)));
    }
}
