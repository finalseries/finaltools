//! The window in front at summon (03's REQ-303, K-19, K-20): what kind of window it is, read from its class and its
//! process's program path with no message sent to it, and when File Explorer's folder is read. A folder is read on a
//! helper thread, one read at a time; this file decides which showing gets which answer.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use ft_actions_core::content::{FrontWindow, Unread, WindowKind};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};

/// How long one read of File Explorer's folder may take before its showing is told File Explorer did not answer.
pub const READ_WITHIN: Duration = Duration::from_secs(3);
/// After its deadline, how often the window thread looks for a read that ended without its message.
pub const LOOK_EVERY: Duration = Duration::from_millis(500);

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

/// The kind of `hwnd`: a File Explorer window is of class `CabinetWClass` in a process whose program is the
/// system's own File Explorer, `explorer.exe` in the Windows folder.
pub fn classify(hwnd: HWND) -> Classified {
    let mut buf = [0u16; 64];
    // SAFETY: plain queries on a window handle; the buffer outlives the call.
    let (class, pid, tid) = unsafe {
        let n = GetClassNameW(hwnd, &mut buf).max(0) as usize;
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (String::from_utf16_lossy(&buf[..n]), pid, tid)
    };
    let image = program_of(pid).unwrap_or_default();
    let explorer = windows_folder().is_some_and(|w| is_system_explorer(&image, &w));
    let program = image.rsplit(['\\', '/']).next().unwrap_or_default().to_owned();
    if class == "CabinetWClass" && explorer && tid != 0 {
        Classified::FileManager { program, key: (hwnd.0 as isize, pid, tid) }
    } else {
        Classified::Other(FrontWindow { program, kind: WindowKind::Other })
    }
}

/// Whether `image`, a process's full program path, is `explorer.exe` in the Windows folder `windows`, compared
/// without case.
fn is_system_explorer(image: &str, windows: &str) -> bool {
    let windows = windows.trim_end_matches('\\');
    !windows.is_empty() && image.to_lowercase() == format!("{windows}\\explorer.exe").to_lowercase()
}

/// The Windows folder, as recorded.
fn windows_folder() -> Option<String> {
    use windows::Win32::UI::Shell::{FOLDERID_Windows, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY};
    // SAFETY: the returned string is ours and freed by `take_co_string`.
    let p = unsafe { SHGetKnownFolderPath(&FOLDERID_Windows, KF_FLAG_DONT_VERIFY, None) }.ok()?;
    Some(unsafe { crate::util::take_co_string(p) }).filter(|w| !w.is_empty())
}

