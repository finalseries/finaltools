//! Who writes copy path's text (03's REQ-331, SAFE-305, K-18): the clipboard history's engine whenever it started,
//! so the copy is collected with the source FinalTools and never tapped; a direct write only once the engine is
//! known to have failed to start, so no listener of this program sees it. And the system an action runs against:
//! the base system, with one deadline and the showing it started in.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ft_actions_core::action::{Failure, Outcome, Power};
use ft_actions_win::{Kind, Seen, Start, System};
use ft_clip_core::content::{Content, TextBody};
use ft_clip_win::engine::{Engine, WriteOutcome};

/// How long a file action may take from its run to its start or hand-over.
pub const RUN_WITHIN: Duration = Duration::from_secs(3);
/// How long the exit waits for copies still being handed to the engine.
pub const EXIT_WAIT: Duration = Duration::from_secs(1);

/// How many times the launcher or the history has been shown; mirrors the app's count, for action threads.
pub static SHOWINGS: AtomicU64 = AtomicU64::new(0);

/// The started engine as copy path sees it. `Closed` is final: set at exit, nothing replaces it.
pub enum Slot<E> {
    Starting,
    Ready(Arc<E>),
    Failed,
    Closed,
}

/// The slot, and how many copies hold an engine handle on a helper thread.
pub struct EngineSlot<E> {
    slot: Mutex<(Slot<E>, u32)>,
    changed: Condvar,
}

/// What a copy found in the slot once it stopped starting, or its deadline came.
pub enum Found<E> {
    Ready(Arc<E>),
    StillStarting,
    Failed,
    Closed,
}

/// One copy in flight: counted from before its helper is spawned until the helper ends, unwinds, or is dropped
/// unrun because the spawn failed.
pub struct InFlight<E>(Arc<EngineSlot<E>>);

impl<E> Drop for InFlight<E> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.0.slot.lock() {
            s.1 = s.1.saturating_sub(1);
        }
        self.0.changed.notify_all();
    }
}

impl<E> EngineSlot<E> {
    pub fn new() -> Arc<EngineSlot<E>> {
        Arc::new(EngineSlot { slot: Mutex::new((Slot::Starting, 0)), changed: Condvar::new() })
    }

    /// The engine's start ended, or will never run: `Ready` or `Failed`. A slot already `Closed` stays so.
    pub fn publish(&self, to: Slot<E>) {
        if let Ok(mut s) = self.slot.lock() {
            if !matches!(s.0, Slot::Closed) {
                s.0 = to;
            }
        }
        self.changed.notify_all();
    }

    /// At exit: new copies are refused, waiters in `Starting` return, and the slot's own engine handle is dropped.
    pub fn close(&self) {
        if let Ok(mut s) = self.slot.lock() {
            s.0 = Slot::Closed;
        }
        self.changed.notify_all();
    }

    /// Waits while the engine starts, until `deadline`.
    pub fn settled(&self, deadline: Instant) -> Found<E> {
        let Ok(mut s) = self.slot.lock() else { return Found::Closed };
        loop {
            match &s.0 {
                Slot::Ready(e) => return Found::Ready(e.clone()),
                Slot::Failed => return Found::Failed,
                Slot::Closed => return Found::Closed,
                Slot::Starting => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Found::StillStarting;
                    }
                    match self.changed.wait_timeout(s, left) {
                        Ok((g, _)) => s = g,
                        Err(_) => return Found::Closed,
                    }
                }
            }
        }
    }

    /// One more copy in flight.
    pub fn in_flight(self: &Arc<Self>) -> InFlight<E> {
        if let Ok(mut s) = self.slot.lock() {
            s.1 += 1;
        }
        InFlight(self.clone())
    }

    /// Copies in flight now.
    pub fn count(&self) -> u32 {
        self.slot.lock().map(|s| s.1).unwrap_or(0)
    }

    /// Waits until no copy is in flight, at most `within`; whether none is.
    pub fn wait_idle(&self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        let Ok(mut s) = self.slot.lock() else { return false };
        while s.1 > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            match self.changed.wait_timeout(s, left) {
                Ok((g, _)) => s = g,
                Err(_) => return false,
            }
        }
        true
    }
}

