//! Phase 4's own checks of the clipboard thread and the engine thread (plan 4.4): S3's racing writer as a
//! regression, the `Emptied` fault, WIN-208 and WIN-209, the owner check, contention on read and write, the
//! delayed image and its rendering, and the writes FinalTools makes for the user. Every test that touches a
//! clipboard runs in a child process on the private window station (`kit::child`).

#[macro_use]
mod kit;

use std::io::{BufRead, BufReader, Write as _};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ft_clip_core::capture::Decision;
use ft_clip_core::content::{Alpha, Content, ImageBody, TextBody};
use ft_clip_core::history::{Refusal, Written};
use ft_clip_core::model::Measure;
use ft_clip_core::settings::{ClipSettings, TakeMode};
use ft_clip_core::search::names::text_row;
use ft_clip_win::engine::{attempt_at, Event, Preview, RowSummary, UpdateOutcome, WriteOutcome, READ_DEADLINE_MS, WRITE_DEADLINE_MS};
use ft_clip_win::{IoHooks, WriteFault};
use kit::clip::{self, cf, Fmt};
use kit::*;

const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WM_POWERBROADCAST: u32 = 0x0218;
const WTS_CONSOLE_CONNECT: usize = 1;
const WTS_REMOTE_CONNECT: usize = 3;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const PBT_APMSUSPEND: usize = 4;
const PBT_APMRESUMESUSPEND: usize = 7;
const PBT_APMRESUMEAUTOMATIC: usize = 18;

/// The decisions among `events`, by sequence number.
fn decided(events: &[Event]) -> Vec<(u32, Decision)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Update { seq, outcome: UpdateOutcome::Decided(d) } => Some((*seq, *d)),
            _ => None,
        })
        .collect()
}

/// The next event other than a change of the history.
fn next_not_changed(k: &mut Kit) -> Event {
    loop {
        let e = k.next_event();
        if e != Event::Changed {
            return e;
        }
    }
}

/// Flips a byte inside the one blob file holding the text with `piece`, the way CI-09 damages a kept text:
/// the file stays, with its length, but no longer matches what was kept. Returns the file.
fn damage_text_file(k: &Kit, piece: &str) -> std::path::PathBuf {
    let held: Vec<_> = text_found(k.data.path(), piece).into_iter().filter(|p| p.to_string_lossy().contains("blobs")).collect();
    assert_eq!(held.len(), 1, "the text's own file");
    let mut b = std::fs::read(&held[0]).unwrap();
    b[100] ^= 0x20;
    std::fs::write(&held[0], &b).unwrap();
    held[0].clone()
}

fn updates(events: &[Event]) -> Vec<(u32, UpdateOutcome)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Update { seq, outcome } if *outcome != UpdateOutcome::Repeat => Some((*seq, *outcome)),
            _ => None,
        })
        .collect()
}

fn text_of(c: Option<Content>) -> String {
    match c {
        Some(Content::Text(t)) => String::from_utf16_lossy(t.units()),
        _ => panic!("not a text"),
    }
}

fn text(s: &str) -> Content {
    Content::Text(TextBody::new(s.encode_utf16().collect()))
}

/// A row of the spec's tables by its first cell.
fn spec_row(id: &str) -> Vec<&'static str> {
    const SPEC: &str = include_str!("../../../specs/02-clipboard.md");
    let rows: Vec<Vec<&str>> = SPEC
        .lines()
        .filter(|l| l.starts_with('|'))
        .map(|l| l.trim().trim_matches('|').split('|').map(str::trim).collect::<Vec<&str>>())
        .filter(|c| c[0] == id)
        .collect();
    assert_eq!(rows.len(), 1, "rows of {id}");
    rows.into_iter().next().unwrap()
}

// ---- S3: a racing writer ------------------------------------------------------------------------------------

const ENV_RIVAL: &str = "FT_CLIP_S3_RIVAL";

/// The second process of S3 (b), run only when its variable names the station to join: it reads round
/// numbers on its input, and for each spins on `OpenClipboard` and writes `rival-<k>` the instant it gets it,
/// then prints the number read after its close. It handles messages sent to its window while it spins.
#[test]
fn s3_rival_helper() {
    let Ok(at) = std::env::var(ENV_RIVAL) else { return };
    let (winsta, desk) = at.split_once('|').expect("station|desktop");
    kit::station::join_named(winsta, desk);
    let hwnd = clip::window();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    println!("RIVAL ready");
    let _ = std::io::stdout().flush();
    loop {
        let line = loop {
            clip::pump_sent();
            match rx.recv_timeout(Duration::from_millis(1)) {
                Ok(l) => break Some(l),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break None,
            }
        };
        let Some(line) = line else { return };
        if line == "q" {
            return;
        }
        println!("RIVAL S {line}");
        let _ = std::io::stdout().flush();
        // Spin: no sleep between attempts; write the instant the clipboard is ours.
        // SAFETY: opened here on this thread's window, written and closed right after.
        let n = unsafe {
            while windows::Win32::System::DataExchange::OpenClipboard(Some(hwnd)).is_err() {
                clip::pump_sent();
            }
            let ok = clip::put_open(&[Fmt::Text(format!("rival-{line}"))]);
            let _ = windows::Win32::System::DataExchange::CloseClipboard();
            if ok {
                clip::seq()
            } else {
                0
            }
        };
        println!("RIVAL {line} {n}");
        let _ = std::io::stdout().flush();
    }
}

/// The rival process, joined to this child's private station.
struct Rival {
    child: Child,
    input: ChildStdin,
    lines: mpsc::Receiver<String>,
    errors: Arc<std::sync::Mutex<String>>,
}

