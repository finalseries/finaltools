//! The clipboard thread `clip-io` (plan 1.4): a message-only window, the only one in the program that opens the
//! system clipboard, for reads and writes alike.
//!
//! - **Listening** (REQ-201, PERF-206): `AddClipboardFormatListener`; work starts only on `WM_CLIPBOARDUPDATE`,
//!   and an idle thread waits in `GetMessageW` with no timer.
//! - **Telling writes apart** (REQ-209, REQ-285): a write runs as one sequence on this thread, and the sequence
//!   number is read right after `CloseClipboard`, before the thread handles any message, and kept in a table with
//!   the write's purpose (design.md section 5). An update whose number is in the table, or that finds this window
//!   the clipboard owner, is this program's own; any other number is another program's copy. No marker format
//!   is ever put on the clipboard (WIN-208).
//! - **A write never hides a copy**: before a write empties the clipboard, content another program put there
//!   whose update is still queued or whose read waits on a retry is read first, while the clipboard is open
//!   (S3's racing writer).
//! - **Start and recording switched on** (REQ-205, REQ-208): the last handled number is set to the current one,
//!   so what is already on the clipboard is not captured.
//! - **Contention** (REQ-204, REQ-286): a failed `OpenClipboard` is retried on timer messages at 0, 5, 10, 20,
//!   40, 80, 160 and 320 ms and then every 100 ms up to the deadline: 800 ms for a read, 500 ms for a write. The
//!   thread keeps handling messages meanwhile, so programs waiting on it are never kept waiting.
//! - **Images** (S1): written as a delayed `CF_BITMAP`; `WM_RENDERFORMAT` and `WM_RENDERALLFORMATS` render it from
//!   the item's pixel file.
//! - **Lock, sleep, remote desktop** (WIN-209): on unlock, reconnect, switch back and resume the listener is
//!   removed and added again and the sequence number compared; a number not handled yet runs the normal path
//!   once.
//! - **The tap** (03's REQ-325 to REQ-327): with a [`Tap`] that wants copies, each update's message time is noted
//!   and its clipboard owner read (no open), and every read that passed ② to ④ hands the tap its text or paths
//!   after `CloseClipboard`. With recording off the copy is read for the tap alone: the update stream stays
//!   `main`'s, the clipboard is opened once per copy, and no picture is read. A read for the tap alone is never run
//!   inside a write of this program.

mod global;
mod read;
mod write;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use ft_clip_core::capture::{Decision, Skip};
use ft_clip_core::content::Content;
use ft_clip_core::model::ItemId;
use ft_clip_core::settings::ClipSettings;
use ft_win_common::util::{guarded, log};

use crate::tap::{Brought, Owner, Tap, Tick, WM_TAP};
use windows::core::w;
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification, HPOWERNOTIFY};
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageTime, GetMessageW, GetWindowLongPtrW, KillTimer, PostMessageW,
    PostQuitMessage, RegisterClassExW, SetTimer, SetWindowLongPtrW, TranslateMessage, DEVICE_NOTIFY_WINDOW_HANDLE, GWLP_USERDATA,
    HWND_MESSAGE, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLIPBOARDUPDATE,
    WM_DESTROY, WM_DESTROYCLIPBOARD, WM_POWERBROADCAST, WM_RENDERALLFORMATS, WM_RENDERFORMAT, WM_TIMER, WM_WTSSESSION_CHANGE,
    WNDCLASSEXW, WTS_CONSOLE_CONNECT, WTS_REMOTE_CONNECT, WTS_SESSION_UNLOCK,
};

pub(crate) use read::{capture_for_tap, Captured, Origin};
use read::{cf, ReadResult};
pub(crate) use write::{RenderSource, WriteContent};
pub use write::WriteFault;
use write::{Prepared, Put};

/// The declared deadline of a read the clipboard is too busy for (REQ-204).
pub const READ_DEADLINE_MS: u64 = 800;
/// The declared deadline of a write the clipboard is too busy for (REQ-286).
pub const WRITE_DEADLINE_MS: u64 = 500;

/// The first attempts, in ms after the first one; then one every 100 ms (plan 1.4).
const SCHEDULE: [u64; 8] = [0, 5, 10, 20, 40, 80, 160, 320];

