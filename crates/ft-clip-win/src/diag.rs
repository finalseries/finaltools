//! A diagnostic trace of what surrounds a paste, for finding why a paste can go missing (PERF-204's runs): every
//! hold of the clipboard by this program's clipboard thread, with its open and close times, and the state of the
//! foreground window's thread around the paste keys, and a watcher of every clipboard holder after a take's write.
//!
//! Compiled only with this crate's `diag` feature, which only ft-launcher-win's `desktop-tests` turns on; every
//! other build compiles the empty stand-in `diag_off.rs`, so no release build contains this code or its text.
//! Even in a test build it stays off until the launcher starts with `FT_TRACE_CLIPBOARD` set; then each place
//! it could write costs one atomic load.
//!
//! The lines carry times, window handles, thread and process ids, class names and sequence numbers, never
//! content (REQ-299). Times are seconds since 1970 with microseconds, so they line up with other processes'.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ft_win_common::util::log;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::DataExchange::{GetClipboardSequenceNumber, GetOpenClipboardWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO};

static ON: AtomicBool = AtomicBool::new(false);
/// The zero of [`mono`], set when the trace is switched on, so it precedes every reading the trace prints.
static ANCHOR: OnceLock<Instant> = OnceLock::new();

/// Switches the trace on for the rest of the process.
pub fn switch_on() {
    ANCHOR.get_or_init(Instant::now);
    ON.store(true, Ordering::SeqCst);
}

pub(crate) fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Seconds since 1970, with microseconds.
pub(crate) fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Seconds on one monotonic clock (`Instant`) since the trace was switched on: the clock the watch's offsets count
/// on, so a test can compare a send with a hold without mixing clock bases. 0 while the trace is off, without
/// reading the clock.
pub(crate) fn mono() -> f64 {
    if on() {
        mono_of(Instant::now())
    } else {
        0.0
    }
}

fn mono_of(t: Instant) -> f64 {
    t.saturating_duration_since(*ANCHOR.get_or_init(Instant::now)).as_secs_f64()
}

/// Writes a trace line when the trace is on.
pub(crate) fn line(text: impl FnOnce() -> String) {
    if on() {
        log(&text());
    }
}

/// A hold of the clipboard by the clipboard thread, from its open to its close.
pub(crate) fn held(why: &str, from: f64) {
    line(|| format!("diag: thread clip-io held the clipboard for {why} from {from:.6} to {:.6}", now()));
}

/// An open of the clipboard by the clipboard thread that the system refused (another program held it).
pub(crate) fn refused(why: &str) {
    line(|| format!("diag: thread clip-io was refused the clipboard for {why} at {:.6}; open by {}", now(), open_by()));
}

/// How long the watcher looks after a take's write.
const WATCH: std::time::Duration = std::time::Duration::from_millis(300);

/// After a take's write closed the clipboard: a thread that looks at `GetOpenClipboardWindow` for [`WATCH`] and
/// then writes one line per hold it saw (the holder's window, pid, executable and class; first and last seen, in
/// ms after the write closed; how many looks saw it) and one line for the take. It only looks.
///
/// Between looks it sleeps `FT_TRACE_CLIPBOARD_WATCH_SLEEP_US` microseconds (default 100, which this system
/// rounds up to about 0.5 ms, the shortest sleep it gives), so it sees what a release build's sleeping poll
/// would see; 0 spins without sleeping, which sees holds of a few microseconds but busies a core and was found
/// to slow the clipboard path by several milliseconds.
pub(crate) fn watch_after_write() {
    if !on() {
        return;
    }
    let closed = now();
    let start = std::time::Instant::now();
    // The watch's offsets below count from `start`; the line prints this same instant on `mono`'s clock.
    let zero = mono_of(start);
    let pause = std::env::var("FT_TRACE_CLIPBOARD_WATCH_SLEEP_US").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(100);
    let _ = std::thread::Builder::new().name("clip-watch".into()).spawn(move || {
        struct Hold {
            hwnd: usize,
            who: String,
            first: f64,
            last: f64,
            polls: u32,
        }
        let mut holds: Vec<Hold> = Vec::new();
        let mut current: Option<Hold> = None;
        let mut polls = 0u64;
        let mut last_look = 0.0;
        while start.elapsed() < WATCH {
            // SAFETY: a plain query.
            let h = unsafe { GetOpenClipboardWindow() }.ok().filter(|h| !h.is_invalid());
            let t = start.elapsed().as_secs_f64() * 1000.0;
            last_look = t;
            polls += 1;
            match (h, current.as_mut()) {
                (Some(h), Some(c)) if c.hwnd == h.0 as usize => {
                    c.last = t;
                    c.polls += 1;
                }
                (h, _) => {
                    holds.extend(current.take());
                    current = h.map(|h| Hold { hwnd: h.0 as usize, who: holder(h), first: t, last: t, polls: 1 });
                }
            }
            if pause > 0 {
                std::thread::sleep(std::time::Duration::from_micros(pause));
            }
        }
        holds.extend(current.take());
        for h in &holds {
            log(&format!(
                "diag: watch: hold by {} from +{:.3} to +{:.3} ms after the take's write ({} polls) (watch mono {zero:.6})",
                h.who, h.first, h.last, h.polls
            ));
        }
        log(&format!(
            "diag: watch: the take's write closed at {closed:.6} (mono {zero:.6}); {} holds in {} ms, {polls} polls, sleeping {pause} us between them; the last look at +{last_look:.3} ms",
            holds.len(),
            WATCH.as_millis()
        ));
    });
}

/// A holder of the clipboard: its window and class, process id and executable's file name.
fn holder(h: HWND) -> String {
    let mut pid = 0u32;
    // SAFETY: a plain query on a handle that may be stale.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    let exe = crate::source::image_path(pid)
        .and_then(|p| std::path::Path::new(&p).file_name().map(|f| f.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "?".into());
    format!("{} pid {pid} {exe}", window(h))
}

/// The foreground window, its thread's active, focus and capture windows and flags, the clipboard's sequence
/// number and the window holding it open, if any.
pub(crate) fn foreground_state() -> String {
    // SAFETY: plain queries; the structure is sized before the call and outlives it.
    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0u32;
        let tid = GetWindowThreadProcessId(fg, Some(&mut pid));
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let info = if tid != 0 && GetGUIThreadInfo(tid, &mut gui).is_ok() {
            format!(
                "active {} focus {} capture {} flags {:#x}",
                window(gui.hwndActive),
                window(gui.hwndFocus),
                window(gui.hwndCapture),
                gui.flags.0
            )
        } else {
            "thread info not available".into()
        };
        format!(
            "foreground {} thread {tid} pid {pid}; {info}; clipboard number {}, open by {}",
            window(fg),
            GetClipboardSequenceNumber(),
            open_by()
        )
    }
}

/// The window holding the clipboard open: none, or its handle, process id and class.
fn open_by() -> String {
    // SAFETY: a plain query.
    match unsafe { GetOpenClipboardWindow() } {
        Ok(h) if !h.is_invalid() => {
            let mut pid = 0u32;
            // SAFETY: a plain query on a handle that may be stale.
            unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
            format!("{} pid {pid}", window(h))
        }
        _ => "none".into(),
    }
}

/// A window by handle and class, or `none`.
fn window(h: HWND) -> String {
    if h.is_invalid() {
        return "none".into();
    }
    let mut buf = [0u16; 64];
    // SAFETY: the buffer outlives the call; a stale handle gives an empty name.
    let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
    format!("{:#x} \"{}\"", h.0 as usize, String::from_utf16_lossy(&buf[..n]))
}