impl Rival {
    fn start() -> Rival {
        let st = kit::station::station();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["s3_rival_helper", "--exact", "--nocapture", "--test-threads=1"])
            .env(ENV_RIVAL, format!("{}|{}", st.winsta_name, st.desk_name))
            .env_remove(kit::child::ENV_CHILD)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(kit::child::CREATE_NO_WINDOW)
            .spawn()
            .expect("start the rival");
        let errors = Arc::new(std::sync::Mutex::new(String::new()));
        let err = child.stderr.take().unwrap();
        let sink = errors.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(err).lines().map_while(Result::ok) {
                let mut s = sink.lock().unwrap();
                s.push_str(&l);
                s.push('\n');
            }
        });
        let input = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                // The first line follows libtest's `test s3_rival_helper ... ` on the same line.
                if let Some(at) = l.find("RIVAL ") {
                    let _ = tx.send(l[at + "RIVAL ".len()..].to_string());
                }
            }
        });
        let r = Rival { child, input, lines, errors };
        assert_eq!(r.next(), "ready");
        r
    }

    fn next(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("the rival does not answer; it wrote:\n{}", self.errors.lock().unwrap()))
    }

    fn go(&mut self, k: u32) {
        writeln!(self.input, "{k}").expect("tell the rival");
        self.input.flush().unwrap();
    }

    /// Waits until the rival reports it is spinning in round `k`.
    fn spinning(&self, k: u32) {
        assert_eq!(self.next(), format!("S {k}"));
    }

    fn written(&self, k: u32) -> u32 {
        let mut l = self.next();
        if l.starts_with("S ") {
            l = self.next();
        }
        let (kk, n) = l.split_once(' ').unwrap();
        assert_eq!(kk, k.to_string());
        let n: u32 = n.parse().unwrap();
        assert_ne!(n, 0, "the rival wrote round {k}");
        n
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Rival {
    fn drop(&mut self) {
        let _ = writeln!(self.input, "q");
        let _ = self.input.flush();
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const S3_ROUNDS: u32 = 200;

isolated! {
    /// S3 (b) as a regression: a second process spins on `OpenClipboard` and writes `rival-k` the instant it
    /// gets it while this program takes an item, 200 rounds. In every round `rival-k` is collected once with the
    /// rival's source; the taken item is only refreshed by the take; nothing of this program's own content is
    /// collected; no update is handled twice; and when the take wrote last, the listener reports exactly the
    /// number the take registered.
    fn s3_racing_writer_200_rounds() {
        let mut rival = Rival::start();
        let fg = Arc::new(AtomicU32::new(rival.pid()));
        let settings = ClipSettings { max_items: 1_000, ..ClipSettings::default() };
        let mut k = Kit::with_hooks(settings, IoHooks { foreground: Some(fg), ..IoHooks::default() });
        assert!(matches!(k.copy_text("taken-item"), UpdateOutcome::Decided(Decision::Added(_))));
        let item = k.id("taken-item");
        let rival_name = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        let (mut ours_last, mut ours_seen, mut rival_last) = (0, 0, 0);
        let mut lost = Vec::new();
        for round in 1..=S3_ROUNDS {
            k.tick();
            // Two ways to start the round, in turn. Odd rounds: the rival already spinning on a held clipboard
            // while the take waits on its retry timer, then the clipboard released to both. Even rounds: the
            // take sent first and the rival told after a delay spread from 0 to 6 ms over the rounds, so that it
            // starts spinning before, during and after the take's write.
            let engine = k.engine();
            let reply = if round % 2 == 1 {
                let held = clip::hold_open();
                rival.go(round);
                rival.spinning(round);
                std::thread::scope(|s| {
                    let take = s.spawn(|| engine.take(item, TakeMode::CopyOnly));
                    std::thread::sleep(Duration::from_millis(2));
                    held.release();
                    take.join().unwrap()
                })
            } else {
                let delay = Duration::from_micros(u64::from(round) * 30);
                std::thread::scope(|s| {
                    let take = s.spawn(|| engine.take(item, TakeMode::CopyOnly));
                    let t = Instant::now();
                    while t.elapsed() < delay {
                        std::hint::spin_loop();
                    }
                    rival.go(round);
                    take.join().unwrap()
                })
            };
            let r = rival.written(round);
            assert_eq!(reply.result, Ok(Written { skipped_paths: 0 }), "round {round}");
            let Some(WriteOutcome::Written { seq: w }) = reply.write else { panic!("round {round}: {reply:?}") };
            match k.update(r) {
                UpdateOutcome::Decided(Decision::Added(id)) => {
                    k.labels.insert(id, format!("rival-{round}"));
                    assert_eq!(text_of(k.content(&format!("rival-{round}"))), format!("rival-{round}"), "round {round}");
                    let src = k.entry(&format!("rival-{round}")).unwrap().source();
                    assert_eq!(k.engine().source_name(src).as_deref(), Some(rival_name.as_str()), "round {round}: the rival's source");
                }
                other => panic!("round {round}: rival-{round} was {other:?}"),
            }
            if w < r {
                // The rival lost: it wrote after the take.
                rival_last += 1;
                lost.push(w);
            }
            if w > r {
                // The rival won: the take wrote last, after reading the rival's copy.
                ours_last += 1;
                assert_eq!(k.update(w), UpdateOutcome::Own, "round {round}: the take's own number");
                ours_seen += 1;
            }
        }
        k.settle(300);
        // Every update handled once; only the rival's copies were decided, each added once.
        let all = updates(&k.seen);
        let mut seqs: Vec<u32> = all.iter().map(|(s, _)| *s).collect();
        seqs.sort();
        seqs.dedup();
        assert_eq!(seqs.len(), all.len(), "an update was handled twice");
        let d = decided(&k.seen);
        assert_eq!(d.len() as u32, S3_ROUNDS + 1, "{d:?}");
        assert!(d.iter().filter(|(_, d)| matches!(d, Decision::Added(id) if *id == item)).count() == 1, "the item was added once, by its copy");
        assert!(!d.iter().any(|(_, d)| matches!(d, Decision::Refreshed(_))), "nothing was refreshed by an update: {d:?}");
        assert_eq!(k.readouts().total, S3_ROUNDS + 1);
        assert_eq!(k.snapshot().normal.iter().filter(|e| e.id() == item).count(), 1);
        // In rounds the rival lost, the take's number is reported as this program's own when the listener saw
        // it before the rival's close, and is not reported at all when the rival's close came first.
        let all_updates = updates(&k.seen);
        let lost_seen = lost.iter().filter(|w| all_updates.iter().any(|(s, _)| s == *w)).count();
        for w in &lost {
            for (s, o) in &all_updates {
                assert!(s != w || *o == UpdateOutcome::Own, "the take's number {w} was {o:?}");
            }
        }
        println!("s3: rounds the rival lost with the take's number reported: {lost_seen} of {}", lost.len());
        println!("s3: the take wrote last in {ours_last} of {S3_ROUNDS} rounds (its registered number seen in {ours_seen}), the rival in {rival_last}");
        assert!(ours_last > 0 && rival_last > 0, "both orders happened");
    }

    /// A take never hides a copy that is not read yet. Another program writes `pending` and keeps the clipboard
    /// busy, so the read waits on its retry timer (next attempts 320 and 420 ms after it began); a take starts
    /// 60 ms later and waits on its own timer (next attempt at 380 ms); the clipboard is free from 345 ms. The
    /// take's attempt comes first, and reads `pending` before it writes.
    fn a_take_does_not_hide_a_copy_whose_read_is_waiting() {
        let mut k = Kit::new();
        k.copy_text("item");
        k.copy_text("other");
        let pending = k.writer.put_then_hold(vec![Fmt::Text("pending".into())], 345);
        std::thread::sleep(Duration::from_millis(60));
        let r = k.engine().take(k.id("item"), TakeMode::CopyOnly);
        let Some(WriteOutcome::Written { seq }) = r.write else { panic!("{r:?}") };
        let o = k.update(pending);
        assert!(matches!(o, UpdateOutcome::Decided(Decision::Added(_))), "pending was {o:?}");
        assert_eq!(k.update(seq), UpdateOutcome::Own);
        assert_eq!(clip::reading(clip::text).as_deref(), Some("item"));
        assert_eq!(k.readouts().total, 3);
    }

    // ---- the emptied-then-failed take (REQ-286, plan 1.4, CP-17's fault switch) -----------------------------

    /// A take whose write fails after `EmptyClipboard`: the clipboard holds no format afterwards, no item is
    /// added or changed, no paste is sent, and the emptying is not taken for a copy.
    fn emptied_take_leaves_the_clipboard_empty_and_the_history_unchanged() {
        let fault = WriteFault::default();
        let mut k = Kit::with_hooks(ClipSettings::default(), IoHooks { write_fault: Some(fault.clone()), ..IoHooks::default() });
        k.copy_text("first");
        k.tick();
        k.copy_text("second");
        k.tick();
        let before = k.snapshot();
        fault.fail_next_at(0);
        let r = k.engine().take(k.id("first"), TakeMode::Paste);
        assert_eq!(r.result, Err(Refusal::ClipboardEmptied));
        assert!(!r.paste, "no paste after a failed take");
        let Some(WriteOutcome::Emptied { seq }) = r.write else { panic!("{r:?}") };
        assert_eq!(k.update(seq), UpdateOutcome::Own, "the emptying is this program's own");
        assert_eq!(clip::reading(clip::count), 0, "no format is left");
        assert_eq!(clip::reading(clip::formats), Vec::<u32>::new());
        let after = k.snapshot();
        assert_eq!((after.pinned, after.normal, after.readouts), (before.pinned, before.normal, before.readouts));
        assert!(decided(&k.settle(300)).is_empty(), "nothing is collected");
    }

    /// The same with the fault on the second format of a file list (`Preferred DropEffect` after `CF_HDROP`).
    fn emptied_take_of_files_leaves_no_format() {
        let files = TempDir::new("files");
        let a = files.path().join("a.txt");
        std::fs::write(&a, b"a").unwrap();
        let fault = WriteFault::default();
        let mut k = Kit::with_hooks(ClipSettings::default(), IoHooks { write_fault: Some(fault.clone()), ..IoHooks::default() });
        k.copy_files("F", &[a.to_str().unwrap()]);
        k.copy_text("later");
        let before = k.snapshot();
        fault.fail_next_at(1);
        let r = k.engine().take(k.id("F"), TakeMode::Paste);
        assert_eq!(r.result, Err(Refusal::ClipboardEmptied));
        assert!(!r.paste);
        let Some(WriteOutcome::Emptied { seq }) = r.write else { panic!("{r:?}") };
        assert_eq!(k.update(seq), UpdateOutcome::Own);
        assert_eq!(clip::reading(clip::count), 0);
        let after = k.snapshot();
        assert_eq!((after.pinned, after.normal), (before.pinned, before.normal));
        // The fault is used once: the next take writes.
        let r = k.take_in("F", TakeMode::Paste);
        assert!(r.result.is_ok() && r.paste, "{r:?}");
        assert_eq!(clip::reading(clip::paths), Some(vec![a.to_string_lossy().into_owned()]));
    }

    // ---- WIN-208 --------------------------------------------------------------------------------------------

    /// After a take the clipboard holds only the item's formats and those the system adds: no history-control
    /// format and no private format, for each kind.
    fn win_208_a_take_puts_only_the_items_formats() {
        let files = TempDir::new("files");
        let a = files.path().join("a.txt");
        std::fs::write(&a, b"a").unwrap();
        let mut k = Kit::new();
        k.copy_text("T");
        k.copy_image("I", &picture(3, 20, 10));
        k.copy_files("F", &[a.to_str().unwrap()]);
        let control = [
            "ExcludeClipboardContentFromMonitorProcessing",
            "CanIncludeInClipboardHistory",
            "CanUploadToCloudClipboard",
            "Clipboard Viewer Ignore",
        ];
        let synthesized = |f: u32| [cf::TEXT, cf::OEMTEXT, cf::LOCALE, cf::DIB, cf::DIBV5].contains(&f);
        for (label, own) in [("T", vec![cf::UNICODETEXT]), ("I", vec![cf::BITMAP]), ("F", vec![cf::HDROP, clip::register("Preferred DropEffect")])] {
            let r = k.take(label);
            assert!(r.result.is_ok(), "{label}: {r:?}");
            let formats = clip::reading(clip::formats);
            for f in &own {
                assert!(formats.contains(f), "{label}: {f} missing from {formats:?}");
            }
            for f in &formats {
                assert!(own.contains(f) || synthesized(*f), "{label}: unexpected format {f} ({:?})", clip::name_of(*f));
                if let Some(name) = clip::name_of(*f) {
                    assert!(!control.contains(&name.as_str()), "{label}: {name}");
                }
            }
        }
    }

    // ---- WIN-209 --------------------------------------------------------------------------------------------

    /// The re-registration path driven by posted session and power messages only: the listener is removed and
    /// added again on unlock, reconnect, switch back and resume, the number compared, and a change not reported
    /// meanwhile is handled once; never twice.
    fn win_209_reregistration_on_posted_session_and_power_messages() {
        let mut k = Kit::new();
        assert!(matches!(k.copy_text("before"), UpdateOutcome::Decided(Decision::Added(_))));
        // Lock and suspend do not re-register.
        for (msg, wp) in [(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK), (WM_POWERBROADCAST, PBT_APMSUSPEND)] {
            assert!(k.engine().test_post(msg, wp));
        }
        assert!(!k.settle(200).iter().any(|e| matches!(e, Event::Reregistered { .. } | Event::Update { .. })));
        // Unlock with nothing changed.
        assert!(k.engine().test_post(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK));
        assert_eq!(next_not_changed(&mut k), Event::Reregistered { changed: false });
        // The system dropped the listener while the session was away, and a copy was made.
        k.engine().test_unlisten();
        let _ = k.engine().settings();
        let away = k.writer.text("while away");
        assert!(!k.settle(300).iter().any(|e| matches!(e, Event::Update { .. })), "no update reached the unlistened window");
        assert!(k.engine().test_post(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC));
        assert_eq!(next_not_changed(&mut k), Event::Reregistered { changed: true });
        assert!(matches!(k.update(away), UpdateOutcome::Decided(Decision::Added(_))), "the copy made meanwhile is handled once");
        // The other three: each re-registers, nothing is read again.
        for (msg, wp) in [(WM_WTSSESSION_CHANGE, WTS_REMOTE_CONNECT), (WM_WTSSESSION_CHANGE, WTS_CONSOLE_CONNECT), (WM_POWERBROADCAST, PBT_APMRESUMESUSPEND)] {
            assert!(k.engine().test_post(msg, wp));
            let e = next_not_changed(&mut k);
            assert_eq!(e, Event::Reregistered { changed: false }, "{msg:#x} {wp}");
        }
        assert!(k.settle(300).iter().all(|e| !matches!(e, Event::Update { .. })));
        // The listener works after all that.
        assert!(matches!(k.copy_text("after"), UpdateOutcome::Decided(Decision::Added(_))));
        let d = decided(&k.seen);
        assert_eq!(d.len(), 3, "before, while away, after; each once: {d:?}");
        assert_eq!(k.readouts().total, 3);
    }

    // ---- telling writes apart -------------------------------------------------------------------------------

    /// The number a write registers, read right after its close, is the number the listener reports.
    fn own_write_number_is_the_one_the_listener_reports() {
        let mut k = Kit::new();
        k.copy_text("a");
        k.copy_text("b");
        for _ in 0..20 {
            let r = k.engine().take(k.id("a"), TakeMode::CopyOnly);
            let Some(WriteOutcome::Written { seq }) = r.write else { panic!("{r:?}") };
            assert_eq!(seq, clip::seq(), "nothing wrote after the take");
            assert_eq!(k.update(seq), UpdateOutcome::Own);
        }
        assert_eq!(decided(&k.seen).len(), 2);
    }

    /// With its number not registered, a take is still told apart by the clipboard owner.
    fn owner_check_tells_an_unregistered_take_apart() {
        let forget = Arc::new(AtomicBool::new(false));
        let mut k = Kit::with_hooks(ClipSettings::default(), IoHooks { forget_next_number: Some(forget.clone()), ..IoHooks::default() });
        k.copy_text("a");
        k.copy_text("b");
        forget.store(true, Ordering::SeqCst);
        let r = k.engine().take(k.id("a"), TakeMode::CopyOnly);
        assert!(!forget.load(Ordering::SeqCst), "the number was not registered");
        let Some(WriteOutcome::Written { seq }) = r.write else { panic!("{r:?}") };
        assert_eq!(k.update(seq), UpdateOutcome::Own);
        assert!(decided(&k.settle(200)).is_empty());
        assert_eq!(k.normal(), strings(&["a", "b"]));
    }

    /// A write FinalTools makes at the user's request is collected as a copy whose source is FinalTools
    /// (REQ-209), from the content written, and other programs read it.
    fn req_209_a_write_for_the_user_is_collected_from_finaltools() {
        let mut k = Kit::new();
        let w = k.engine().copy_for_user(text("calc result 42"));
        let WriteOutcome::Written { seq } = w else { panic!("{w:?}") };
        let UpdateOutcome::Decided(Decision::Added(id)) = k.update(seq) else { panic!("{:?}", k.seen) };
        k.labels.insert(id, "42".into());
        let src = k.entry("42").unwrap().source();
        assert_eq!(k.engine().source_name(src).as_deref(), Some("FinalTools"));
        assert_eq!(clip::reading(clip::text).as_deref(), Some("calc result 42"));
        // The same again refreshes it.
        let WriteOutcome::Written { seq } = k.engine().copy_for_user(text("calc result 42")) else { panic!() };
        assert_eq!(k.update(seq), UpdateOutcome::Decided(Decision::Refreshed(id)));
    }

    // ---- contention (REQ-204, REQ-286) ----------------------------------------------------------------------

    /// A read the clipboard is too busy for is retried on the schedule and given up at the declared deadline;
    /// the next copy is read.
    fn req_204_a_busy_clipboard_gives_up_the_read_at_the_deadline() {
        let mut k = Kit::new();
        let mut gave_up = false;
        for _ in 0..5 {
            let start = Instant::now();
            let n = k.writer.put_then_hold(vec![Fmt::Text("locked".into())], READ_DEADLINE_MS + 400);
            match k.update(n) {
                UpdateOutcome::GaveUp => {
                    let took = start.elapsed();
                    assert!(took >= Duration::from_millis(READ_DEADLINE_MS - 20), "given up after {took:?}");
                    assert!(took < Duration::from_millis(READ_DEADLINE_MS + 350), "given up after {took:?}");
                    gave_up = true;
                }
                other => println!("the read won the race this time: {other:?}"),
            }
            std::thread::sleep(Duration::from_millis(READ_DEADLINE_MS + 500));
            if gave_up {
                break;
            }
        }
        assert!(gave_up, "the holder never kept the read out");
        assert!(matches!(k.copy_text("after"), UpdateOutcome::Decided(Decision::Added(_))));
    }

    /// A read that waits less than the deadline succeeds.
    fn req_204_a_short_hold_is_waited_out() {
        let mut k = Kit::new();
        let n = k.writer.put_then_hold(vec![Fmt::Text("short".into())], 150);
        assert!(matches!(k.update(n), UpdateOutcome::Decided(Decision::Added(_))));
    }

    /// A take the clipboard is too busy for is refused after the declared deadline, changes nothing and sends
    /// no paste; a shorter hold is waited out.
    fn req_286_a_busy_clipboard_refuses_the_take() {
        let mut k = Kit::new();
        k.copy_text("a");
        k.copy_text("b");
        let before = k.snapshot();
        let seq_before = clip::seq();
        let holder = clip::hold(WRITE_DEADLINE_MS + 400);
        let start = Instant::now();
        let r = k.engine().take(k.id("a"), TakeMode::Paste);
        let took = start.elapsed();
        holder.join().unwrap();
        assert_eq!(r.result, Err(Refusal::ClipboardBusy));
        assert_eq!(r.write, Some(WriteOutcome::Busy));
        assert!(!r.paste);
        assert!(took >= Duration::from_millis(WRITE_DEADLINE_MS - 20) && took < Duration::from_millis(WRITE_DEADLINE_MS + 350), "{took:?}");
        assert_eq!(clip::seq(), seq_before, "the clipboard was not changed");
        assert_eq!(clip::reading(clip::text).as_deref(), Some("b"));
        let after = k.snapshot();
        assert_eq!((after.pinned, after.normal), (before.pinned, before.normal));
        let holder = clip::hold(150);
        let r = k.take("a");
        holder.join().unwrap();
        assert!(r.result.is_ok(), "{r:?}");
        assert_eq!(clip::reading(clip::text).as_deref(), Some("a"));
    }

    // ---- images: delayed rendering (S1) ---------------------------------------------------------------------

    /// A taken image is a delayed `CF_BITMAP`; what a program reads back is the stored picture, pixel-exact with
    /// its alpha, and the formats the system makes from it carry the same colours.
    fn a_taken_image_reads_back_pixel_exact() {
        let mut k = Kit::new();
        let pic = picture(11, 33, 17);
        k.copy_image("I", &pic);
        k.copy_text("later");
        let stored = match k.content("I") {
            Some(Content::Image(i)) => i,
            _ => panic!("no picture"),
        };
        assert_eq!(stored.pixels(), pic.pixels(), "the copy kept its alpha");
        assert!(k.take("I").result.is_ok());
        let (w, h, rows) = clip::reading(clip::bitmap).expect("CF_BITMAP");
        assert_eq!((w, h), (33, 17));
        assert_eq!(rows, pic.pixels(), "CF_BITMAP, alpha included");
        for f in [cf::DIB, cf::DIBV5] {
            let (w, h, bpp, rows) = clip::reading(|| clip::dib_rows(f)).unwrap_or_else(|| panic!("format {f}"));
            assert_eq!((w, h, bpp), (33, 17, 32), "format {f}");
            let bgr = |p: &[u8]| p.chunks(4).map(|c| [c[0], c[1], c[2]]).collect::<Vec<_>>();
            assert_eq!(bgr(&rows), bgr(pic.pixels()), "format {f}: colours");
        }
    }

    /// CD-14's automated part: two 32-bit bitmaps without an alpha channel that differ only in the fourth byte
    /// are one item, and the take writes it fully opaque.
    fn cd_14_one_item_and_opaque_after_take() {
        let bgr: Vec<u8> = (0..16u32 * 16).flat_map(|i| [i as u8, (i * 3) as u8, (i * 7) as u8, 0]).collect();
        let g2: Vec<u8> = bgr.chunks(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        let mut k = Kit::new();
        assert!(matches!(k.copy("G1", vec![Fmt::Raw(cf::DIB, clip::dib(16, 16, 32, 0, &bgr))]), UpdateOutcome::Decided(Decision::Added(_))));
        k.tick();
        let o = k.copy("G2", vec![Fmt::Raw(cf::DIB, clip::dib(16, 16, 32, 0, &g2))]);
        assert_eq!(o, UpdateOutcome::Decided(Decision::Refreshed(k.id("G1"))));
        assert_eq!(k.readouts().total, 1);
        assert!(k.take("G1").result.is_ok());
        let (_, _, rows) = clip::reading(clip::bitmap).unwrap();
        assert!(rows.chunks(4).all(|p| p[3] == 255), "fully opaque");
        assert_eq!(rows, g2);
    }

    /// REQ-291: deleting the image that is on the clipboard does not change the clipboard: it is rendered
    /// before its pixel file goes.
    fn req_291_deleting_the_taken_image_keeps_the_clipboard() {
        let mut k = Kit::new();
        let pic = picture(5, 24, 24);
        k.copy_image("I", &pic);
        k.copy_text("later");
        assert!(k.take("I").result.is_ok());
        k.delete("I").unwrap();
        k.settle(100);
        let (_, _, rows) = clip::reading(clip::bitmap).expect("the image is still on the clipboard");
        assert_eq!(rows, pic.pixels());
        assert!(decided(&k.seen).len() == 2, "the rendering is not a copy: {:?}", k.seen);
    }

    /// When the program ends with its delayed image on the clipboard, the image is rendered and stays.
    fn the_delayed_image_stays_after_the_program_ends() {
        let mut k = Kit::new();
        let pic = picture(6, 40, 30);
        k.copy_image("I", &pic);
        k.copy_text("later");
        assert!(k.take("I").result.is_ok());
        k.stop();
        let (_, _, rows) = clip::reading(clip::bitmap).expect("the image is still on the clipboard");
        assert_eq!(rows, pic.pixels());
    }

    /// The picture of a FinalTools write for the user is written at once, not delayed.
    fn a_picture_for_the_user_is_written_at_once() {
        let mut k = Kit::new();
        let pic = opaque(8, 12, 9);
        let WriteOutcome::Written { seq } = k.engine().copy_for_user(Content::Image(pic.clone())) else { panic!() };
        assert!(matches!(k.update(seq), UpdateOutcome::Decided(Decision::Added(_))));
        k.stop();
        let (_, _, rows) = clip::reading(clip::bitmap).unwrap();
        assert_eq!(rows, pic.pixels());
    }

    // ---- takes that cannot be written ----------------------------------------------------------------------

    /// REQ-245: a take of a file item whose paths are all gone is refused without touching the clipboard; one
    /// with some paths gone writes the others.
    fn req_245_gone_paths_are_left_out_of_a_take() {
        let files = TempDir::new("files");
        let a = files.path().join("a.txt");
        let b = files.path().join("b.txt");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let mut k = Kit::new();
        k.copy_files("F", &[a.to_str().unwrap(), b.to_str().unwrap()]);
        k.copy_text("later");
        std::fs::remove_file(&a).unwrap();
        let r = k.take("F");
        assert_eq!(r.result, Ok(Written { skipped_paths: 1 }));
        assert_eq!(clip::reading(clip::paths), Some(vec![b.to_string_lossy().into_owned()]));
        k.copy_text("again later");
        std::fs::remove_file(&b).unwrap();
        let n = clip::seq();
        let r = k.engine().take(k.id("F"), TakeMode::Paste);
        assert_eq!(r.result, Err(Refusal::AllPathsGone));
        assert!(!r.paste && r.write.is_none());
        assert_eq!(clip::seq(), n, "the clipboard was not touched");
    }

    /// WIN-206's H part: a file list with a non-ASCII path and one longer than 260 characters, captured and
    /// taken.
    fn win_206_non_ascii_and_long_paths_are_captured_and_taken() {
        let files = TempDir::new("files");
        let han = files.path().join("资料 ☆ 𠀀.txt");
        std::fs::write(&han, b"x").unwrap();
        let mut deep = files.path().to_path_buf();
        while deep.as_os_str().len() < 280 {
            deep.push("a-rather-long-folder-name");
        }
        std::fs::create_dir_all(&deep).unwrap();
        let long = deep.join("long.txt");
        std::fs::write(&long, b"x").unwrap();
        let paths = [han.to_string_lossy().into_owned(), long.to_string_lossy().into_owned()];
        assert!(paths[1].chars().count() > 260);
        let mut k = Kit::new();
        assert!(matches!(k.copy_files("F", &[&paths[0], &paths[1]]), UpdateOutcome::Decided(Decision::Added(_))));
        assert_eq!(k.entry("F").unwrap().measure(), Measure::Files { files: 2, folders: 0, unknown: 0 });
        k.copy_text("later");
        assert_eq!(k.take("F").result, Ok(Written { skipped_paths: 0 }));
        assert_eq!(clip::reading(clip::paths), Some(paths.to_vec()));
    }

    /// REQ-243 (定稿 3): a take that finds a kept text unreadable leaves the clipboard as it was, sends no paste,
    /// and removes the item as a delete does, here from the pinned zone; the rest of the history stays.
    fn req_243_a_take_of_a_damaged_text_removes_it() {
        let piece = "长文本 kept in a file of its own ";
        let long = piece.repeat(400);
        let mut k = Kit::new();
        assert!(matches!(k.copy("long", vec![Fmt::Text(long.clone())]), UpdateOutcome::Decided(Decision::Added(_))));
        k.pin("long").unwrap();
        k.tick();
        assert!(matches!(k.copy_text("after"), UpdateOutcome::Decided(Decision::Added(_))));
        let held: Vec<_> = text_found(k.data.path(), piece).into_iter().filter(|p| p.to_string_lossy().contains("blobs")).collect();
        assert_eq!(held.len(), 1, "the text's own file");
        let mut b = std::fs::read(&held[0]).unwrap();
        b[100] ^= 0x20;
        std::fs::write(&held[0], &b).unwrap();
        let seq = clip::seq();
        let r = k.take_in("long", TakeMode::Paste);
        assert_eq!(r.result, Err(Refusal::TextDamaged));
        assert!(r.write.is_none() && !r.paste, "nothing written, no paste");
        assert_eq!(clip::seq(), seq, "the clipboard is not touched");
        assert_eq!(clip::reading(clip::text).as_deref(), Some("after"));
        assert_eq!(k.zones(), (vec![], vec!["after".to_string()]), "removed from the pinned zone");
        assert!(!held[0].exists(), "its kept text is deleted as a delete deletes it");
    }

    /// CI-09: a long text whose own file is damaged after the copy stays listed with the summary it had, and
    /// nothing is removed until a preview or a take finds it (REQ-243).
    fn ci_09_a_damaged_long_text_keeps_its_summary() {
        let piece = "长文本 kept in a file of its own ";
        let long = piece.repeat(400);
        let mut k = Kit::new();
        assert!(matches!(k.copy("L", vec![Fmt::Text(long.clone())]), UpdateOutcome::Decided(Decision::Added(_))));
        k.tick();
        assert!(matches!(k.copy_text("c"), UpdateOutcome::Decided(Decision::Added(_))));
        damage_text_file(&k, piece);
        let units: Vec<u16> = long.encode_utf16().collect();
        let rows = k.engine().summaries(vec![k.id("L")]);
        assert!(matches!(&rows[..], [RowSummary::Text(t)] if *t == text_row(&units, &[])), "the summary it had");
        assert_eq!(k.normal(), strings(&["c", "L"]));
        assert_eq!(k.readouts().total, 2);
    }

    /// CI-10 at the engine: the preview finds the damaged text, says so, and the item goes as a delete removes
    /// it; the clipboard is untouched and the other item previews as before (REQ-243).
    fn ci_10_a_preview_of_a_damaged_text_removes_it() {
        let piece = "长文本 kept in a file of its own ";
        let long = piece.repeat(400);
        let mut k = Kit::new();
        assert!(matches!(k.copy("L", vec![Fmt::Text(long)]), UpdateOutcome::Decided(Decision::Added(_))));
        k.tick();
        assert!(matches!(k.copy_text("c"), UpdateOutcome::Decided(Decision::Added(_))));
        let file = damage_text_file(&k, piece);
        let seq = clip::seq();
        assert!(matches!(k.engine().preview(k.id("L"), (400, 300)), Preview::Damaged));
        assert_eq!(k.normal(), strings(&["c"]));
        assert_eq!(k.readouts().total, 1);
        assert!(!file.exists(), "its kept text is deleted as a delete deletes it");
        assert_eq!(clip::seq(), seq, "the clipboard is not touched");
        assert!(matches!(k.engine().preview(k.id("c"), (400, 300)), Preview::Text { text, .. } if text == "c"));
        assert_eq!(k.take("c").result, Ok(Written { skipped_paths: 0 }));
    }

    /// CI-09 and CI-10 across a restart: a long text whose own file was damaged while the program was not
    /// running is listed after the start with the summary it had, kept in its addition record; a preview, or a
    /// take, then finds it and removes it (REQ-243).
    fn ci_09_ci_10_a_long_text_damaged_while_stopped_keeps_its_summary() {
        let piece = "长文本 damaged while the program was stopped ";
        let long = piece.repeat(400);
        let units: Vec<u16> = long.encode_utf16().collect();
        for by_take in [false, true] {
            let mut k = Kit::new();
            assert!(matches!(k.copy("L", vec![Fmt::Text(long.clone())]), UpdateOutcome::Decided(Decision::Added(_))));
            k.tick();
            assert!(matches!(k.copy_text("c"), UpdateOutcome::Decided(Decision::Added(_))));
            k.stop();
            damage_text_file(&k, piece);
            k.restart();
            let rows = k.engine().summaries(vec![k.id("L")]);
            assert!(matches!(&rows[..], [RowSummary::Text(t)] if *t == text_row(&units, &[])), "the summary it had");
            assert_eq!(k.normal(), strings(&["c", "L"]));
            assert_eq!(k.readouts().total, 2);
            if by_take {
                assert_eq!(k.take("L").result, Err(Refusal::TextDamaged));
            } else {
                assert!(matches!(k.engine().preview(k.id("L"), (400, 300)), Preview::Damaged));
            }
            assert_eq!(k.normal(), strings(&["c"]));
            assert_eq!(k.readouts().total, 1);
        }
    }

    // ---- alpha by REQ-221 (定稿 3) ---------------------------------------------------------------------------

    /// CD-15's automated part (plan 4.1: M, with the H part two items and G3's alpha of 128 kept): `CF_DIBV5`
    /// with `BI_RGB` and an alpha mask of `0xFF000000` declares alpha, so G3 (fourth byte 128) and G4 (255) are
    /// two items, and the take writes G3 with its alpha.
    fn cd_15_two_items_and_g3_alpha_kept_after_take() {
        let cell = spec_row("CD-15")[1];
        assert!(cell.contains("BI_RGB") && cell.contains("0xFF000000") && cell.contains("128") && cell.contains("255"), "{cell}");
        let with_alpha = |a: u8| {
            let base = opaque(15, 16, 12);
            let px: Vec<u8> = base.pixels().chunks(4).flat_map(|p| [p[0], p[1], p[2], a]).collect();
            ImageBody::new(16, 12, px, Alpha::Declared).unwrap()
        };
        let v5_bi_rgb = |i: &ImageBody| {
            let mut b = ft_clip_core::dib::write(i, ft_clip_core::dib::Form::V5).unwrap();
            b[16..20].copy_from_slice(&0u32.to_le_bytes());
            assert_eq!(&b[52..56], &0xFF00_0000u32.to_le_bytes(), "the alpha mask");
            Fmt::Raw(cf::DIBV5, b)
        };
        let (g3, g4) = (with_alpha(128), with_alpha(255));
        let mut k = Kit::new();
        assert!(matches!(k.copy("G3", vec![v5_bi_rgb(&g3)]), UpdateOutcome::Decided(Decision::Added(_))));
        k.tick();
        assert!(matches!(k.copy("G4", vec![v5_bi_rgb(&g4)]), UpdateOutcome::Decided(Decision::Added(_))), "a different alpha is different content");
        assert_eq!(k.readouts().image, 2);
        assert!(k.take("G3").result.is_ok());
        let (_, _, rows) = clip::reading(clip::bitmap).unwrap();
        assert_eq!(rows, g3.pixels(), "G3 with its alpha of 128");
    }

    /// The code owner's ruling: a 56-byte V3 header is not recognised, so its alpha mask declares nothing. The
    /// pure reader refuses that header size; the picture comes through the bitmap handle and is fully opaque,
    /// its colours kept. Windows makes no bitmap of its own from such a header (`CF_BITMAP` and `CF_DIBV5` are
    /// listed but give nothing), so the writer here puts the handle beside the block, as a program that offers
    /// both does; the block alone gives no picture and nothing is recorded.
    fn a_v3_header_is_read_through_the_handle_and_opaque() {
        let pic = opaque(31, 10, 6);
        let rows: Vec<u8> = pic.pixels().chunks(4).flat_map(|p| [p[0], p[1], p[2], 128]).collect();
        let mut block = Vec::new();
        for v in [56u32, 10, 6] {
            block.extend_from_slice(&v.to_le_bytes());
        }
        block[8..12].copy_from_slice(&(-6i32).to_le_bytes());
        block.extend_from_slice(&1u16.to_le_bytes());
        block.extend_from_slice(&32u16.to_le_bytes());
        block.extend_from_slice(&3u32.to_le_bytes());
        block.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        block.extend_from_slice(&[0; 16]);
        for m in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000] {
            block.extend_from_slice(&m.to_le_bytes());
        }
        assert_eq!(block.len(), 56);
        block.extend_from_slice(&rows);
        assert!(matches!(ft_clip_core::dib::peek(&block), Err(ft_clip_core::dib::DibError::Header(56))), "the pure reader refuses it");
        let mut k = Kit::new();
        assert!(!matches!(k.copy("V3 alone", vec![Fmt::Raw(cf::DIB, block.clone())]), UpdateOutcome::Decided(Decision::Added(_))));
        assert_eq!(k.zones(), (vec![], vec![]), "the block alone records nothing");
        k.tick();
        let handle = Fmt::Bitmap { width: 10, height: 6, rows: rows.clone() };
        assert!(matches!(k.copy("V3", vec![Fmt::Raw(cf::DIB, block), handle]), UpdateOutcome::Decided(Decision::Added(_))), "{:?}", k.seen);
        match k.content("V3") {
            Some(Content::Image(i)) => {
                assert_eq!((i.width(), i.height()), (10, 6));
                assert_eq!(i.pixels(), pic.pixels(), "opaque, colours kept");
            }
            _ => panic!("no picture"),
        }
    }

    // ---- 定稿 3 ---------------------------------------------------------------------------------------------

    /// CQ-34's clipboard part (REQ-220): a copy-only take writes the text exactly as copied; the five line
    /// breaks REQ-260 adds for the summary, and the line feed, stay as they are. The summary and the search are
    /// the core's (C).
    fn cq_34_clipboard_part_a_take_keeps_every_character() {
        let original = "a\u{000B}b\u{000C}c\u{0085}d\u{2028}e\u{2029}f\ng";
        let mut k = Kit::new();
        assert!(matches!(k.copy("L", vec![Fmt::Text(original.into())]), UpdateOutcome::Decided(Decision::Added(_))));
        k.copy_text("later");
        assert!(k.take("L").result.is_ok());
        let bytes = clip::reading(|| clip::data(cf::UNICODETEXT)).expect("the text");
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
        assert_eq!(units, original.encode_utf16().collect::<Vec<u16>>());
    }

    /// REQ-217: a bitmap of zero width or height does not count as a bitmap, so what else the copy holds decides:
    /// non-blank text makes a text item, blank text makes nothing.
    fn req_217_a_zero_size_bitmap_leaves_the_rest_to_decide() {
        let mut k = Kit::new();
        let zero = || Fmt::Raw(cf::DIB, clip::dib(0, 480, 32, 0, &[]));
        let o = k.copy("text", vec![zero(), Fmt::Text("说明".into())]);
        assert!(matches!(o, UpdateOutcome::Decided(Decision::Added(_))), "{o:?}");
        assert_eq!(text_of(k.content("text")), "说明");
        let o = k.copy("blank", vec![zero(), Fmt::Text("  \t".into())]);
        assert!(matches!(o, UpdateOutcome::Skipped(_) | UpdateOutcome::Decided(Decision::Skipped(_))), "{o:?}");
        assert_eq!(k.readouts().total, 1);
        assert_eq!(k.readouts().image, 0);
    }

    // ---- start, recording, and the private station ---------------------------------------------------------

    /// The test kit's own guard: the clipboard thread and the writers run on the private station's desktop.
    fn the_clipboard_thread_runs_on_the_private_station() {
        let joined = Arc::new(AtomicBool::new(false));
        let j = joined.clone();
        let hooks = IoHooks {
            thread_start: Some(Box::new(move || {
                let ok = kit::station::join_thread();
                j.store(ok, Ordering::SeqCst);
                ok
            })),
            ..IoHooks::default()
        };
        let data = TempDir::new("data");
        let e = ft_clip_win::engine::Engine::start(data.path(), ft_clip_win::engine::EngineOptions { io: hooks, ..Default::default() }).unwrap();
        assert!(joined.load(Ordering::SeqCst));
        assert!(!kit::station::station().winsta_name.eq_ignore_ascii_case("WinSta0"));
        e.stop();
    }

    /// REQ-208: copies made while recording is off are not opened at all, and switching recording on does not
    /// collect what is on the clipboard then.
    fn req_208_recording_off_does_not_read_and_on_does_not_catch_up() {
        let mut k = Kit::new();
        k.settings(|s| s.record = false).unwrap();
        let o = k.copy_text("paused");
        assert_eq!(o, UpdateOutcome::Skipped(ft_clip_core::capture::Skip::Off));
        k.settings(|s| s.record = true).unwrap();
        k.engine().catch_up();
        assert!(k.settle(200).iter().all(|e| !matches!(e, Event::Update { .. })));
        assert_eq!(k.readouts().total, 0);
    }

    /// A summon's catch-up handles a change no update reported, once.
    fn a_catch_up_handles_a_missed_change_once() {
        let mut k = Kit::new();
        k.engine().test_unlisten();
        let _ = k.engine().settings();
        let n = k.writer.text("missed");
        assert!(k.settle(200).is_empty());
        k.engine().catch_up();
        assert!(matches!(k.update(n), UpdateOutcome::Decided(Decision::Added(_))));
        k.engine().catch_up();
        assert!(k.settle(200).iter().all(|e| !matches!(e, Event::Update { .. })), "a second catch-up reads nothing");
    }
}

// ---- no clipboard ---------------------------------------------------------------------------------------------

/// The retry schedule of plan 1.4: 0, 5, 10, 20, 40, 80, 160 and 320 ms, then every 100 ms, and a last attempt
/// at the deadline itself.
#[test]
fn retry_schedule_up_to_each_deadline() {
    let all = |d| (0..).map_while(|n| attempt_at(n, d)).collect::<Vec<u64>>();
    assert_eq!(all(READ_DEADLINE_MS), vec![0, 5, 10, 20, 40, 80, 160, 320, 420, 520, 620, 720, 800]);
    assert_eq!(all(WRITE_DEADLINE_MS), vec![0, 5, 10, 20, 40, 80, 160, 320, 420, 500]);
    assert_eq!((READ_DEADLINE_MS, WRITE_DEADLINE_MS), (800, 500));
}

/// The source of a copy is named by the file description of the process's executable, else its file name.
#[test]
fn req_202_the_source_is_named_by_its_executable() {
    let me = ft_clip_win::engine::source_of_process(std::process::id()).expect("this process");
    let exe = std::env::current_exe().unwrap();
    assert_eq!(me, exe.file_name().unwrap().to_string_lossy(), "no version resource: the file name");
    let sys = std::path::Path::new(&std::env::var("SystemRoot").unwrap()).join("System32").join("cmd.exe");
    let mut other = Command::new(&sys)
        .arg("/q")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(kit::child::CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    let name = ft_clip_win::engine::source_of_process(other.id());
    let _ = other.kill();
    let _ = other.wait();
    let name = name.expect("the command processor");
    assert!(!name.is_empty() && !name.eq_ignore_ascii_case("cmd.exe"), "the description, not the file name: {name}");
}

/// WIN-208: no source of the workspace uses the system's clipboard-history interface, and no manifest enables
/// the part of the `windows` crate that holds it.
#[test]
fn win_208_no_use_of_the_clipboard_history_interface() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let banned = [
        "ApplicationModel_DataTransfer",
        "ApplicationModel::DataTransfer",
        "GetHistoryItemsAsync",
        "ClipboardHistoryItem",
        "SetHistoryItemAsContent",
        "DeleteItemFromHistory",
        "IsHistoryEnabled",
        "ClipboardHistoryChanged",
    ];
    let mut stack = vec![root.join("crates"), root.join("src")];
    let mut scanned = 0;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "target") {
                    stack.push(p);
                }
                continue;
            }
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
            if !(ext == "rs" || p.file_name().is_some_and(|n| n == "Cargo.toml")) || p.ends_with("clip_thread.rs") {
                continue;
            }
            let s = std::fs::read_to_string(&p).unwrap_or_default();
            scanned += 1;
            for b in banned {
                assert!(!s.contains(b), "{} uses {b}", p.display());
            }
        }
    }
    let top = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(!top.contains("ApplicationModel"));
    assert!(scanned > 50, "the scan reached the sources ({scanned} files)");
}