/// When attempt `n` (from 0) to open the clipboard is due, in ms after attempt 0, under a deadline: the
/// schedule's instants before the deadline, then one at the deadline itself, then none.
pub fn attempt_at(n: usize, deadline_ms: u64) -> Option<u64> {
    let at = |n: usize| if n < SCHEDULE.len() { SCHEDULE[n] } else { SCHEDULE[SCHEDULE.len() - 1] + 100 * (n - SCHEDULE.len() + 1) as u64 };
    let t = at(n);
    if t < deadline_ms {
        Some(t)
    } else if n == 0 || at(n - 1) < deadline_ms {
        Some(deadline_ms)
    } else {
        None
    }
}

/// What the program did with one update of the system clipboard, by its sequence number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// The number was handled already: a second update for one change.
    Repeat,
    /// A write of this program that is not a copy: a take, or the emptying of a take that failed (REQ-285,
    /// REQ-286).
    Own,
    /// Not collected before the engine was asked (REQ-214 ① to ④), or the content could not be read.
    Skipped(Skip),
    /// The clipboard stayed busy past the read deadline; the copy is given up (REQ-204).
    GaveUp,
    /// The engine decided it (REQ-214 ⑤, ⑥).
    Decided(Decision),
}

/// The outcome of a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    /// Every format was set; `seq` is the sequence number registered for it.
    Written { seq: u32 },
    /// The clipboard stayed busy past the write deadline; nothing was changed (REQ-286).
    Busy,
    /// The clipboard was emptied and a format could not be set; it is left empty, and `seq` is registered as this
    /// program's own, so the emptying is not a copy (REQ-286).
    Emptied { seq: u32 },
}

/// Why a write is made.
pub(crate) enum Purpose {
    /// A take: not a copy (REQ-285).
    Take,
    /// A write FinalTools makes at the user's request: collected as a copy from FinalTools (REQ-209).
    ForUser(Content),
}

/// What the clipboard thread tells the engine, in the order it happens.
pub(crate) enum FromIo {
    Update { seq: u32, outcome: UpdateOutcome },
    /// A copy admitted past ② to ④, for the engine to decide.
    Copy { seq: u32, captured: Captured },
    /// The listener was removed and added again (WIN-209); `changed` when the number had moved meanwhile.
    Reregistered { changed: bool },
}

/// Test switches of the clipboard thread.
#[doc(hidden)]
#[derive(Default)]
pub struct IoHooks {
    /// Runs first on the clipboard thread, before any window exists; the thread stops when it returns false.
    /// Headless tests join their private window station's desktop here (plan 4.1, S9).
    pub thread_start: Option<Box<dyn FnOnce() -> bool + Send>>,
    /// Fails a `SetClipboardData` of a write after `EmptyClipboard` (CP-17).
    pub write_fault: Option<WriteFault>,
    /// When set, the next write does not register its number, so only the owner check tells it is this
    /// program's own. Cleared when used.
    pub forget_next_number: Option<Arc<AtomicBool>>,
    /// When set to a non-zero process id, copies are attributed to that process instead of the one of the
    /// foreground window: a private desktop has no foreground window.
    pub foreground: Option<Arc<AtomicU32>>,
}

enum Request {
    Write { content: WriteContent, purpose: Purpose, reply: SyncSender<WriteOutcome> },
    /// Renders the delayed image of `id` now, if it is on the clipboard, before its pixel file is removed
    /// (REQ-291: deleting an item does not change the clipboard).
    Materialise { id: ItemId, reply: SyncSender<WriteOutcome> },
    CatchUp,
    Resync,
    Unlisten,
    Stop,
}

/// What the clipboard thread and its callers share.
pub(crate) struct Shared {
    pub(crate) settings: Mutex<ClipSettings>,
    /// The item whose image is on the clipboard as a delayed format.
    pub(crate) delayed: Mutex<Option<ItemId>>,
    /// What 03 may bring in; `None` leaves this thread exactly as it was before the tap.
    pub(crate) tap: Option<Arc<Tap>>,
}

/// The handle of the clipboard thread.
pub(crate) struct Io {
    hwnd: isize,
    requests: Sender<Request>,
    thread: Option<JoinHandle<()>>,
    pub(crate) shared: Arc<Shared>,
}

const WM_REQUEST: u32 = WM_APP + 1;
const TIMER_READ: usize = 1;
const TIMER_WRITE: usize = 2;
const TIMER_TAP: usize = 3;

