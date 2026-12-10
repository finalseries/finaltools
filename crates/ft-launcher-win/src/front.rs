//! The window in front at summon (03's REQ-303, K-19, K-20): what kind of window it is, read from its class and its
//! process's file name with no message sent to it, and when File Explorer's folder is read. A folder is read on a
//! helper thread, one read at a time; this file decides which showing gets which answer.

use std::time::{Duration, Instant};

use ft_actions_core::content::{FrontWindow, WindowKind};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};

/// How long one read of File Explorer's folder may take before its showing is told File Explorer did not answer.
pub const READ_WITHIN: Duration = Duration::from_secs(3);

/// A File Explorer window as read at summon: its handle, process and thread. A read answers only for the window
/// that still has all three.
pub type Key = (isize, u32, u32);

/// What the window in front is.
pub enum Classified {
    /// Not a file manager: known at once.
    Other(FrontWindow),
    /// A File Explorer window; its folder is read on a helper thread.
    FileManager { program: String, key: Key },
}

/// The kind of `hwnd`: a File Explorer window is of class `CabinetWClass` in a process whose file is `explorer.exe`.
pub fn classify(hwnd: HWND) -> Classified {
    let mut buf = [0u16; 64];
    // SAFETY: plain queries on a window handle; the buffer outlives the call.
    let (class, pid, tid) = unsafe {
        let n = GetClassNameW(hwnd, &mut buf).max(0) as usize;
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (String::from_utf16_lossy(&buf[..n]), pid, tid)
    };
    let program = program_of(pid).unwrap_or_default();
    if class == "CabinetWClass" && program.eq_ignore_ascii_case("explorer.exe") && tid != 0 {
        Classified::FileManager { program, key: (hwnd.0 as isize, pid, tid) }
    } else {
        Classified::Other(FrontWindow { program, kind: WindowKind::Other })
    }
}

/// The file name of process `pid`'s program, with no message to any of its windows.
fn program_of(pid: u32) -> Option<String> {
    // SAFETY: a query-only handle, closed once; the buffer outlives the call.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        named.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_owned)
    }
}

/// The one read that runs: for which showing and window, until when its showing waits for it, and whether that
/// showing was already told File Explorer did not answer.
struct Reading {
    showing: u64,
    key: Key,
    deadline: Instant,
    timed_out: bool,
}

/// A showing waiting for the running read to end before its own starts.
struct Pending {
    showing: u64,
    key: Key,
}

/// What a summon from File Explorer does now.
#[derive(Debug, PartialEq, Eq)]
pub enum OnSummon {
    /// Start a read of this window; its deadline is set.
    Start,
    /// A read runs: this showing waits for it, with no rows and no timeout yet.
    Wait,
    /// This very window's read ran past its deadline and has not ended: it does not answer.
    NoAnswer,
}

/// What ending a read does now.
#[derive(Debug, PartialEq, Eq)]
pub struct Ended {
    /// The read's answer goes to the showing it was made for.
    pub apply: bool,
    /// Start the waiting showing's read now, of this window.
    pub next: Option<Key>,
}

/// Which showing gets which answer. At most one read runs; a showing that comes while one runs waits for it to end
/// (only the latest waits), then gets a read of its own with its own deadline. Each showing takes at most one
/// answer, so a row never changes under the user. Times are passed in.
#[derive(Default)]
pub struct Reads {
    reading: Option<Reading>,
    pending: Option<Pending>,
    /// The latest showing that took an answer.
    answered: Option<u64>,
}

impl Reads {
    /// Showing `showing` has File Explorer window `key` in front.
    pub fn summon(&mut self, showing: u64, key: Key, now: Instant) -> OnSummon {
        match &self.reading {
            None => {
                self.reading = Some(Reading { showing, key, deadline: now + READ_WITHIN, timed_out: false });
                OnSummon::Start
            }
            Some(r) if now >= r.deadline && r.key == key => {
                self.answered = Some(showing);
                OnSummon::NoAnswer
            }
            Some(_) => {
                self.pending = Some(Pending { showing, key });
                OnSummon::Wait
            }
        }
    }

    /// The running read ended. `current` is the showing now, `shown` whether the launcher shows.
    pub fn ended(&mut self, current: u64, shown: bool, now: Instant) -> Ended {
        let Some(r) = self.reading.take() else { return Ended { apply: false, next: None } };
        let apply = !r.timed_out && r.showing == current && shown && self.answered != Some(current);
        if apply {
            self.answered = Some(current);
        }
        let next = self.pending.take().filter(|p| p.showing == current && shown).map(|p| {
            self.reading = Some(Reading { showing: p.showing, key: p.key, deadline: now + READ_WITHIN, timed_out: false });
            p.key
        });
        Ended { apply, next }
    }

