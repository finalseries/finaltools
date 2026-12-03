//! Small helpers shared by the Windows adapters: COM apartments, wide strings, the log file, panic capture.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::PWSTR;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};

/// A single-threaded COM apartment for the current thread, left when dropped.
pub struct Apartment(bool);

impl Apartment {
    pub fn enter() -> Apartment {
        // SAFETY: plain initialisation of the calling thread; balanced in `drop` when it succeeded.
        let ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok();
        Apartment(ok)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful `CoInitializeEx` of this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Reads and frees a string the shell allocated with the COM allocator.
///
/// # Safety
/// `p` must be null or a valid, NUL-terminated string from `CoTaskMemAlloc` that nothing else frees.
pub unsafe fn take_co_string(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: the caller guarantees `p` is a valid allocated string, freed exactly once here.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// A log file that starts afresh past a size limit: the full one is kept as `<name>.1`, replacing the one
/// kept before.
pub struct LogFile {
    path: PathBuf,
    file: Option<File>,
    size: u64,
    limit: u64,
}

impl LogFile {
    pub fn open(path: &Path, limit: u64) -> LogFile {
        let mut f = LogFile { path: path.to_path_buf(), file: None, size: 0, limit };
        f.reopen();
        if f.size > limit {
            f.rotate();
        }
        f
    }

    fn reopen(&mut self) {
        self.file = OpenOptions::new().create(true).append(true).open(&self.path).ok();
        self.size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
    }

    fn rotate(&mut self) {
        self.file = None;
        let mut kept = self.path.clone().into_os_string();
        kept.push(".1");
        let _ = std::fs::rename(&self.path, PathBuf::from(kept));
        self.reopen();
    }

    pub fn write_lines(&mut self, lines: &[String]) {
        for line in lines {
            if let Some(f) = self.file.as_mut() {
                if writeln!(f, "{line}").is_ok() {
                    self.size += line.len() as u64 + 1;
                }
            }
            if self.size > self.limit {
                self.rotate();
            }
        }
        if let Some(f) = self.file.as_mut() {
            let _ = f.flush();
        }
    }
}

/// Lines waiting for the log thread. Bounded: when the disk cannot keep up, the oldest lines are dropped and
/// counted, so no caller ever waits on the log.
#[derive(Default)]
struct LogQueue {
    lines: VecDeque<String>,
    dropped: usize,
    path: Option<PathBuf>,
    /// Lines handed to the log thread and not yet written.
    writing: usize,
}

struct Logger {
    queue: Mutex<LogQueue>,
    wake: Condvar,
    done: Condvar,
}

const LOG_QUEUE: usize = 1000;
const LOG_LIMIT: u64 = 1 << 20;

static LOGGER: OnceLock<Logger> = OnceLock::new();

fn logger() -> &'static Logger {
    LOGGER.get_or_init(|| Logger { queue: Mutex::new(LogQueue::default()), wake: Condvar::new(), done: Condvar::new() })
}

/// Starts the log thread, writing to `launcher.log` in the data folder. A log over 1 MB, at start or while
/// running, is kept as `launcher.log.1` and started afresh.
pub fn open_log(dir: &Path) {
    let l = logger();
    let Ok(mut q) = l.queue.lock() else { return };
    if q.path.is_some() {
        return;
    }
    let path = dir.join("launcher.log");
    q.path = Some(path.clone());
    drop(q);
    let _ = std::thread::Builder::new().name("log".into()).spawn(move || {
        let mut file = LogFile::open(&path, LOG_LIMIT);
        loop {
            let batch: Vec<String> = {
                let Ok(mut q) = l.queue.lock() else { return };
                while q.lines.is_empty() {
                    q = match l.wake.wait(q) {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                }
                let mut batch: Vec<String> = q.lines.drain(..).collect();
                if q.dropped > 0 {
                    batch.push(format!("({} log lines dropped: the log could not keep up)", q.dropped));
                    q.dropped = 0;
                }
                q.writing = batch.len();
                batch
            };
            // One batch is one job: a panic while writing it loses that batch, and is logged with the next.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| file.write_lines(&batch))).is_err() {
                log(&format!("caught panic in log: {} lines lost", batch.len()));
            }
            if let Ok(mut q) = l.queue.lock() {
                q.writing = 0;
            }
            l.done.notify_all();
        }
    });
}

/// Queues one line for the log. Never waits on the disk.
pub fn log(line: &str) {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let l = logger();
    if let Ok(mut q) = l.queue.lock() {
        if q.lines.len() >= LOG_QUEUE {
            q.lines.pop_front();
            q.dropped += 1;
        }
        q.lines.push_back(format!("{secs:.3} {line}"));
    }
    l.wake.notify_one();
}

/// Waits up to `within` for the queued lines to reach the file (at shutdown).
pub fn flush_log(within: std::time::Duration) {
    let l = logger();
    let Ok(q) = l.queue.lock() else { return };
    if q.path.is_none() {
        return;
    }
    let _ = l.done.wait_timeout_while(q, within, |q| !q.lines.is_empty() || q.writing > 0);
}

/// The message of a caught panic.
pub fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "panic".into())
}

/// Runs `f`; a panic is logged with `context` and turned into `None` so the process goes on.
pub fn guarded<R>(context: &str, f: impl FnOnce() -> R) -> Option<R> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => Some(r),
        Err(p) => {
            log(&format!("caught panic in {context}: {}", panic_text(p.as_ref())));
            None
        }
    }
}