impl Io {
    /// Starts the thread; returns once it listens. `sink` receives everything the thread tells the engine.
    pub(crate) fn start(settings: ClipSettings, sink: Box<dyn Fn(FromIo) + Send>, hooks: IoHooks, tap: Option<Arc<Tap>>) -> Result<Io, String> {
        let shared = Arc::new(Shared { settings: Mutex::new(settings), delayed: Mutex::new(None), tap });
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("clip-io".into())
            .spawn(move || run(ready_tx, rx, sink, thread_shared, hooks))
            .map_err(|e| format!("clip-io thread: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(hwnd)) => Ok(Io { hwnd, requests: tx, thread: Some(thread), shared }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err("clip-io thread ended before it listened".into())
            }
        }
    }

    fn request(&self, r: Request) -> bool {
        if self.requests.send(r).is_err() {
            return false;
        }
        // SAFETY: posting to the window of the clipboard thread; a window that is gone only makes this fail.
        unsafe { PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_REQUEST, WPARAM(0), LPARAM(0)) }.is_ok()
    }

    /// Writes `content` and waits for the outcome.
    pub(crate) fn write(&self, content: WriteContent, purpose: Purpose) -> WriteOutcome {
        let (tx, rx) = mpsc::sync_channel(1);
        if !self.request(Request::Write { content, purpose, reply: tx }) {
            return WriteOutcome::Busy;
        }
        rx.recv().unwrap_or(WriteOutcome::Busy)
    }

    /// Renders the delayed image of `id` onto the clipboard now, if it is there.
    pub(crate) fn materialise(&self, id: ItemId) {
        let (tx, rx) = mpsc::sync_channel(1);
        if self.request(Request::Materialise { id, reply: tx }) {
            let _ = rx.recv();
        }
    }

    /// Compares the sequence number with the last handled one and handles a change no update reported.
    pub(crate) fn catch_up(&self) {
        self.request(Request::CatchUp);
    }

    /// Recording was switched on: what is on the clipboard now is not captured (REQ-208).
    pub(crate) fn resync(&self) {
        self.request(Request::Resync);
    }

    /// Removes the listener without adding it again, as if the system had dropped it. Tests only.
    pub(crate) fn unlisten(&self) {
        self.request(Request::Unlisten);
    }

    /// Posts a message to the clipboard thread's window, as the system would. Tests only.
    pub(crate) fn post(&self, msg: u32, wparam: usize) -> bool {
        // SAFETY: posting to the window of the clipboard thread.
        unsafe { PostMessageW(Some(HWND(self.hwnd as *mut _)), msg, WPARAM(wparam), LPARAM(0)) }.is_ok()
    }

    pub(crate) fn delayed(&self) -> Option<ItemId> {
        self.shared.delayed.lock().ok().and_then(|d| *d)
    }

    pub(crate) fn stop(&mut self) {
        if let Some(t) = self.thread.take() {
            self.request(Request::Stop);
            let _ = t.join();
        }
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An entry of the table of own writes.
enum Own {
    /// Not a copy.
    Ignore,
    /// Collected as FinalTools' copy, from the content written; never read back.
    ForUser(Content),
}

#[derive(Clone, Copy)]
struct PendingRead {
    seq: u32,
    start: Instant,
    attempt: usize,
}

enum Job {
    Put { prepared: Prepared, purpose: Purpose },
    Materialise(ItemId),
}

struct PendingWrite {
    job: Job,
    start: Instant,
    attempt: usize,
    reply: SyncSender<WriteOutcome>,
}

/// The state of the clipboard thread's window. Everything is in cells, borrowed only between Windows calls:
/// a call such as `EmptyClipboard` can send this window a message while it runs.
struct IoWindow {
    hwnd: HWND,
    requests: Receiver<Request>,
    sink: Box<dyn Fn(FromIo) + Send>,
    shared: Arc<Shared>,
    fault: Option<WriteFault>,
    forget_next: Option<Arc<AtomicBool>>,
    foreground: Option<Arc<AtomicU32>>,
    last_handled: Cell<u32>,
    own: RefCell<BTreeMap<u32, Own>>,
    read: Cell<Option<PendingRead>>,
    /// The read waiting or under way is for the tap alone (recording off): it never reaches the engine.
    peek: Cell<bool>,
    write: RefCell<Option<PendingWrite>>,
    render: RefCell<Option<RenderSource>>,
    power: Cell<Option<HPOWERNOTIFY>>,
}

/// The time of the message being handled, on the message clock.
fn now() -> Tick {
    // SAFETY: a plain query about this thread's current message.
    unsafe { GetMessageTime() as u32 }
}

fn seq() -> u32 {
    // SAFETY: a plain query.
    unsafe { GetClipboardSequenceNumber() }
}

fn class() -> windows::core::PCWSTR {
    static CLASS: OnceLock<()> = OnceLock::new();
    let name = w!("FtClipIo");
    CLASS.get_or_init(|| {
        // SAFETY: a window class of this module, registered once; its procedure lives for the program.
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: instance,
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    });
    name
}

fn run(
    ready: SyncSender<Result<isize, String>>,
    requests: Receiver<Request>,
    sink: Box<dyn Fn(FromIo) + Send>,
    shared: Arc<Shared>,
    mut hooks: IoHooks,
) {
    if let Some(start) = hooks.thread_start.take() {
        if !start() {
            let _ = ready.send(Err("the clipboard thread's start hook refused".into()));
            return;
        }
    }
    // SAFETY: the window, its state and its message loop all belong to this thread. The state is freed only
    // after the loop ended and the window is gone.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class(),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                let _ = ready.send(Err(format!("clip-io window: {e}")));
                return;
            }
        };
        let tap = shared.tap.clone();
        let state = Box::into_raw(Box::new(IoWindow {
            hwnd,
            requests,
            sink,
            shared,
            fault: hooks.write_fault.take(),
            forget_next: hooks.forget_next_number.take(),
            foreground: hooks.foreground.take(),
            last_handled: Cell::new(seq()),
            own: RefCell::new(BTreeMap::new()),
            read: Cell::new(None),
            peek: Cell::new(false),
            write: RefCell::new(None),
            render: RefCell::new(None),
            power: Cell::new(None),
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
        if let Err(e) = AddClipboardFormatListener(hwnd) {
            let _ = DestroyWindow(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(state));
            let _ = ready.send(Err(format!("clipboard listener: {e}")));
            return;
        }
        if WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_err() {
            log("clip-io: session notifications not available");
        }
        match RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE) {
            Ok(h) => (*state).power.set(Some(h)),
            Err(_) => log("clip-io: resume notifications not available"),
        }
        if let Some(tap) = tap {
            tap.listen(hwnd.0 as isize);
        }
        let _ = ready.send(Ok(hwnd.0 as isize));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(state));
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: the pointer was set by `run` on this thread and stays valid until the loop has ended.
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const IoWindow;
        if !p.is_null() {
            let w = &*p;
            if let Some(Some(r)) = guarded("clip-io", || w.handle(msg, wp)) {
                return r;
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

impl IoWindow {
    /// Handles one message; `None` leaves it to the default procedure.
    fn handle(&self, msg: u32, wp: WPARAM) -> Option<LRESULT> {
        match msg {
            WM_CLIPBOARDUPDATE => {
                let n = seq();
                if let Some(tap) = self.tap() {
                    tap.heard(n, now());
                    self.arm_tap(tap.expire(now()));
                }
                self.handle_number(n);
            }
            WM_TIMER if wp.0 == TIMER_READ => {
                self.kill_timer(TIMER_READ);
                self.try_read();
            }
            WM_TIMER if wp.0 == TIMER_WRITE => {
                self.kill_timer(TIMER_WRITE);
                self.try_write();
            }
            WM_TIMER if wp.0 == TIMER_TAP => {
                self.kill_timer(TIMER_TAP);
                if let Some(tap) = self.tap() {
                    self.arm_tap(tap.expire(now()));
                }
            }
            WM_TAP => {
                if let Some(tap) = self.tap() {
                    self.arm_tap(tap.expire(now()));
                }
            }
            WM_RENDERFORMAT => {
                if wp.0 as u32 == cf::BITMAP {
                    self.render_now();
                }
            }
            WM_RENDERALLFORMATS => self.render_all(),
            WM_DESTROYCLIPBOARD => self.set_render(None),
            WM_WTSSESSION_CHANGE => {
                if [WTS_SESSION_UNLOCK, WTS_REMOTE_CONNECT, WTS_CONSOLE_CONNECT].contains(&(wp.0 as u32)) {
                    self.reregister();
                }
            }
            WM_POWERBROADCAST => {
                if [PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND].contains(&(wp.0 as u32)) {
                    self.reregister();
                }
                return Some(LRESULT(1));
            }
            WM_REQUEST => {
                while let Ok(r) = self.requests.try_recv() {
                    self.request(r);
                }
            }
            WM_DESTROY => {
                // The tap no longer posts limit changes to a window that is gone.
                if let Some(tap) = self.tap() {
                    tap.unlisten(self.hwnd.0 as isize);
                }
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn request(&self, r: Request) {
        match r {
            Request::Write { content, purpose, reply } => {
                if self.write.borrow().is_some() {
                    let _ = reply.send(WriteOutcome::Busy);
                    return;
                }
                match write::prepare(content) {
                    Some(prepared) => self.begin_write(Job::Put { prepared, purpose }, reply),
                    None => {
                        log("clip-io: a write could not be prepared (memory)");
                        let _ = reply.send(WriteOutcome::Busy);
                    }
                }
            }
            Request::Materialise { id, reply } => {
                if self.render.borrow().as_ref().is_some_and(|r| r.id == id) && self.write.borrow().is_none() {
                    self.begin_write(Job::Materialise(id), reply);
                } else {
                    let _ = reply.send(WriteOutcome::Written { seq: seq() });
                }
            }
            Request::CatchUp => {
                let n = seq();
                if n != self.last_handled.get() {
                    self.handle_number(n);
                }
            }
            Request::Resync => {
                let n = seq();
                self.last_handled.set(n);
                // A read for the tap alone whose number is still current goes on: it stays out of the history.
                let tap_read = self.peek.get() && self.read.get().is_some_and(|p| p.seq == n);
                if !tap_read {
                    self.read.set(None);
                    self.peek.set(false);
                    self.kill_timer(TIMER_READ);
                }
            }
            Request::Unlisten => {
                // SAFETY: this thread's window.
                let _ = unsafe { RemoveClipboardFormatListener(self.hwnd) };
            }
            Request::Stop => self.stop(),
        }
    }

    fn stop(&self) {
        // SAFETY: this thread's window and registrations.
        unsafe {
            let _ = RemoveClipboardFormatListener(self.hwnd);
            let _ = WTSUnRegisterSessionNotification(self.hwnd);
            if let Some(h) = self.power.take() {
                let _ = UnregisterSuspendResumeNotification(h);
            }
            self.kill_timer(TIMER_READ);
            self.kill_timer(TIMER_WRITE);
            self.kill_timer(TIMER_TAP);
            if let Some(w) = self.write.borrow_mut().take() {
                let _ = w.reply.send(WriteOutcome::Busy);
            }
            // The system sends WM_RENDERALLFORMATS first when a delayed image of ours is on the clipboard.
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn emit(&self, seq: u32, outcome: UpdateOutcome) {
        (self.sink)(FromIo::Update { seq, outcome });
    }

    fn tap(&self) -> Option<&Tap> {
        self.shared.tap.as_deref()
    }

    /// A tap that wants copies.
    fn wanted(&self) -> Option<&Tap> {
        self.tap().filter(|t| t.wanted())
    }

    /// Who owns the clipboard for number `n`: read with no open, then the number read again.
    fn owner_of(&self, n: u32) -> Owner {
        // SAFETY: a plain query.
        let owner = unsafe { GetClipboardOwner() }.ok().filter(|o| !o.is_invalid());
        match owner {
            _ if seq() != n => Owner::Unknown,
            None => Owner::None,
            Some(o) if o == self.hwnd => Owner::Us,
            Some(_) => Owner::Program,
        }
    }

    /// Tells the tap who owns number `n`, when it wants copies.
    fn see(&self, n: u32) {
        if let Some(tap) = self.wanted() {
            tap.seen(n, self.owner_of(n));
        }
    }

    /// Hands the tap a read of number `n` that passed ② to ④; the clipboard is closed.
    fn put_tap(&self, n: u32, brought: Option<Brought>) {
        if let (Some(tap), Some(b)) = (self.tap(), brought) {
            self.arm_tap(tap.put(n, b, now()));
        }
    }

    /// The expiry timer of what the tap keeps: due in `ms`, or not needed (then stopped). A timer that cannot be
    /// armed ends the tap's copy at once.
    fn arm_tap(&self, ms: Option<u32>) {
        match ms {
            Some(ms) => {
                // SAFETY: a timer of this thread's window, delivered as WM_TIMER.
                if unsafe { SetTimer(Some(self.hwnd), TIMER_TAP, ms.max(1), None) } == 0 {
                    if let Some(tap) = self.tap() {
                        tap.unscheduled();
                    }
                }
            }
            None => self.kill_timer(TIMER_TAP),
        }
    }

    fn owner_is_us(&self) -> bool {
        // SAFETY: a plain query.
        unsafe { GetClipboardOwner() }.is_ok_and(|o| o == self.hwnd)
    }

    fn kill_timer(&self, id: usize) {
        // SAFETY: a timer of this thread's window; killing one that is not set fails harmlessly.
        let _ = unsafe { KillTimer(Some(self.hwnd), id) };
    }

    fn set_timer(&self, id: usize, start: Instant, at_ms: u64) {
        let elapsed = start.elapsed().as_millis() as u64;
        let delay = at_ms.saturating_sub(elapsed).max(1);
        // SAFETY: a timer of this thread's window, delivered as WM_TIMER.
        unsafe { SetTimer(Some(self.hwnd), id, delay as u32, None) };
    }

    /// An update, or a number found by a catch-up: tells own writes from copies (plan 1.4).
    fn handle_number(&self, n: u32) {
        self.see(n);
        if n == self.last_handled.get() {
            self.emit(n, UpdateOutcome::Repeat);
            return;
        }
        if self.admit(n) {
            self.read.set(Some(PendingRead { seq: n, start: Instant::now(), attempt: 0 }));
            self.kill_timer(TIMER_READ);
            self.try_read();
        }
    }

    /// Takes `n` as handled and settles it unless the clipboard must be read: this program's own write, or
    /// recording off. True when the content must be read.
    fn admit(&self, n: u32) -> bool {
        self.last_handled.set(n);
        self.read.set(None);
        self.peek.set(false);
        self.kill_timer(TIMER_READ);
        let entry = {
            let mut own = self.own.borrow_mut();
            let entry = own.remove(&n);
            // Entries at or below the last handled number are discarded.
            own.retain(|&k, _| k > n);
            entry
        };
        if entry.is_some() || self.owner_is_us() {
            match entry {
                Some(Own::ForUser(content)) => (self.sink)(FromIo::Copy { seq: n, captured: Captured::for_user(content) }),
                _ => self.emit(n, UpdateOutcome::Own),
            }
            return false;
        }
        let record = self.shared.settings.lock().map(|s| s.record).unwrap_or(true);
        if !record {
            // Stage ①: the history never sees it (REQ-208). Only a tap that wants copies has it read, for itself.
            self.emit(n, UpdateOutcome::Skipped(Skip::Off));
            let peek = self.wanted().is_some();
            self.peek.set(peek);
            return peek;
        }
        true
    }

    /// Reads update `n` with the clipboard already open on this thread and `n` its current number. Returns what
    /// the tap may keep of it, for the caller to hand over once the clipboard is closed.
    fn read_open(&self, n: u32) -> Option<Brought> {
        self.read.set(None);
        self.kill_timer(TIMER_READ);
        let settings = self.shared.settings.lock().map(|s| *s).unwrap_or_default();
        if self.peek.take() {
            return read::capture_for_tap(&settings).and_then(|c| Brought::of(&c));
        }
        let mut result = read::capture(&settings);
        if let (ReadResult::Captured(c), Some(f)) = (&mut result, &self.foreground) {
            let pid = f.load(Ordering::SeqCst);
            if pid != 0 {
                c.origin = Origin::Foreground(Some(pid));
            }
        }
        let brought = match &result {
            ReadResult::Captured(c) if self.wanted().is_some() => Brought::of(&c.content),
            _ => None,
        };
        self.deliver(n, result);
        brought
    }

    fn deliver(&self, n: u32, result: ReadResult) {
        match result {
            ReadResult::Skipped(s) => self.emit(n, UpdateOutcome::Skipped(s)),
            ReadResult::Captured(captured) => (self.sink)(FromIo::Copy { seq: n, captured }),
        }
    }

    /// Before a write replaces the clipboard's content: content another program put there that is not handled
    /// yet (its update still queued, or its read waiting on a retry) is read first, while the clipboard is
    /// open, so a take never hides a copy (S3's racing writer).
    ///
    /// A read for the tap alone, waiting or admitted here, is dropped instead: it is never run inside the write.
    /// What a read for the history gives the tap is returned, to keep only if the write changes nothing.
    fn before_write(&self) -> Option<(u32, Brought)> {
        let n = seq();
        self.see(n);
        let pending = self.read.get().is_some_and(|p| p.seq == n);
        if pending || (n != self.last_handled.get() && self.admit(n)) {
            if self.peek.take() {
                self.read.set(None);
                self.kill_timer(TIMER_READ);
                return None;
            }
            return self.read_open(n).map(|b| (n, b));
        }
        None
    }

    fn try_read(&self) {
        let Some(mut p) = self.read.get() else { return };
        if self.peek.get() && self.wanted().is_none() {
            // Bring-in was switched off while a read for the tap alone waited: the clipboard is not opened.
            self.read.set(None);
            self.peek.set(false);
            self.kill_timer(TIMER_READ);
            return;
        }
        // SAFETY: opening on this thread's window; closed below on every path.
        if unsafe { OpenClipboard(Some(self.hwnd)) }.is_err() {
            crate::diag::refused("a read");
            p.attempt += 1;
            match attempt_at(p.attempt, READ_DEADLINE_MS) {
                Some(at) => {
                    self.read.set(Some(p));
                    self.set_timer(TIMER_READ, p.start, at);
                }
                None => {
                    self.read.set(None);
                    if self.peek.take() {
                        // A read for the tap alone: the update was settled as `Skipped(Off)` already.
                        return;
                    }
                    log(&format!("clip-io: read of update {} given up: the clipboard stayed busy {READ_DEADLINE_MS} ms", p.seq));
                    self.emit(p.seq, UpdateOutcome::GaveUp);
                }
            }
            return;
        }
        let from = crate::diag::now();
        let now = seq();
        if now != p.seq {
            // The content changed while the read waited: read the new content, with a new deadline.
            // SAFETY: opened above.
            let _ = unsafe { CloseClipboard() };
            crate::diag::held("a read found changed", from);
            self.read.set(None);
            if self.peek.take() {
                // A read for the tap alone: the new number is handled by its own update message, as without the
                // tap, which also gives it its time.
                return;
            }
            self.handle_number(now);
            return;
        }
        let brought = self.read_open(p.seq);
        // SAFETY: opened above.
        let _ = unsafe { CloseClipboard() };
        crate::diag::held("a read", from);
        self.put_tap(p.seq, brought);
    }

    fn begin_write(&self, job: Job, reply: SyncSender<WriteOutcome>) {
        *self.write.borrow_mut() = Some(PendingWrite { job, start: Instant::now(), attempt: 0, reply });
        self.kill_timer(TIMER_WRITE);
        self.try_write();
    }

    /// Keeps a number as this program's own, unless a test asked to forget the next one.
    fn register(&self, n: u32, entry: Own) {
        if self.forget_next.as_ref().is_some_and(|f| f.swap(false, Ordering::SeqCst)) {
            return;
        }
        self.own.borrow_mut().insert(n, entry);
    }

    fn try_write(&self) {
        let Some(mut w) = self.write.borrow_mut().take() else { return };
        // SAFETY: opening on this thread's window; closed below on every path.
        if unsafe { OpenClipboard(Some(self.hwnd)) }.is_err() {
            crate::diag::refused("a write");
            w.attempt += 1;
            match attempt_at(w.attempt, WRITE_DEADLINE_MS) {
                Some(at) => {
                    let start = w.start;
                    *self.write.borrow_mut() = Some(w);
                    self.set_timer(TIMER_WRITE, start, at);
                }
                None => {
                    log(&format!("clip-io: write given up: the clipboard stayed busy {WRITE_DEADLINE_MS} ms"));
                    let _ = w.reply.send(WriteOutcome::Busy);
                }
            }
            return;
        }
        let from = crate::diag::now();
        let why = match &w.job {
            Job::Put { purpose: Purpose::Take, .. } => "a take's write",
            Job::Put { .. } => "a write",
            Job::Materialise(_) => "a delayed image's rendering",
        };
        let outcome = match w.job {
            Job::Put { prepared, purpose } => {
                let read = self.before_write();
                let render = prepared.render.clone();
                match write::put(prepared, self.fault.as_ref()) {
                    Put::NotEmptied => {
                        // SAFETY: opened above.
                        let _ = unsafe { CloseClipboard() };
                        // Nothing changed: the copy read first is still the clipboard's.
                        if let Some((n, b)) = read {
                            self.put_tap(n, Some(b));
                        }
                        WriteOutcome::Busy
                    }
                    Put::Emptied => {
                        // SAFETY: opened above. The number is read right after the close (plan 1.4).
                        let n = unsafe {
                            let _ = CloseClipboard();
                            GetClipboardSequenceNumber()
                        };
                        self.register(n, Own::Ignore);
                        self.set_render(None);
                        log("clip-io: a write failed after the clipboard was emptied; it is left empty");
                        WriteOutcome::Emptied { seq: n }
                    }
                    Put::Set => {
                        // SAFETY: opened above. The number is read right after the close, before this thread
                        // handles any message, so no other program's write can come between (design.md 5).
                        let n = unsafe {
                            let _ = CloseClipboard();
                            GetClipboardSequenceNumber()
                        };
                        let entry = match purpose {
                            Purpose::Take => Own::Ignore,
                            Purpose::ForUser(c) => Own::ForUser(c),
                        };
                        self.register(n, entry);
                        if render.is_some() {
                            self.set_render(render);
                        }
                        WriteOutcome::Written { seq: n }
                    }
                }
            }
            Job::Materialise(id) => {
                let src = self.render.borrow().clone().filter(|r| r.id == id);
                let ours = src.is_some() && self.owner_is_us();
                if let (true, Some(src)) = (ours, src) {
                    match write::render(&src) {
                        Some(b) => {
                            write::set_bitmap(b);
                        }
                        None => log("clip-io: a delayed image could not be rendered before its removal"),
                    }
                }
                // SAFETY: opened above; the number right after the close.
                let n = unsafe {
                    let _ = CloseClipboard();
                    GetClipboardSequenceNumber()
                };
                if ours {
                    self.register(n, Own::Ignore);
                    self.set_render(None);
                }
                WriteOutcome::Written { seq: n }
            }
        };
        // Every path above has closed the clipboard; what ran after the close takes microseconds.
        crate::diag::held(why, from);
        if why == "a take's write" {
            crate::diag::watch_after_write();
        }
        let _ = w.reply.send(outcome);
    }

    fn set_render(&self, r: Option<RenderSource>) {
        let id = r.as_ref().map(|r| r.id);
        *self.render.borrow_mut() = r;
        if let Ok(mut d) = self.shared.delayed.lock() {
            *d = id;
        }
    }

    /// `WM_RENDERFORMAT`: a program asked for the delayed image; the clipboard is already open for it.
    fn render_now(&self) {
        let Some(src) = self.render.borrow().clone() else { return };
        match write::render(&src) {
            Some(b) => {
                if !write::set_bitmap(b) {
                    log("clip-io: a rendered image was refused");
                }
            }
            None => log(&format!("clip-io: the pixels of item {} could not be rendered", src.id.0)),
        }
    }

    /// `WM_RENDERALLFORMATS`: the window is going away while its delayed image is on the clipboard.
    fn render_all(&self) {
        // SAFETY: opening on this thread's window; closed right after.
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_err() {
                crate::diag::refused("rendering all formats");
                return;
            }
            let from = crate::diag::now();
            if self.owner_is_us() {
                self.render_now();
            }
            let _ = CloseClipboard();
            crate::diag::held("rendering all formats", from);
        }
        self.register(seq(), Own::Ignore);
        self.set_render(None);
    }

    /// WIN-209: the listener removed and added again, then the number compared.
    fn reregister(&self) {
        // SAFETY: this thread's window.
        unsafe {
            let _ = RemoveClipboardFormatListener(self.hwnd);
            if AddClipboardFormatListener(self.hwnd).is_err() {
                log("clip-io: the clipboard listener could not be added again");
            }
        }
        let n = seq();
        let changed = n != self.last_handled.get();
        (self.sink)(FromIo::Reregistered { changed });
        if changed {
            self.handle_number(n);
        }
    }
}