/// Runs `job` on a helper thread `spawn` makes, holding `guard` until the job ends or unwinds; when the spawn fails
/// the unrun job is dropped with the guard. Whether the helper was spawned.
pub fn on_helper<E: Send + Sync + 'static>(
    guard: InFlight<E>,
    job: impl FnOnce() + Send + 'static,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
) -> bool {
    spawn(Box::new(move || {
        let _guard = guard;
        job();
    }))
    .is_ok()
}

fn spawn_named(job: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::Builder::new().name("copy".into()).spawn(job).map(drop)
}

/// What became of one copy offered to the engine.
#[derive(Debug, PartialEq, Eq)]
pub enum HandOver<R> {
    /// The engine took it and answered in time.
    Answered(R),
    /// Nothing was handed over: the showing ended or the deadline passed before the helper claimed it.
    TooLate,
    /// No helper thread could be made; nothing was handed over.
    NoHelper,
    /// Handed over, and no answer by the deadline (or the write unwound): it may still land.
    Late,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Claim {
    Open,
    Taken,
    Refused,
}

/// Offers one copy to `engine` on a helper `spawn` makes. The helper claims the copy only while `go_ahead` holds,
/// checked as the last thing before `write`; a copy not claimed by `deadline` is refused for good, so a helper that
/// runs later hands nothing over.
pub fn hand_over<E: Send + Sync + 'static, R: Send + 'static>(
    slot: &Arc<EngineSlot<E>>,
    engine: Arc<E>,
    go_ahead: impl Fn() -> bool + Send + 'static,
    deadline: Instant,
    write: impl FnOnce(&E) -> R + Send + 'static,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
) -> HandOver<R> {
    let claim = Arc::new(Mutex::new(Claim::Open));
    let (tx, rx) = std::sync::mpsc::channel();
    let c = claim.clone();
    let job = move || {
        // The claim is the hand-over: a helper stopped between its claim and the engine call can still write after
        // a re-summon or the deadline, which is the late landing the operator accepted (section 10 item 5).
        let take = match c.lock() {
            Ok(mut c) => {
                let take = *c == Claim::Open && go_ahead();
                *c = if take { Claim::Taken } else { Claim::Refused };
                take
            }
            Err(_) => false,
        };
        if take {
            let _ = tx.send(write(&engine));
        }
    };
    if !on_helper(slot.in_flight(), job, spawn) {
        return HandOver::NoHelper;
    }
    let answer = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    if let Ok(r) = answer {
        return HandOver::Answered(r);
    }
    let Ok(mut c) = claim.lock() else { return HandOver::Late };
    if *c == Claim::Open {
        *c = Claim::Refused;
    }
    match *c {
        Claim::Taken => HandOver::Late,
        _ => HandOver::TooLate,
    }
}

/// Before `deadline`, and no showing since the one numbered `started`.
fn in_time(deadline: Instant, started: u64) -> bool {
    Instant::now() < deadline && SHOWINGS.load(Ordering::SeqCst) == started
}

/// The base system for one run: one deadline from the run, and the showing it started in.
pub struct ThisRun<'a> {
    pub base: &'a dyn System,
    pub engine: &'a Arc<EngineSlot<Engine>>,
    pub deadline: Instant,
    pub started: u64,
    /// What a direct write saw; a normal build drops it.
    pub seen: &'a (dyn Fn(Seen) + Sync),
}

impl ThisRun<'_> {
    /// The engine's own write, on a helper that holds an engine handle and checks the showing and the deadline
    /// itself right before the hand-over; the answer is awaited until the deadline.
    fn by_engine(&self, engine: Arc<Engine>, text: &str) -> Outcome {
        if !self.go_ahead() {
            return Outcome::Failed(Failure::TooLate);
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        let (deadline, started) = (self.deadline, self.started);
        let write = move |e: &Engine| e.copy_for_user(Content::Text(TextBody::new(units)));
        match hand_over(self.engine, engine, move || in_time(deadline, started), deadline, write, spawn_named) {
            HandOver::Answered(WriteOutcome::Written { .. }) => Outcome::Done,
            HandOver::Answered(WriteOutcome::Busy) | HandOver::NoHelper => Outcome::Failed(Failure::ClipboardBusy),
            HandOver::Answered(WriteOutcome::Emptied { .. }) => Outcome::Failed(Failure::ClipboardEmptied),
            HandOver::TooLate => Outcome::Failed(Failure::TooLate),
            HandOver::Late => Outcome::Failed(Failure::ClipboardLate),
        }
    }
}

