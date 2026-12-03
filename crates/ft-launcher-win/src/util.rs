//! Small helpers shared by the Windows adapters: COM apartments, wide strings, the log file, panic capture.

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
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

/// The text before the first NUL of a fixed buffer.
pub fn from_wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

static LOG: OnceLock<Mutex<Option<File>>> = OnceLock::new();

/// Opens the log in the data folder. A log over 1 MB is started afresh.
pub fn open_log(dir: &Path) {
    let path = dir.join("launcher.log");
    let fresh = std::fs::metadata(&path).map(|m| m.len() > 1 << 20).unwrap_or(false);
    let file = if fresh { File::create(&path) } else { OpenOptions::new().create(true).append(true).open(&path) };
    let _ = LOG.set(Mutex::new(file.ok()));
}

pub fn log(line: &str) {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    if let Some(m) = LOG.get() {
        if let Ok(mut g) = m.lock() {
            if let Some(f) = g.as_mut() {
                let _ = writeln!(f, "{secs:.3} {line}");
                let _ = f.flush();
            }
        }
    }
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
