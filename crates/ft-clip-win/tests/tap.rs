//! 03's tap on the clipboard thread (03's REQ-325 to REQ-327, SAFE-303), on the private window station: what it
//! is handed with recording on and off, what it never is, and that the update stream and the clipboard opens stay
//! `main`'s without it or with bring-in off. Every test runs in a child process (`kit::child`).

#[macro_use]
mod kit;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ft_clip_core::capture::{Decision, Skip, EXCLUDE_FROM_MONITOR};
use ft_clip_core::settings::{ClipSettings, TakeMode};
use ft_clip_win::engine::{Event, UpdateOutcome, WriteOutcome};
use ft_clip_win::tap::{Brought, Offered, Tap};
use ft_clip_win::{IoHooks, WriteFault};
use kit::clip::{self, cf, Fmt};
use kit::*;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, RegisterClassExW,
    HWND_MESSAGE, MSG, PM_REMOVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLIPBOARDUPDATE, WM_QUIT, WM_RENDERALLFORMATS, WM_RENDERFORMAT,
    WNDCLASSEXW,
};

/// Bring-in at its default limit.
const LIMIT: Duration = Duration::from_secs(3);

/// The message clock now: the time of a message this thread posts to itself, the clock the clipboard thread's
/// update messages and the launcher's summon messages carry.
fn tick() -> u32 {
    const PROBE: u32 = WM_APP + 7;
    // SAFETY: a message posted to this thread's own queue and removed at once.
    unsafe {
        PostThreadMessageW(GetCurrentThreadId(), PROBE, WPARAM(0), LPARAM(0)).expect("post to this thread");
        let mut msg = MSG::default();
        assert!(PeekMessageW(&mut msg, None, PROBE, PROBE, PM_REMOVE).as_bool(), "the posted message");
        msg.time
    }
}

fn tap_with(limit: Option<Duration>) -> Arc<Tap> {
    let t = Arc::new(Tap::default());
    t.want(limit);
    t
}

fn record_off() -> ClipSettings {
    ClipSettings { record: false, ..ClipSettings::default() }
}

fn taken(t: &Tap) -> Option<Offered> {
    t.take(tick())
}

/// The offer a copy just handled gives, waited for: the io thread hands the tap its read after `CloseClipboard`,
/// which can come after the update's outcome reaches the test. A take with nothing kept yet changes nothing. `None`
/// only when nothing is offered within [`PATIENCE`].
fn offered(t: &Tap) -> Option<Offered> {
    let end = Instant::now() + PATIENCE;
    loop {
        let o = taken(t);
        if o.is_some() || Instant::now() >= end {
            return o;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn text_of(o: Option<Offered>) -> Option<String> {
    match o.map(|o| o.content) {
        Some(Brought::Text(s)) => Some(s),
        Some(Brought::Files(p)) => panic!("files where text was expected: {}", p.len()),
        None => None,
    }
}

/// The update outcomes among `events`, by number, repeats left out.
fn updates(events: &[Event]) -> Vec<(u32, UpdateOutcome)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Update { seq, outcome } if *outcome != UpdateOutcome::Repeat => Some((*seq, *outcome)),
            _ => None,
        })
        .collect()
}

/// Waits until `f` holds, for up to [`PATIENCE`].
fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !f() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---- another program that renders its text only when someone reads it -------------------------------------

/// How many times the delayed writer was asked for its text: a read of the clipboard's text, by anyone.
static RENDERS: AtomicU32 = AtomicU32::new(0);
static DELAYED_TEXT: Mutex<String> = Mutex::new(String::new());

/// Another program that puts `CF_UNICODETEXT` as a delayed format and renders it on `WM_RENDERFORMAT`, counted
/// in [`RENDERS`]. Nothing but a read of the text asks for it, so a count of 0 proves the text was not read.
struct DelayedWriter {
    thread_id: u32,
    tx: SyncSender<(String, u64, SyncSender<u32>)>,
    thread: Option<JoinHandle<()>>,
}

