//! The data folder: settings and user data files, and the clipboard history's and the actions' settings, which this crate only reads. A file that does not parse is set aside under another
//! name, never deleted, and the program starts from defaults; a file that exists but cannot be read is never
//! replaced either. Writes go through a temporary file and an atomic replace, on a writer thread that holds at
//! most the newest snapshot of each file and tries a failed write again.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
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
}

impl Pending {
    /// Every save made so far is written, none is being written, and none was lost.
    fn written(&self) -> bool {
        self.files.is_empty() && !self.busy && !self.lost
    }
}

struct Shared {
    /// The data folder, whose files a flush puts on disk.
    dir: PathBuf,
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
    /// failed write again tries at once. Once nothing waits, the launcher's data files and their folder are forced
    /// to disk, out of the system's cache; an error there, or the time running out, is a failed flush. A save that
    /// a stopped writer could not write fails every flush after it.
    pub fn flush(&self, within: Duration) -> bool {
        let start = Instant::now();
        let shared = &self.0;
        let Ok(mut p) = shared.pending.lock() else { return false };
        if !p.written() {
            p.hurry = true;
            shared.wake.notify_one();
            match shared.written.wait_timeout_while(p, within, |p| !p.lost && (!p.files.is_empty() || p.busy)) {
                Ok((p, _)) if p.written() => {}
                _ => return false,
            }
        } else {
            drop(p);
        }
        on_disk(&shared.dir, within.saturating_sub(start.elapsed()))
    }
}

/// Forces the launcher's data files, then their folder, to disk, on a thread of its own so a slow disk costs at most
/// `within`. A file that does not exist has nothing to force.
fn on_disk(dir: &Path, within: Duration) -> bool {
    let dir = dir.to_path_buf();
    let (done, outcome) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("sync".into()).spawn(move || {
        let _ = done.send(guarded("sync", || sync_files(&dir)).unwrap_or_else(|| Err(io::Error::other("the sync panicked"))));
    });
    if spawned.is_err() {
        log("data not forced to disk: no thread for it");
        return false;
    }
    match outcome.recv_timeout(within) {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            log(&format!("data not forced to disk: {:?}", e.kind()));
            false
        }
        Err(_) => {
            log("data not forced to disk in time");
            false
        }
    }
}

fn sync_files(dir: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    for name in [SETTINGS_FILE, USER_DATA_FILE] {
        match std::fs::OpenOptions::new().write(true).open(dir.join(name)) {
            Ok(f) => f.sync_all()?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    // The folder holds the names the replaces changed.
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
                for (name, snapshot) in last {
                    let written = guarded("write", || write_one(dir, name, &snapshot.encode(), protect.contains(name)));
                    if let Err(e) = written.unwrap_or_else(|| Err(io::Error::other("the write panicked"))) {
                        log(&format!("write {name} failed at shutdown: {e}; the change is lost"));
                        lost = true;
                    }
                }
                if let Ok(mut p) = shared.pending.lock() {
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