    /// The running read's deadline may have passed: its own showing, when it is still the one shown and has no
    /// answer, is told File Explorer did not answer. Returns that showing. A later answer of that read is dropped.
    pub fn timeout(&mut self, current: u64, shown: bool, now: Instant) -> Option<u64> {
        let r = self.reading.as_mut().filter(|r| now >= r.deadline && !r.timed_out)?;
        r.timed_out = true;
        let showing = r.showing;
        (showing == current && shown && self.answered != Some(showing)).then(|| {
            self.answered = Some(showing);
            showing
        })
    }

    /// When the running read's showing next needs a look: its deadline, until it passed.
    pub fn deadline(&self) -> Option<Instant> {
        self.reading.as_ref().filter(|r| !r.timed_out).map(|r| r.deadline)
    }

    /// The launcher hid: a waiting showing never starts.
    pub fn hide(&mut self) {
        self.pending = None;
    }

    /// Whether a read runs, in time or past its deadline.
    pub fn running(&self) -> bool {
        self.reading.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Key = (1, 10, 100);
    const B: Key = (2, 20, 200);

    #[test]
    fn one_result_per_showing() {
        let t = Instant::now();
        let mut r = Reads::default();
        assert_eq!(r.summon(1, A, t), OnSummon::Start);
        assert_eq!(r.ended(1, true, t), Ended { apply: true, next: None });
        // A second answer for the same showing (a stray end) applies nothing.
        assert_eq!(r.ended(1, true, t), Ended { apply: false, next: None });
        // A timed-out showing takes no late answer.
        assert_eq!(r.summon(2, A, t), OnSummon::Start);
        assert_eq!(r.timeout(2, true, t + READ_WITHIN), Some(2));
        assert_eq!(r.ended(2, true, t + READ_WITHIN), Ended { apply: false, next: None });
        // An answer for an older showing is dropped.
        assert_eq!(r.summon(3, A, t), OnSummon::Start);
        assert_eq!(r.ended(4, true, t), Ended { apply: false, next: None });
    }

    #[test]
    fn a_waiting_showing_has_no_rows_and_no_timeout() {
        let t = Instant::now();
        let mut r = Reads::default();
        assert_eq!(r.summon(1, A, t), OnSummon::Start);
        assert_eq!(r.summon(2, A, t + Duration::from_millis(10)), OnSummon::Wait);
        // The running read's deadline is its showing's, not the waiting one's.
        assert_eq!(r.timeout(2, true, t + READ_WITHIN), None);
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn each_read_has_its_own_deadline() {
        let t = Instant::now();
        let mut r = Reads::default();
        r.summon(1, A, t);
        r.summon(2, B, t + Duration::from_secs(2));
        let later = t + Duration::from_millis(2900);
        assert_eq!(r.ended(2, true, later), Ended { apply: false, next: Some(B) });
        assert_eq!(r.deadline(), Some(later + READ_WITHIN));
        assert_eq!(r.timeout(2, true, later + Duration::from_secs(2)), None);
        assert_eq!(r.ended(2, true, later + Duration::from_secs(2)), Ended { apply: true, next: None });
    }

    #[test]
    fn pending_of_an_ended_showing_is_dropped() {
        let t = Instant::now();
        let mut r = Reads::default();
        r.summon(1, A, t);
        r.summon(2, B, t);
        // Showing 3 came from another window and was answered at once; showing 2's wait is over.
        assert_eq!(r.ended(3, true, t), Ended { apply: false, next: None });
        assert!(!r.running());
        r.summon(4, A, t);
        r.summon(5, B, t);
        r.hide();
        assert_eq!(r.ended(5, false, t), Ended { apply: false, next: None });
        assert!(!r.running());
    }

    #[test]
    fn stuck_same_window_is_no_answer_other_window_waits() {
        let t = Instant::now();
        let mut r = Reads::default();
        r.summon(1, A, t);
        let late = t + READ_WITHIN + Duration::from_secs(1);
        assert_eq!(r.timeout(1, true, late), Some(1));
        assert_eq!(r.summon(2, A, late), OnSummon::NoAnswer);
        assert_eq!(r.summon(3, B, late), OnSummon::Wait);
        // Inside its deadline, the same window waits too.
        let mut fresh = Reads::default();
        fresh.summon(1, A, t);
        assert_eq!(fresh.summon(2, A, t + Duration::from_secs(1)), OnSummon::Wait);
    }
}