impl DelayedWriter {
    fn new() -> DelayedWriter {
        let (tx, rx) = mpsc::sync_channel(1);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || delayed_loop(rx, ready_tx));
        let thread_id = ready_rx.recv().expect("the delayed writer is ready");
        DelayedWriter { thread_id, tx, thread: Some(thread) }
    }

    /// Puts `s` as delayed text; the number after the close.
    fn put(&self, s: &str) -> u32 {
        self.put_then_hold(s, 0)
    }

    /// Puts `s` as delayed text, closes, then opens the clipboard again at once with no window and holds it
    /// `hold_ms`. Returns the write's number once the hold began.
    fn put_then_hold(&self, s: &str, hold_ms: u64) -> u32 {
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx.send((s.to_string(), hold_ms, reply)).expect("the delayed writer runs");
        // SAFETY: wakes the writer's message loop.
        unsafe { PostThreadMessageW(self.thread_id, WM_APP, WPARAM(0), LPARAM(0)) }.expect("wake the delayed writer");
        let n = rx.recv_timeout(Duration::from_secs(10)).expect("the delayed writer answers");
        assert_ne!(n, 0, "the delayed writer could not write");
        n
    }
}

impl Drop for DelayedWriter {
    fn drop(&mut self) {
        // SAFETY: ends the writer's message loop.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

unsafe extern "system" fn delayed_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_RENDERFORMAT if wp.0 as u32 == cf::UNICODETEXT => {
            RENDERS.fetch_add(1, Ordering::SeqCst);
            let s = DELAYED_TEXT.lock().unwrap().clone();
            let bytes: Vec<u8> = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            // SAFETY: rendering a format asked for while the reader holds the clipboard open.
            let _ = unsafe { SetClipboardData(cf::UNICODETEXT, Some(clip::global(&bytes))) };
            LRESULT(0)
        }
        // Not rendered at exit: the format goes with this window.
        WM_RENDERALLFORMATS => LRESULT(0),
        // SAFETY: the default procedure for everything else.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn delayed_loop(rx: Receiver<(String, u64, SyncSender<u32>)>, ready: SyncSender<u32>) {
    assert!(kit::station::join_thread(), "the delayed writer is on the private desktop");
    // SAFETY: a class and a message-only window of this thread, destroyed before it ends.
    unsafe {
        let instance = GetModuleHandleW(None).expect("this module").into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(delayed_proc),
            hInstance: instance,
            lpszClassName: w!("FtTapTestDelayedWriter"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("FtTapTestDelayedWriter"),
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
        )
        .expect("the delayed writer's window");
        let _ = ready.send(GetCurrentThreadId());
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd.is_invalid() && msg.message == WM_APP {
                while let Ok((s, hold, reply)) = rx.try_recv() {
                    *DELAYED_TEXT.lock().unwrap() = s;
                    let n = if clip::open(Some(hwnd)) {
                        let ok = EmptyClipboard().is_ok();
                        // A null handle: rendered when asked for.
                        let _ = SetClipboardData(cf::UNICODETEXT, None);
                        let _ = CloseClipboard();
                        if ok {
                            GetClipboardSequenceNumber()
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    if hold > 0 && n != 0 && OpenClipboard(None).is_ok() {
                        let _ = reply.send(n);
                        std::thread::sleep(Duration::from_millis(hold));
                        let _ = CloseClipboard();
                    } else {
                        let _ = reply.send(n);
                    }
                }
                continue;
            }
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
    }
}

isolated! {
    /// Bring-in off leaves recording off as `main` has it: the copy's text is never read, with no tap or with a
    /// tap that does not want copies. With bring-in on the copy is read once for the tap, the update is still
    /// skipped, and nothing of the text reaches the history, the data folder or the log.
    fn with_recording_off_the_text_is_read_only_when_bring_in_is_on() {
        let delayed = DelayedWriter::new();
        let mut plain = Kit::with(record_off());
        let n = delayed.put("unread one");
        assert_eq!(plain.update(n), UpdateOutcome::Skipped(Skip::Off));
        plain.stop();

        let tap = tap_with(None);
        let mut k = Kit::with_tap(record_off(), tap.clone());
        let n = delayed.put("unread two");
        assert_eq!(k.update(n), UpdateOutcome::Skipped(Skip::Off));
        k.settle(300);
        assert_eq!(RENDERS.load(Ordering::SeqCst), 0, "no tap, or bring-in off: the text was never read");
        assert!(taken(&tap).is_none());

        tap.want(Some(LIMIT));
        let n = delayed.put("brought by tap");
        assert_eq!(k.update(n), UpdateOutcome::Skipped(Skip::Off));
        // The render comes before the read ends and the tap is handed the text: wait for the offer itself.
        assert_eq!(text_of(offered(&tap)).as_deref(), Some("brought by tap"));
        k.settle(200);
        assert_eq!(RENDERS.load(Ordering::SeqCst), 1, "read once");
        assert!(updates(&k.seen).iter().all(|(_, o)| *o == UpdateOutcome::Skipped(Skip::Off)), "the stream is main's: {:?}", k.seen);
        assert_eq!(k.readouts().total, 0);
        k.stop();
        assert!(text_found(k.data.path(), "brought by tap").is_empty(), "nothing of the copy is on disk");
    }

    /// With recording on the tap gets what the history records, text or files, once; never a picture.
    fn with_recording_on_the_tap_gets_text_and_files_once_never_a_picture() {
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        let before = tick();
        assert!(matches!(k.copy_text("hello tap"), UpdateOutcome::Decided(Decision::Added(_))));
        let o = offered(&tap).expect("the copy is offered");
        assert!(o.age_ms <= tick().wrapping_sub(before), "never older than the copy: {} ms", o.age_ms);
        assert_eq!(o.content, Brought::Text("hello tap".into()));
        assert!(taken(&tap).is_none(), "brought in once");

        let paths = ["C:\\a dir\\one.txt", "C:\\b\\two.txt"];
        k.copy_files("two files", &paths);
        assert_eq!(offered(&tap).map(|o| o.content), Some(Brought::Files(strings(&paths))));

        assert!(matches!(k.copy_image("a picture", &picture(1, 4, 4)), UpdateOutcome::Decided(Decision::Added(_))));
        assert!(taken(&tap).is_none(), "a picture is never brought in");
    }

    /// A copy marked as not for history is never handed to the tap, with recording on or off.
    fn a_marked_copy_is_never_tapped() {
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        let marked = || vec![Fmt::Text("a password".into()), Fmt::Named(EXCLUDE_FROM_MONITOR.into(), vec![0; 4])];
        assert_eq!(k.copy("marked", marked()), UpdateOutcome::Skipped(Skip::Sensitive));
        assert!(taken(&tap).is_none());
        k.settings(|s| s.record = false).unwrap();
        assert_eq!(k.copy("marked", marked()), UpdateOutcome::Skipped(Skip::Off));
        k.settle(200);
        assert!(taken(&tap).is_none());
    }

    /// A take of this program puts its own content on the clipboard: never brought in.
    fn a_take_of_this_program_is_never_brought_in() {
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        k.copy_text("a");
        k.copy_text("b");
        k.take("a");
        assert!(taken(&tap).is_none());
    }

    /// With recording off, a read for the tap alone that waits on a busy clipboard is dropped when a take of
    /// this program comes first: it is never run inside the write (the pending text is never rendered). The
    /// stream is `main`'s. Timing as `clip_thread`'s `a_take_does_not_hide_a_copy_whose_read_is_waiting`.
    fn a_read_for_the_tap_alone_is_never_run_inside_a_write() {
        let delayed = DelayedWriter::new();
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        k.copy_text("item");
        k.copy_text("other");
        k.settings(|s| s.record = false).unwrap();
        assert_eq!(text_of(offered(&tap)).as_deref(), Some("other"));
        let pending = delayed.put_then_hold("pending", 345);
        std::thread::sleep(Duration::from_millis(60));
        let r = k.engine().take(k.id("item"), TakeMode::CopyOnly);
        let Some(WriteOutcome::Written { seq }) = r.write else { panic!("{r:?}") };
        assert_eq!(k.update(pending), UpdateOutcome::Skipped(Skip::Off));
        assert_eq!(k.update(seq), UpdateOutcome::Own);
        assert_eq!(clip::reading(clip::text).as_deref(), Some("item"));
        assert_eq!(RENDERS.load(Ordering::SeqCst), 0, "the pending copy was never read");
        assert!(taken(&tap).is_none(), "the take is ours");
        assert_eq!(k.readouts().total, 2);
    }

    /// With recording off, the update stream of two copies, the first read waiting while the second lands, is the
    /// same with bring-in on as with no tap; the tap ends with the second.
    fn the_recording_off_stream_is_the_same_with_bring_in_on() {
        let run = |tap: Option<Arc<Tap>>| {
            let mut k = match tap {
                Some(t) => Kit::with_tap(record_off(), t),
                None => Kit::with(record_off()),
            };
            let second = Writer::new();
            let a = k.writer.put_then_hold(vec![Fmt::Text("first".into())], 250);
            let b = second.text("second");
            k.update(a);
            k.update(b);
            k.settle(300);
            updates(&k.seen).into_iter().map(|(s, o)| (s.wrapping_sub(a), o)).collect::<Vec<_>>()
        };
        let tap = tap_with(Some(LIMIT));
        let with_tap = run(Some(tap.clone()));
        assert_eq!(text_of(offered(&tap)).as_deref(), Some("second"));
        let without = run(None);
        assert_eq!(with_tap, without);
        assert!(with_tap.iter().all(|(_, o)| *o == UpdateOutcome::Skipped(Skip::Off)), "{with_tap:?}");
    }

    /// Recording switched on while a read for the tap alone waits: the read goes on for the tap, and the copy
    /// stays out of the history (REQ-208).
    fn a_read_for_the_tap_alone_survives_recording_switched_on() {
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(record_off(), tap.clone());
        let n = k.writer.put_then_hold(vec![Fmt::Text("held".into())], 300);
        assert_eq!(k.update(n), UpdateOutcome::Skipped(Skip::Off));
        k.settings(|s| s.record = true).unwrap();
        until("the tap's read", || tap.take(tick()).is_some_and(|o| o.content == Brought::Text("held".into())));
        k.settle(200);
        assert_eq!(k.readouts().total, 0);
    }

    /// Recording switched off while a read for the history waits: the read goes on and the history skips it, as
    /// on `main`; the tap gets it.
    fn a_read_waiting_when_recording_is_switched_off_still_taps() {
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        let n = k.writer.put_then_hold(vec![Fmt::Text("in flight".into())], 300);
        // The update is handled and its read waits on the held clipboard before recording goes off.
        std::thread::sleep(Duration::from_millis(100));
        k.settings(|s| s.record = false).unwrap();
        assert_eq!(k.update(n), UpdateOutcome::Decided(Decision::Skipped(Skip::Off)), "as on main");
        assert_eq!(text_of(offered(&tap)).as_deref(), Some("in flight"));
    }

    /// A copy whose update message never came (found by a catch-up) has no time: it is recorded, never brought in.
    fn a_copy_found_without_its_update_message_is_never_brought_in() {
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        k.engine().test_unlisten();
        let _ = k.engine().settings();
        let n = k.writer.text("missed");
        k.engine().catch_up();
        assert!(matches!(k.update(n), UpdateOutcome::Decided(Decision::Added(_))));
        assert!(taken(&tap).is_none());
    }

    /// A copy handled by a catch-up before its update message waits for it, and the message gives it its time. The
    /// listener is removed, so the message is posted here as the system would post it.
    fn a_copy_handled_before_its_update_message_takes_the_messages_time() {
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        k.engine().test_unlisten();
        let _ = k.engine().settings();
        let n = k.writer.text("caught up");
        k.engine().catch_up();
        assert!(matches!(k.update(n), UpdateOutcome::Decided(Decision::Added(_))));
        k.settle(100);
        assert!(taken(&tap).is_none(), "no time before its message");
        let before = tick();
        assert!(k.engine().test_post(WM_CLIPBOARDUPDATE, 0));
        let o = offered(&tap).expect("the message gives the copy its time");
        assert_eq!(o.content, Brought::Text("caught up".into()));
        assert!(o.age_ms <= tick().wrapping_sub(before), "timed by the message, not the catch-up: {} ms", o.age_ms);
    }

    /// A take whose `EmptyClipboard` fails while a record-on read waits: the copy read before the write is still the
    /// clipboard's, and the tap gets it. Timing as `clip_thread`'s `a_take_does_not_hide_a_copy_whose_read_is_waiting`:
    /// the take's attempt comes before the read's.
    fn a_take_that_empties_nothing_hands_the_tap_the_copy_read_first() {
        let fault = WriteFault::default();
        let tap = tap_with(Some(LIMIT));
        let hooks = IoHooks { write_fault: Some(fault.clone()), ..IoHooks::default() };
        let mut k = Kit::with_all(ClipSettings::default(), hooks, Some(tap.clone()));
        k.copy_text("item");
        k.copy_text("other");
        assert_eq!(text_of(offered(&tap)).as_deref(), Some("other"));
        let pending = k.writer.put_then_hold(vec![Fmt::Text("pending".into())], 345);
        std::thread::sleep(Duration::from_millis(60));
        fault.fail_next_empty();
        let r = k.engine().take(k.id("item"), TakeMode::CopyOnly);
        assert!(matches!(r.write, Some(WriteOutcome::Busy)), "the write changed nothing: {r:?}");
        assert!(matches!(k.update(pending), UpdateOutcome::Decided(Decision::Added(_))), "recorded");
        assert_eq!(clip::reading(clip::text).as_deref(), Some("pending"));
        assert_eq!(text_of(offered(&tap)).as_deref(), Some("pending"), "the copy read first is the tap's");
    }

    /// Once the clipboard thread's window is gone the tap posts its limit changes nowhere.
    fn the_tap_forgets_the_clipboard_threads_window_when_it_stops() {
        let tap = tap_with(Some(LIMIT));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        assert!(tap.listening());
        k.stop();
        assert!(!tap.listening(), "the handle is cleared with the window");
        tap.want(None);
    }

    /// The copy is dropped once older than the limit, with no summon: a longer limit afterwards does not bring it
    /// back. Within the limit it is kept.
    fn the_copy_is_dropped_past_the_limit_without_a_summon() {
        let tap = tap_with(Some(Duration::from_millis(400)));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        k.copy_text("short lived");
        std::thread::sleep(Duration::from_millis(700));
        tap.want(Some(Duration::from_secs(10)));
        assert!(taken(&tap).is_none(), "dropped by the expiry timer");
        k.copy_text("kept");
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(text_of(offered(&tap)).as_deref(), Some("kept"));
    }

    /// A shorter limit drops at once what it makes too old; a longer one afterwards does not bring it back.
    fn a_shorter_limit_drops_at_once() {
        let tap = tap_with(Some(Duration::from_secs(10)));
        let mut k = Kit::with_tap(ClipSettings::default(), tap.clone());
        k.copy_text("now too old");
        std::thread::sleep(Duration::from_millis(300));
        tap.want(Some(Duration::from_millis(100)));
        k.settle(200);
        tap.want(Some(Duration::from_secs(10)));
        assert!(taken(&tap).is_none());
    }
}