/// The full path of process `pid`'s program, with no message to any of its windows. The buffer holds the longest
/// path Windows has (32 767 units and the end).
pub(crate) fn program_of(pid: u32) -> Option<String> {
    // SAFETY: a query-only handle, closed once; the buffer outlives the call.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        named.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// The one read that runs: for which showing and window, until when its showing waits for it, and whether that
/// showing was already told File Explorer did not answer.
struct Reading {
    /// This read's number: what it leaves carries it.
    id: u64,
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

/// A finished read as its thread leaves it: which read, the folder until it is taken or dropped, and when the read
/// finished.
pub struct Done {
    pub read: u64,
    pub folder: Option<Result<String, Unread>>,
    pub at: Instant,
}

/// The thread of read `read`: leaves its answer and the time it finished, then `post`s the message that takes it.
/// When the message cannot be posted its folder is dropped at once, only if what the slot holds is still its own (a
/// later read may have published there since), and the finished read is ended at the window thread's next look: its
/// timer, kept armed while a read runs, or the next summon from File Explorer. Whether the message was posted.
pub fn leave(slot: &Mutex<Option<Done>>, read: u64, folder: Result<String, Unread>, at: Instant, post: impl FnOnce() -> bool) -> bool {
    if let Ok(mut s) = slot.lock() {
        *s = Some(Done { read, folder: Some(folder), at });
    }
    let posted = post();
    if !posted {
        if let Ok(mut s) = slot.lock() {
            if let Some(d) = s.as_mut().filter(|d| d.read == read) {
                d.folder = None;
            }
        }
    }
    posted
}

/// What the showing a read was made for gets when the read ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Give {
    /// The read's folder: it finished before its deadline, and the showing still shows with no answer.
    Folder,
    /// File Explorer did not answer: the read finished at or after its deadline, or its folder was dropped.
    NoAnswer,
    /// Nothing: the showing ended, already has its answer, or was told File Explorer did not answer.
    Nothing,
}

/// What ending a read does now.
#[derive(Debug, PartialEq, Eq)]
pub struct Ended {
    pub give: Give,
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
    /// The number of the latest read started.
    last_id: u64,
}

impl Reads {
    /// Showing `showing` has File Explorer window `key` in front. `finished` is a read that finished and was not
    /// taken yet (its message may be lost): it is ended first, for an older showing, so nothing waits for it.
    pub fn summon(&mut self, showing: u64, key: Key, now: Instant, finished: Option<&Done>) -> OnSummon {
        if let Some(done) = finished {
            self.ended(done, showing, false, now);
        }
        match &self.reading {
            None => {
                self.begin(showing, key, now);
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

    /// The running read ended as `done` says. `current` is the showing now, `shown` whether the launcher shows. Its
    /// deadline is judged by the time the read finished, not by when this is called, so the order of the messages
    /// does not matter.
    /// What another read left (an older one, already ended) changes nothing.
    pub fn ended(&mut self, done: &Done, current: u64, shown: bool, now: Instant) -> Ended {
        if self.reading.as_ref().is_none_or(|r| r.id != done.read) {
            return Ended { give: Give::Nothing, next: None };
        }
        let Some(r) = self.reading.take() else { return Ended { give: Give::Nothing, next: None } };
        let mine = !r.timed_out && r.showing == current && shown && self.answered != Some(current);
        let give = match (mine, done.at < r.deadline && done.folder.is_some()) {
            (false, _) => Give::Nothing,
            (true, true) => Give::Folder,
            (true, false) => Give::NoAnswer,
        };
        if mine {
            self.answered = Some(current);
        }
        let next = self.pending.take().filter(|p| p.showing == current && shown).map(|p| {
            self.begin(p.showing, p.key, now);
            p.key
        });
        Ended { give, next }
    }

    fn begin(&mut self, showing: u64, key: Key, now: Instant) {
        self.last_id += 1;
        self.reading = Some(Reading { id: self.last_id, showing, key, deadline: now + READ_WITHIN, timed_out: false });
    }

    /// The number of the read that runs.
    pub fn read_id(&self) -> Option<u64> {
        self.reading.as_ref().map(|r| r.id)
    }

    /// The running read's deadline may have passed: its own showing, when it is still the one shown and has no
    /// answer, is told File Explorer did not answer. Returns that showing. A later answer of that read is dropped.
    /// A read that took its finish time in time but had not published it when this runs is answered here too: it
    /// fails safe, as no answer, never with a folder late.
    pub fn timeout(&mut self, current: u64, shown: bool, now: Instant) -> Option<u64> {
        let r = self.reading.as_mut().filter(|r| now >= r.deadline && !r.timed_out)?;
        r.timed_out = true;
        let showing = r.showing;
        (showing == current && shown && self.answered != Some(showing)).then(|| {
            self.answered = Some(showing);
            showing
        })
    }

    /// When the window thread next looks while a read runs (a waiting showing exists only then): its deadline, and
    /// after it every [`LOOK_EVERY`], so a read that ended without its message is still noticed. `None` when no read
    /// runs.
    pub fn next_look(&self, now: Instant) -> Option<Instant> {
        self.reading.as_ref().map(|r| if r.timed_out { now + LOOK_EVERY } else { r.deadline })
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

    #[test]
    fn only_explorer_in_the_windows_folder_is_file_explorer() {
        for windows in [r"C:\Windows", r"C:\WINDOWS\", r"c:\windows"] {
            for image in [r"C:\Windows\explorer.exe", r"c:\windows\EXPLORER.EXE", r"C:\WINDOWS\Explorer.exe"] {
                assert!(is_system_explorer(image, windows), "{image} in {windows}");
            }
            for image in [
                "explorer.exe",
                r"C:\Users\x\Downloads\explorer.exe",
                r"C:\Windows\System32\explorer.exe",
                r"C:\Windows\explorer.exe.exe",
                r"C:\Windows\explorer.exe ",
                r"C:\Windows\xexplorer.exe",
                r"C:\Windowsexplorer.exe",
                r"D:\Windows\explorer.exe",
                r"\\host\share\Windows\explorer.exe",
                "",
            ] {
                assert!(!is_system_explorer(image, windows), "{image} in {windows}");
            }
        }
        assert!(!is_system_explorer(r"\explorer.exe", ""));
        assert!(!is_system_explorer(r"\explorer.exe", r"\"));
    }

    const A: Key = (1, 10, 100);
    const B: Key = (2, 20, 200);

    /// What the running read of `r` leaves when it finished at `at` with a folder.
    fn done(r: &Reads, at: Instant) -> Done {
        Done { read: r.read_id().unwrap_or(0), folder: Some(Ok("x".to_owned())), at }
    }

    fn ended(give: Give, next: Option<Key>) -> Ended {
        Ended { give, next }
    }

    #[test]
    fn one_result_per_showing() {
        let t = Instant::now();
        let mut r = Reads::default();
        assert_eq!(r.summon(1, A, t, None), OnSummon::Start);
        assert_eq!(r.ended(&done(&r, t), 1, true, t), ended(Give::Folder, None));
        // A second answer for the same showing (a stray end) applies nothing.
        assert_eq!(r.ended(&done(&r, t), 1, true, t), ended(Give::Nothing, None));
        // A timed-out showing takes no late answer.
        assert_eq!(r.summon(2, A, t, None), OnSummon::Start);
        assert_eq!(r.timeout(2, true, t + READ_WITHIN), Some(2));
        assert_eq!(r.ended(&done(&r, t + READ_WITHIN), 2, true, t + READ_WITHIN), ended(Give::Nothing, None));
        // An answer for an older showing is dropped.
        assert_eq!(r.summon(3, A, t, None), OnSummon::Start);
        assert_eq!(r.ended(&done(&r, t), 4, true, t), ended(Give::Nothing, None));
    }

    #[test]
    fn a_waiting_showing_has_no_rows_and_no_timeout() {
        let t = Instant::now();
        let mut r = Reads::default();
        assert_eq!(r.summon(1, A, t, None), OnSummon::Start);
        assert_eq!(r.summon(2, A, t + Duration::from_millis(10), None), OnSummon::Wait);
        // The running read's deadline is its showing's, not the waiting one's.
        assert_eq!(r.timeout(2, true, t + READ_WITHIN), None);
        assert_eq!(r.next_look(t + READ_WITHIN), Some(t + READ_WITHIN + LOOK_EVERY));
    }

    #[test]
    fn each_read_has_its_own_deadline() {
        let t = Instant::now();
        let mut r = Reads::default();
        r.summon(1, A, t, None);
        r.summon(2, B, t + Duration::from_secs(2), None);
        let later = t + Duration::from_millis(2900);
        assert_eq!(r.ended(&done(&r, later), 2, true, later), ended(Give::Nothing, Some(B)));
        assert_eq!(r.next_look(later), Some(later + READ_WITHIN));
        assert_eq!(r.timeout(2, true, later + Duration::from_secs(2)), None);
        assert_eq!(r.ended(&done(&r, later + Duration::from_secs(2)), 2, true, later + Duration::from_secs(2)), ended(Give::Folder, None));
    }

    #[test]
    fn pending_of_an_ended_showing_is_dropped() {
        let t = Instant::now();
        let mut r = Reads::default();
        r.summon(1, A, t, None);
        r.summon(2, B, t, None);
        // Showing 3 came from another window and was answered at once; showing 2's wait is over.
        assert_eq!(r.ended(&done(&r, t), 3, true, t), ended(Give::Nothing, None));
        assert!(!r.running());
        r.summon(4, A, t, None);
        r.summon(5, B, t, None);
        r.hide();
        assert_eq!(r.ended(&done(&r, t), 5, false, t), ended(Give::Nothing, None));
        assert!(!r.running());
    }

    #[test]
    fn stuck_same_window_is_no_answer_other_window_waits() {
        let t = Instant::now();
        let mut r = Reads::default();
        r.summon(1, A, t, None);
        let late = t + READ_WITHIN + Duration::from_secs(1);
        assert_eq!(r.timeout(1, true, late), Some(1));
        assert_eq!(r.summon(2, A, late, None), OnSummon::NoAnswer);
        assert_eq!(r.summon(3, B, late, None), OnSummon::Wait);
        // Inside its deadline, the same window waits too.
        let mut fresh = Reads::default();
        fresh.summon(1, A, t, None);
        assert_eq!(fresh.summon(2, A, t + Duration::from_secs(1), None), OnSummon::Wait);
    }

    #[test]
    fn a_read_that_finished_at_or_after_its_deadline_is_no_answer_in_either_order() {
        let t = Instant::now();
        // The completion's message is dispatched before the timer's.
        for finished in [t + READ_WITHIN, t + READ_WITHIN + Duration::from_millis(1)] {
            let mut r = Reads::default();
            r.summon(1, A, t, None);
            assert_eq!(r.ended(&done(&r, finished), 1, true, finished), ended(Give::NoAnswer, None));
            assert_eq!(r.timeout(1, true, finished + Duration::from_millis(5)), None);
            assert_eq!(r.ended(&done(&r, finished), 1, true, finished), ended(Give::Nothing, None));
        }
        // The completion finished late but its message is handled while the timer is still queued: judged by when
        // it finished, not by the time of handling.
        let mut r = Reads::default();
        r.summon(1, A, t, None);
        let late = done(&r, t + READ_WITHIN);
        assert_eq!(r.ended(&late, 1, true, t + Duration::from_millis(2_999)), ended(Give::NoAnswer, None));
        // The timer's message first: no answer, and the folder after it is not applied.
        let mut r = Reads::default();
        r.summon(1, A, t, None);
        assert_eq!(r.timeout(1, true, t + READ_WITHIN), Some(1));
        let after = t + READ_WITHIN + Duration::from_millis(1);
        assert_eq!(r.ended(&done(&r, after), 1, true, after), ended(Give::Nothing, None));
        // One unit before the deadline, the folder applies.
        let mut r = Reads::default();
        r.summon(1, A, t, None);
        let just = t + READ_WITHIN - Duration::from_nanos(1);
        assert_eq!(r.ended(&done(&r, just), 1, true, t + READ_WITHIN + Duration::from_millis(1)), ended(Give::Folder, None));
    }

    #[test]
    fn a_completion_that_cannot_be_posted_drops_the_folder_and_holds_up_nothing() {
        let t = Instant::now();
        let slot = Mutex::new(None);
        // The first read of a fresh `Reads` is read 1.
        assert!(!leave(&slot, 1, Ok("x".to_owned()), t, || false));
        let left = slot.lock().unwrap().take().unwrap();
        assert!(left.folder.is_none(), "the folder is dropped at once");
        // Another window at the next summon starts its own read instead of waiting; so does the same window.
        for key in [B, A] {
            let mut r = Reads::default();
            r.summon(1, A, t, None);
            assert_eq!(r.read_id(), Some(1));
            assert_eq!(r.summon(2, key, t + Duration::from_secs(1), Some(&left)), OnSummon::Start);
            assert_eq!(r.read_id(), Some(2));
            assert_eq!(r.next_look(t), Some(t + Duration::from_secs(1) + READ_WITHIN));
        }
        // Ended at its deadline while its showing still shows: no answer, never the dropped folder.
        let mut r = Reads::default();
        r.summon(1, A, t, None);
        assert_eq!(r.ended(&left, 1, true, t + READ_WITHIN), ended(Give::NoAnswer, None));
        // A posted completion keeps its folder for the message.
        let slot = Mutex::new(None);
        assert!(leave(&slot, 1, Ok("x".to_owned()), t, || true));
        assert!(slot.lock().unwrap().as_ref().is_some_and(|d| d.folder.is_some()));
    }

    #[test]
    fn a_read_that_ends_unposted_after_its_timeout_starts_the_waiting_one_with_no_summon() {
        let t = Instant::now();
        let slot = Mutex::new(None);
        let mut r = Reads::default();
        assert_eq!(r.summon(1, A, t, None), OnSummon::Start);
        let a = r.read_id().unwrap();
        assert_eq!(r.timeout(1, true, t + READ_WITHIN), Some(1));
        assert_eq!(r.summon(2, B, t + READ_WITHIN + Duration::from_millis(100), None), OnSummon::Wait);
        // A ends and its message cannot be posted; no summon follows.
        let ended_at = t + READ_WITHIN + Duration::from_secs(1);
        assert!(!leave(&slot, a, Ok("A".to_owned()), ended_at, || false));
        // The window thread's timer stays armed while a read runs, so it looks again.
        let look = r.next_look(ended_at).expect("the window thread still looks while A runs and B waits");
        assert!(look <= ended_at + LOOK_EVERY);
        // At that look the slot holds A's end: B's read starts.
        let finished = slot.lock().unwrap().take().expect("A's end is in the slot");
        assert_eq!(r.ended(&finished, 2, true, look), ended(Give::Nothing, Some(B)));
        assert_ne!(r.read_id(), Some(a));
        assert_eq!(r.next_look(look), Some(look + READ_WITHIN));
    }

    #[test]
    fn a_failed_posts_clean_up_leaves_a_later_reads_folder() {
        let t = Instant::now();
        let slot = Mutex::new(None);
        let mut r = Reads::default();
        assert_eq!(r.summon(1, A, t, None), OnSummon::Start);
        let a = r.read_id().unwrap();
        let mut b = None;
        let posted = leave(&slot, a, Ok("A".to_owned()), t + Duration::from_millis(1), || {
            // Between A's publish and its clean-up: a summon from B takes A's end, B's read starts and publishes.
            let finished = slot.lock().unwrap().take();
            assert_eq!(r.summon(2, B, t + Duration::from_millis(2), finished.as_ref()), OnSummon::Start);
            b = r.read_id();
            assert!(leave(&slot, b.unwrap(), Ok("B".to_owned()), t + Duration::from_millis(3), || true));
            false
        });
        assert!(!posted);
        let left = slot.lock().unwrap().take().expect("B's result stays");
        assert_eq!((Some(left.read), left.folder.as_ref().map(|f| f.as_deref())), (b, Some(Ok("B"))));
        assert_eq!(r.ended(&left, 2, true, t + Duration::from_millis(4)), ended(Give::Folder, None));
        // What an older read leaves is no end of the one that runs.
        let mut r = Reads::default();
        r.summon(1, A, t, None);
        let stale = Done { read: 0, folder: Some(Ok("old".to_owned())), at: t };
        assert_eq!(r.ended(&stale, 1, true, t), ended(Give::Nothing, None));
        assert!(r.running());
    }
}