impl System for ThisRun<'_> {
    fn home(&self) -> Option<String> {
        self.base.home()
    }
    fn variable(&self, name: &str) -> Option<String> {
        self.base.variable(name)
    }
    fn kind(&self, path: &Path) -> Option<Kind> {
        self.base.kind(path)
    }
    fn open_address(&self, address: &str) -> Outcome {
        self.base.open_address(address)
    }
    fn open_folder(&self, folder: &Path) -> Outcome {
        self.base.open_folder(folder)
    }
    fn select_in_folder(&self, file: &Path) -> Outcome {
        self.base.select_in_folder(file)
    }
    fn select_in_explorer(&self, path: &Path) -> Outcome {
        self.base.select_in_explorer(path)
    }
    fn power(&self, p: Power) -> Outcome {
        self.base.power(p)
    }
    fn snip(&self) -> Outcome {
        self.base.snip()
    }
    fn copy_text(&self, text: &str) -> Outcome {
        match self.engine.settled(self.deadline) {
            Found::Ready(engine) => self.by_engine(engine, text),
            Found::StillStarting => Outcome::Failed(Failure::TooLate),
            Found::Failed => ft_actions_win::write_text(text, &|| self.go_ahead(), self.seen),
            Found::Closed => Outcome::Failed(Failure::ClipboardBusy),
        }
    }
    fn find(&self, file: &str) -> Option<PathBuf> {
        self.base.find(file)
    }
    fn identify(&self, word: &str) -> Result<(PathBuf, String), Failure> {
        self.base.identify(word)
    }
    fn start(&self, s: &Start) -> Outcome {
        self.base.start(s)
    }
    /// Before the deadline, and no showing since the run.
    fn go_ahead(&self) -> bool {
        in_time(self.deadline, self.started)
    }
    fn wt_dot(&self) -> bool {
        self.base.wt_dot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_flight_guard_counts_a_failed_spawn_and_an_unwind() {
        let slot = EngineSlot::<()>::new();
        // The spawn fails and drops the unrun job: the guard goes with it.
        let ran = Arc::new(Mutex::new(false));
        let r = ran.clone();
        let spawned = on_helper(slot.in_flight(), move || *r.lock().unwrap() = true, |job| {
            assert_eq!(slot.count(), 1);
            drop(job);
            Err(std::io::Error::other("no thread"))
        });
        assert!(!spawned);
        assert!(!*ran.lock().unwrap());
        assert_eq!(slot.count(), 0);
        // The helper unwinds: counted until it has.
        let (tx, rx) = std::sync::mpsc::channel();
        let job = move || {
            rx.recv().unwrap();
            panic!("the copy helper unwinds");
        };
        let mut handle = None;
        assert!(on_helper(slot.in_flight(), job, |job| {
            handle = Some(std::thread::spawn(job));
            Ok(())
        }));
        assert_eq!(slot.count(), 1);
        assert!(!slot.wait_idle(Duration::from_millis(50)));
        tx.send(()).unwrap();
        assert!(handle.unwrap().join().is_err());
        assert_eq!(slot.count(), 0);
        assert!(slot.wait_idle(Duration::ZERO));
    }

    #[test]
    fn closed_stays_closed_after_a_late_publish() {
        let slot = EngineSlot::<()>::new();
        slot.close();
        slot.publish(Slot::Ready(Arc::new(())));
        assert!(matches!(slot.settled(Instant::now()), Found::Closed));
        slot.publish(Slot::Failed);
        assert!(matches!(slot.settled(Instant::now()), Found::Closed));
        // Before the close, a publish lands.
        let open = EngineSlot::<()>::new();
        assert!(matches!(open.settled(Instant::now()), Found::StillStarting));
        open.publish(Slot::Failed);
        assert!(matches!(open.settled(Instant::now()), Found::Failed));
    }

    #[test]
    fn a_waiter_in_starting_returns_on_close() {
        let slot = EngineSlot::<()>::new();
        let s = slot.clone();
        let waiter = std::thread::spawn(move || matches!(s.settled(Instant::now() + Duration::from_secs(30)), Found::Closed));
        std::thread::sleep(Duration::from_millis(20));
        slot.close();
        assert!(waiter.join().unwrap());
    }

    #[test]
    fn exit_wait_gives_up_after_one_second() {
        let slot = EngineSlot::<()>::new();
        let held = slot.in_flight();
        let t = Instant::now();
        assert!(!slot.wait_idle(EXIT_WAIT));
        let waited = t.elapsed();
        assert!(waited >= EXIT_WAIT && waited < EXIT_WAIT + Duration::from_millis(500), "{waited:?}");
        drop(held);
        assert!(slot.wait_idle(EXIT_WAIT));
    }

    /// A helper started in its own time, after `before` ran.
    fn late_helper(
        before: impl FnOnce() + Send + 'static,
        handle: &mut Option<std::thread::JoinHandle<()>>,
    ) -> impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()> + '_ {
        move |job| {
            *handle = Some(std::thread::spawn(move || {
                before();
                job();
            }));
            Ok(())
        }
    }

    /// A run hands a screenshot to its base system, as every other call it does not own: without the delegation the
    /// trait's default would refuse it.
    #[test]
    fn this_run_hands_snip_to_its_base() {
        struct Snips(Mutex<u32>);
        impl System for Snips {
            fn home(&self) -> Option<String> {
                None
            }
            fn variable(&self, _: &str) -> Option<String> {
                None
            }
            fn kind(&self, _: &Path) -> Option<Kind> {
                None
            }
            fn open_address(&self, _: &str) -> Outcome {
                Outcome::Failed(Failure::Refused)
            }
            fn open_folder(&self, _: &Path) -> Outcome {
                Outcome::Failed(Failure::Refused)
            }
            fn select_in_folder(&self, _: &Path) -> Outcome {
                Outcome::Failed(Failure::Refused)
            }
            fn select_in_explorer(&self, _: &Path) -> Outcome {
                Outcome::Failed(Failure::Refused)
            }
            fn snip(&self) -> Outcome {
                *self.0.lock().unwrap() += 1;
                Outcome::Done
            }
        }
        let base = Snips(Mutex::new(0));
        let engine = EngineSlot::<Engine>::new();
        let run = ThisRun { base: &base, engine: &engine, deadline: Instant::now() + RUN_WITHIN, started: 0, seen: &|_| {} };
        assert_eq!(run.snip(), Outcome::Done);
        assert_eq!(*base.0.lock().unwrap(), 1);
    }

    #[test]
    fn a_helper_that_runs_after_a_resummon_or_the_deadline_hands_nothing_over() {
        let slot = EngineSlot::<()>::new();
        // Re-summoned before the helper first runs: the helper refuses by itself, at once.
        let showings = Arc::new(AtomicU64::new(7));
        let (s, s2) = (showings.clone(), showings.clone());
        let handed = Arc::new(Mutex::new(0));
        let h = handed.clone();
        let mut helper = None;
        let deadline = Instant::now() + Duration::from_secs(30);
        let t = Instant::now();
        let got = hand_over(
            &slot,
            Arc::new(()),
            move || s.load(Ordering::SeqCst) == 7,
            deadline,
            move |_: &()| *h.lock().unwrap() += 1,
            late_helper(move || { s2.fetch_add(1, Ordering::SeqCst); }, &mut helper),
        );
        helper.unwrap().join().unwrap();
        assert_eq!(got, HandOver::TooLate);
        assert_eq!(*handed.lock().unwrap(), 0);
        assert!(t.elapsed() < Duration::from_secs(10));
        // The helper first runs after the deadline: nothing is handed over, even though the showing is the same.
        let h = handed.clone();
        let mut helper = None;
        let deadline = Instant::now() + Duration::from_millis(50);
        let got = hand_over(
            &slot,
            Arc::new(()),
            || true,
            deadline,
            move |_: &()| *h.lock().unwrap() += 1,
            late_helper(|| std::thread::sleep(Duration::from_millis(200)), &mut helper),
        );
        assert_eq!(got, HandOver::TooLate);
        helper.unwrap().join().unwrap();
        assert_eq!(*handed.lock().unwrap(), 0);
        assert_eq!(slot.count(), 0);
        // In time and in the same showing: handed over once, and its answer comes back.
        let h = handed.clone();
        let mut helper = None;
        let got = hand_over(
            &slot,
            Arc::new(()),
            || true,
            Instant::now() + Duration::from_secs(30),
            move |_: &()| {
                *h.lock().unwrap() += 1;
                "written"
            },
            late_helper(|| (), &mut helper),
        );
        helper.unwrap().join().unwrap();
        assert_eq!(got, HandOver::Answered("written"));
        assert_eq!(*handed.lock().unwrap(), 1);
    }
}
