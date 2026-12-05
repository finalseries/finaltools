//! Phase 3's H check (plan 4.4): the process is killed between every two durable steps of a capture (inline
//! text, large text, image), a refresh of a file item, a delete, a clear of 1,000 items and an eviction during
//! an add, and the store is restarted from what the kill left on disk.
//!
//! **How the steps are enumerated.** The store reports every durable step to its probe once the step is on
//! disk and before the next one begins. A counting run of the operation, in a child process, lists them; the
//! list must equal the steps this file writes down from the plan for that operation. For a list of `T` steps
//! the kill points are `n = 0..=T`: after `n` steps, so before the first, between every two, and after the
//! last.
//!
//! **How the process is stopped at step n.** For each `n` the test copies the operation's starting folder,
//! starts this test binary again as a child (the `kill_child` test below, which does nothing unless the
//! variables of this file are set), and the child opens the store there and runs the operation. When its
//! `n`th durable step is done it prints a line and sleeps; the test reads that line and kills the child
//! (`Child::kill`, which terminates the process), waits for it, and then restarts the store from the folder.
//! The children skip the OS flush: it protects against power loss, and what a killed process leaves on disk
//! does not depend on it. `flushes_come_before_every_next_step` proves the flushes are there.
//!
//! **After every restart:** the zones, read back item by item (text, paths with kinds, pixels), equal the
//! expected ones: those before the operation while its deciding record is not yet appended, those after it
//! once it is; the readouts equal those of the expected history and `disk_bytes` equals what the history's
//! items occupy in the folder (REQ-298); no temporary file is left; and no text or 32-byte window of pixels of a removed item (or of a
//! capture that did not happen) is found in any file of the folder, as UTF-8 or as UTF-16.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ft_clip_core::content::{Content, ImageBody, PathKind};
use ft_clip_core::history::{Clear, History, Readouts};
use ft_clip_core::model::ItemId;
use ft_clip_core::settings::ClipSettings;
use ft_clip_win::store::{label as step, FileStore, Opened, Options, Probe};
use support::*;

const ENV_SCENARIO: &str = "FT_CLIP_KILL_SCENARIO";
const ENV_DIR: &str = "FT_CLIP_KILL_DIR";
const ENV_AT: &str = "FT_CLIP_KILL_AT";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    InlineCapture,
    LargeCapture,
    ImageCapture,
    FileRefresh,
    Delete,
    DeleteFiles,
    Clear1000,
    EvictingAdd,
}

const ALL: [Scenario; 8] = [
    Scenario::InlineCapture,
    Scenario::LargeCapture,
    Scenario::ImageCapture,
    Scenario::FileRefresh,
    Scenario::Delete,
    Scenario::DeleteFiles,
    Scenario::Clear1000,
    Scenario::EvictingAdd,
];

/// Large texts: longer than the 8 KiB the log keeps inline.
fn large(tag: &str) -> String {
    format!("<{tag}>").repeat(1_500)
}

fn new_inline() -> Content {
    text("new-inline-☆𠀀")
}
fn new_large() -> Content {
    text(&large("new-large-☆"))
}
fn new_image() -> ImageBody {
    picture(901, 40, 30)
}
fn doomed_image() -> ImageBody {
    picture(902, 40, 30)
}
/// The file item: added, refreshed once in the starting folder, refreshed again by the operation.
fn file_add() -> Content {
    files(&[("C:\\ft-kill-gone\\A.txt", PathKind::Unknown), ("C:\\ft-kill-gone\\b.txt", PathKind::Unknown)])
}
fn file_first_refresh() -> Content {
    files(&[("c:/FT-KILL-GONE/B.TXT", PathKind::Unknown), ("C:\\ft-kill-gone\\a.txt", PathKind::Unknown)])
}
fn file_second_refresh() -> Content {
    files(&[("C:\\ft-kill-gone\\b.txt", PathKind::Unknown), ("C:\\FT-KILL-GONE\\a.TXT", PathKind::Unknown)])
}
/// The file item a delete removes: its addition and its refresh both hold paths.
fn doomed_files_add() -> Content {
    files(&[(r"C:\ft-kill-del\x.txt", PathKind::Unknown), (r"C:\ft-kill-del\y.txt", PathKind::Unknown)])
}
fn doomed_files_refresh() -> Content {
    files(&[("c:/FT-KILL-DEL/Y.TXT", PathKind::Unknown), (r"C:\ft-kill-del\x.txt", PathKind::Unknown)])
}
/// Inline texts that keep the log mostly live, so no compaction runs at the delete or at the restart: a
/// compaction would remove a dead record's bytes whether or not the kill zeroed them first.
fn ballast() -> Vec<String> {
    (0..3).map(|i| format!("<ballast-{i}>").repeat(300)).collect()
}
/// The 1,000 texts a clear removes, all marked so one scan finds any of them.
const CLEARED: &str = "☠clr-";

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Scenario::InlineCapture => "inline-capture",
            Scenario::LargeCapture => "large-capture",
            Scenario::ImageCapture => "image-capture",
            Scenario::FileRefresh => "file-refresh",
            Scenario::Delete => "delete",
            Scenario::DeleteFiles => "delete-files",
            Scenario::Clear1000 => "clear-1000",
            Scenario::EvictingAdd => "evicting-add",
        }
    }

    fn from_name(name: &str) -> Scenario {
        ALL.into_iter().find(|s| s.name() == name).expect("a scenario")
    }

    fn settings(self) -> ClipSettings {
        match self {
            Scenario::EvictingAdd => ClipSettings { max_items: 3, ..ClipSettings::default() },
            _ => ClipSettings::default(),
        }
    }

    /// The starting folder.
    fn build(self, dir: &Path) {
        let Opened { mut store, mut history, .. } = FileStore::open_with(dir, self.settings(), Options { flush: false, probe: None });
        let mut now = T0;
        let mut put = |h: &mut History, s: &mut FileStore, c: &Content| {
            now = now.plus(1);
            assert!(matches!(copy(h, s, c, now), ft_clip_core::capture::Decision::Added(_) | ft_clip_core::capture::Decision::Refreshed(_)));
            now
        };
        match self {
            Scenario::InlineCapture | Scenario::LargeCapture | Scenario::ImageCapture => {
                put(&mut history, &mut store, &text("keep-1"));
                put(&mut history, &mut store, &Content::Image(picture(903, 20, 20)));
                put(&mut history, &mut store, &text(&large("keep-large")));
            }
            Scenario::FileRefresh => {
                put(&mut history, &mut store, &file_add());
                put(&mut history, &mut store, &text("keep-1"));
                put(&mut history, &mut store, &file_first_refresh());
                put(&mut history, &mut store, &text("keep-2"));
            }
            Scenario::Delete => {
                put(&mut history, &mut store, &text("keep-1"));
                put(&mut history, &mut store, &Content::Image(doomed_image()));
                put(&mut history, &mut store, &text("keep-2"));
            }
            Scenario::DeleteFiles => {
                for b in ballast() {
                    put(&mut history, &mut store, &text(&b));
                }
                put(&mut history, &mut store, &doomed_files_add());
                put(&mut history, &mut store, &text("keep-1"));
                put(&mut history, &mut store, &doomed_files_refresh());
                put(&mut history, &mut store, &text("keep-2"));
            }
            Scenario::Clear1000 => {
                let at = put(&mut history, &mut store, &text("pinned-keep"));
                let first = history.at(T0, &mut Untouched).normal().next().unwrap().id();
                history.pin(first, at, &mut store).unwrap();
                for c in clear_items() {
                    put(&mut history, &mut store, &c);
                }
            }
            Scenario::EvictingAdd => {
                put(&mut history, &mut store, &text(&large("evicted")));
                put(&mut history, &mut store, &text("keep-1"));
                put(&mut history, &mut store, &Content::Image(picture(904, 20, 20)));
            }
        }
    }

    /// The operation, at a time after the starting folder's.
    fn run(self, history: &mut History, store: &mut FileStore) {
        let now = T0.plus(1_000_000);
        match self {
            Scenario::InlineCapture => drop(copy(history, store, &new_inline(), now)),
            Scenario::LargeCapture => drop(copy(history, store, &new_large(), now)),
            Scenario::ImageCapture => drop(copy(history, store, &Content::Image(new_image()), now)),
            Scenario::FileRefresh => drop(copy(history, store, &file_second_refresh(), now)),
            Scenario::Delete => {
                let id = find(history, store, &label(&Content::Image(doomed_image())));
                history.delete(id, now, store).unwrap();
            }
            Scenario::DeleteFiles => {
                let id = find(history, store, &label(&doomed_files_refresh()));
                history.delete(id, now, store).unwrap();
            }
            Scenario::Clear1000 => {
                let n = history.clear(Clear { kind: None, pinned_too: false }, now, store).unwrap();
                assert_eq!(n, 1_000);
            }
            Scenario::EvictingAdd => drop(copy(history, store, &new_inline(), now)),
        }
    }

    /// The zones (pinned, normal) before and after the operation, written down from the vectors' rules.
    fn zones(self, after: bool) -> (Vec<String>, Vec<String>) {
        let l = |c: &Content| label(c);
        let image = |i: ImageBody| label(&Content::Image(i));
        let base = || vec![large("keep-large"), image(picture(903, 20, 20)), "keep-1".to_string()];
        let normal = match (self, after) {
            (Scenario::InlineCapture, false) | (Scenario::LargeCapture, false) | (Scenario::ImageCapture, false) => base(),
            (Scenario::InlineCapture, true) => [vec![l(&new_inline())], base()].concat(),
            (Scenario::LargeCapture, true) => [vec![l(&new_large())], base()].concat(),
            (Scenario::ImageCapture, true) => [vec![image(new_image())], base()].concat(),
            // REQ-225: the refreshed file item moves to the front and takes the new order and kinds.
            (Scenario::FileRefresh, false) => vec!["keep-2".to_string(), l(&file_first_refresh()), "keep-1".to_string()],
            (Scenario::FileRefresh, true) => vec![l(&file_second_refresh()), "keep-2".to_string(), "keep-1".to_string()],
            (Scenario::Delete, false) => vec!["keep-2".to_string(), image(doomed_image()), "keep-1".to_string()],
            (Scenario::Delete, true) => vec!["keep-2".to_string(), "keep-1".to_string()],
            (Scenario::DeleteFiles, false) => {
                [vec!["keep-2".to_string(), l(&doomed_files_refresh()), "keep-1".to_string()], ballast().into_iter().rev().collect()].concat()
            }
            (Scenario::DeleteFiles, true) => [vec!["keep-2".to_string(), "keep-1".to_string()], ballast().into_iter().rev().collect()].concat(),
            (Scenario::Clear1000, false) => clear_items().iter().rev().map(label).collect(),
            (Scenario::Clear1000, true) => vec![],
            // REQ-232 with 最大条数 3: the oldest leaves.
            (Scenario::EvictingAdd, false) => vec![image(picture(904, 20, 20)), "keep-1".to_string(), large("evicted")],
            (Scenario::EvictingAdd, true) => vec![l(&new_inline()), image(picture(904, 20, 20)), "keep-1".to_string()],
        };
        let pinned = if self == Scenario::Clear1000 { vec!["pinned-keep".to_string()] } else { vec![] };
        (pinned, normal)
    }

    /// The durable steps of the operation, in order (plan 1.3).
    fn steps(self) -> Vec<&'static str> {
        use step::*;
        let kill_inline = [ZERO, OVERWRITE].as_slice();
        let kill_large = [ZERO, OVERWRITE, DELETE].as_slice();
        let kill_image = [ZERO, OVERWRITE, DELETE, DELETE].as_slice();
        match self {
            Scenario::InlineCapture => vec![APPEND],
            Scenario::LargeCapture => vec![WRITE, RENAME, APPEND],
            Scenario::ImageCapture => vec![WRITE, RENAME, WRITE, RENAME, APPEND],
            // The refresh, then the kill of the refresh it supersedes.
            Scenario::FileRefresh => [&[APPEND][..], kill_inline].concat(),
            Scenario::Delete => [&[APPEND][..], kill_image].concat(),
            // Both records zeroed, then both headers dead.
            Scenario::DeleteFiles => vec![APPEND, ZERO, ZERO, OVERWRITE, OVERWRITE],
            Scenario::Clear1000 => {
                // The intent, then one kill per item, most recent first (the removal list's order), then the
                // compaction the dead records call for.
                let mut v = vec![APPEND];
                for c in clear_items().iter().rev() {
                    v.extend_from_slice(match c {
                        Content::Image(_) => kill_image,
                        Content::Text(t) if t.units().len() * 2 > 8_192 => kill_large,
                        _ => kill_inline,
                    });
                }
                v.extend_from_slice(&[LOG_WRITE, LOG_RENAME]);
                v
            }
            Scenario::EvictingAdd => [&[APPEND][..], kill_large].concat(),
        }
    }

    /// Byte strings that no file may hold before (`false`) or after (`true`) the deciding record.
    fn gone(self, after: bool) -> Vec<Needle> {
        match (self, after) {
            (Scenario::InlineCapture, false) => vec![Needle::Text("new-inline-☆𠀀".into())],
            (Scenario::LargeCapture, false) => vec![Needle::Text("<new-large-☆>".into())],
            (Scenario::ImageCapture, false) => vec![Needle::Bytes(pixel_window(&new_image()))],
            (Scenario::FileRefresh, true) => vec![Needle::Text("c:/FT-KILL-GONE/B.TXT".into())],
            (Scenario::Delete, true) => vec![Needle::Bytes(pixel_window(&doomed_image()))],
            (Scenario::DeleteFiles, true) => vec![Needle::Text("ft-kill-del".into()), Needle::Text("FT-KILL-DEL".into())],
            (Scenario::Clear1000, true) => {
                let mut v = vec![Needle::Text(CLEARED.into())];
                v.extend(clear_items().iter().filter_map(|c| match c {
                    Content::Image(i) => Some(Needle::Bytes(pixel_window(i))),
                    _ => None,
                }));
                v
            }
            (Scenario::EvictingAdd, true) => vec![Needle::Text("<evicted>".into())],
            _ => vec![],
        }
    }
}

/// The 1,000 items of the clear: inline texts, with two large texts and two images among them.
fn clear_items() -> Vec<Content> {
    (0..1_000)
        .map(|i| match i {
            100 | 600 => text(&large(&format!("{CLEARED}{i:04}"))),
            300 | 900 => Content::Image(picture(1_000 + i, 16, 12)),
            _ => text(&format!("{CLEARED}{i:04}")),
        })
        .collect()
}

enum Needle {
    Text(String),
    Bytes(Vec<u8>),
}

fn find(history: &mut History, store: &FileStore, want: &str) -> ItemId {
    let v = history.at(T0, &mut Untouched);
    let ids: Vec<ItemId> = v.pinned().chain(v.normal()).map(|e| e.id()).collect();
    ids.into_iter().find(|id| store.content(*id).is_ok_and(|c| label(&c) == want)).expect("the item")
}

// ---- the child --------------------------------------------------------------------------------------------------

struct KillAt {
    at: Option<usize>,
    armed: Arc<Mutex<bool>>,
    done: usize,
}

impl Probe for KillAt {
    fn durable(&mut self, step: &'static str) {
        if !*self.armed.lock().unwrap() {
            return;
        }
        self.done += 1;
        println!("@@STEP {step}");
        if Some(self.done) == self.at {
            stop_here(self.done);
        }
    }
}

/// Says so on stdout and waits to be killed.
fn stop_here(n: usize) -> ! {
    println!("@@AT {n}");
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3_600));
    }
}

/// The child process: runs one operation on the folder it is given, stopping after the step it is given.
/// Without the variables (a plain test run) it does nothing.
#[test]
fn kill_child() {
    let (Ok(name), Ok(dir)) = (std::env::var(ENV_SCENARIO), std::env::var(ENV_DIR)) else { return };
    let scenario = Scenario::from_name(&name);
    let at = std::env::var(ENV_AT).ok().map(|s| s.parse::<usize>().unwrap());
    let armed = Arc::new(Mutex::new(false));
    let probe = KillAt { at, armed: armed.clone(), done: 0 };
    let Opened { mut store, mut history, .. } =
        FileStore::open_with(Path::new(&dir), scenario.settings(), Options { flush: false, probe: Some(Box::new(probe)) });
    *armed.lock().unwrap() = true;
    if at == Some(0) {
        stop_here(0);
    }
    scenario.run(&mut history, &mut store);
    println!("@@DONE");
}

/// Runs the child on `dir`. With `at`, kills it once it reports that step, and returns `None`; without, lets
/// it finish and returns the steps it reported.
fn child(scenario: Scenario, dir: &Path, at: Option<usize>) -> Option<Vec<String>> {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["kill_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(ENV_SCENARIO, scenario.name())
        .env(ENV_DIR, dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(n) = at {
        cmd.env(ENV_AT, n.to_string());
    }
    let mut proc = cmd.spawn().expect("start the child");
    let out = BufReader::new(proc.stdout.take().unwrap());
    let mut steps = Vec::new();
    let mut stopped = false;
    let mut done = false;
    for line in out.lines() {
        let line = line.unwrap();
        // The test harness writes `test kill_child ... ` without a line end before the child's first line.
        let line = line.find("@@").map_or("", |i| &line[i..]);
        if let Some(s) = line.strip_prefix("@@STEP ") {
            steps.push(s.to_string());
        } else if let Some(n) = line.strip_prefix("@@AT ") {
            assert_eq!(n.parse::<usize>().ok(), at, "{} stopped at the wrong step", scenario.name());
            stopped = true;
            break;
        } else if line == "@@DONE" {
            done = true;
        }
    }
    if stopped {
        proc.kill().expect("kill the child");
        proc.wait().unwrap();
        return None;
    }
    let status = proc.wait().unwrap();
    assert!(status.success() && done, "{} child failed before step {at:?}", scenario.name());
    assert!(at.is_none(), "{} ended before step {at:?}", scenario.name());
    Some(steps)
}

// ---- the parent -------------------------------------------------------------------------------------------------

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            fs::copy(e.path(), &target).unwrap();
        }
    }
}

/// What a restart must show.
struct Expect {
    zones: (Vec<String>, Vec<String>),
    readouts: Readouts,
}

fn restart(scenario: Scenario, dir: &Path) -> (Opened, (Vec<String>, Vec<String>), Readouts) {
    let mut opened = FileStore::open_with(dir, scenario.settings(), Options { flush: false, probe: None });
    let z = zones(&mut opened.history, &opened.store);
    let disk = opened.store.disk_bytes();
    let r = opened.history.at(T0, &mut Untouched).readouts(disk);
    (opened, z, r)
}

/// Checks the folder after a restart against what the kill point should have left.
fn check(scenario: Scenario, dir: &Path, n: usize, after: bool, expect: &Expect) -> Result<(), String> {
    let (mut opened, z, r) = restart(scenario, dir);
    let at = format!("{} killed after {n} steps", scenario.name());
    if opened.report.recovery_incomplete {
        return Err(format!("{at}: recovery incomplete"));
    }
    if z != expect.zones {
        return Err(format!("{at}: zones {:?}, expected {:?}", short(&z), short(&expect.zones)));
    }
    let disk = history_bytes(dir, &held_ids(&mut opened.history));
    if r != (Readouts { disk_bytes: disk, ..expect.readouts }) || r.disk_bytes != disk {
        return Err(format!("{at}: readouts {r:?}, expected {:?} with disk_bytes {disk}", expect.readouts));
    }
    drop(opened);
    let all = snapshot(dir);
    if let Some(t) = all.keys().find(|k| k.ends_with(".tmp")) {
        return Err(format!("{at}: temporary file {t} left"));
    }
    for needle in scenario.gone(after) {
        let (what, found) = match &needle {
            Needle::Text(s) => (s.clone(), text_found(dir, s)),
            Needle::Bytes(b) => ("pixels".to_string(), files_holding(dir, b)),
        };
        if !found.is_empty() {
            return Err(format!("{at}: {what} found in {found:?}"));
        }
    }
    Ok(())
}

fn short(z: &(Vec<String>, Vec<String>)) -> (Vec<String>, Vec<String>) {
    let cut = |v: &Vec<String>| v.iter().map(|s| s.chars().take(40).collect()).collect();
    (cut(&z.0), cut(&z.1))
}

/// Every kill point of one operation. Returns the number of points.
fn kill_everywhere(scenario: Scenario) -> usize {
    let root = TempDir::new(scenario.name());
    let template = root.path().join("template");
    scenario.build(&template);

    // The counting run, and the history before and after the operation.
    let before = {
        let (_, z, r) = restart(scenario, &template);
        assert_eq!(z, scenario.zones(false), "{} starting folder", scenario.name());
        Expect { zones: z, readouts: r }
    };
    let full = root.path().join("full");
    copy_dir(&template, &full);
    let trace = child(scenario, &full, None).unwrap();
    let expected: Vec<String> = scenario.steps().iter().map(|s| s.to_string()).collect();
    assert_eq!(trace, expected, "{}: the durable steps are the plan's", scenario.name());
    let after = {
        let (_, z, r) = restart(scenario, &full);
        assert_eq!(z, scenario.zones(true), "{} after the operation", scenario.name());
        Expect { zones: z, readouts: r }
    };
    let decided = trace.iter().position(|s| s == step::APPEND).expect("an append") + 1;

    let points = trace.len() + 1;
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(BTreeMap::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let n = next.fetch_add(1, Ordering::Relaxed);
                if n >= points {
                    break;
                }
                let dir: PathBuf = root.path().join(format!("kill-{n}"));
                copy_dir(&template, &dir);
                child(scenario, &dir, Some(n));
                let is_after = n >= decided;
                if let Err(e) = check(scenario, &dir, n, is_after, if is_after { &after } else { &before }) {
                    failures.lock().unwrap().insert(n, e);
                }
                let _ = fs::remove_dir_all(&dir);
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{} of {points} kill points failed; first: {:?}", failures.len(), failures.values().next());
    points
}

#[test]
fn kill_between_every_two_steps_of_an_inline_text_capture() {
    assert_eq!(kill_everywhere(Scenario::InlineCapture), 2);
}

#[test]
fn kill_between_every_two_steps_of_a_large_text_capture() {
    assert_eq!(kill_everywhere(Scenario::LargeCapture), 4);
}

#[test]
fn kill_between_every_two_steps_of_an_image_capture() {
    assert_eq!(kill_everywhere(Scenario::ImageCapture), 6);
}

#[test]
fn kill_between_every_two_steps_of_a_file_item_refresh() {
    assert_eq!(kill_everywhere(Scenario::FileRefresh), 4);
}

#[test]
fn kill_between_every_two_steps_of_a_delete_of_an_image() {
    assert_eq!(kill_everywhere(Scenario::Delete), 6);
}

#[test]
fn kill_between_every_two_steps_of_a_delete_of_a_refreshed_file_item() {
    assert_eq!(kill_everywhere(Scenario::DeleteFiles), 6);
}

#[test]
fn kill_between_every_two_steps_of_a_clear_of_1000_items() {
    // 1 intent, 996 inline kills of 2 steps, 2 large-text kills of 3, 2 image kills of 4, 2 compaction steps.
    assert_eq!(kill_everywhere(Scenario::Clear1000), 1 + 996 * 2 + 2 * 3 + 2 * 4 + 2 + 1);
}

#[test]
fn kill_between_every_two_steps_of_an_eviction_during_an_add() {
    assert_eq!(kill_everywhere(Scenario::EvictingAdd), 5);
}

/// The flushes the plan orders: with flushing on, every step that writes bytes is flushed before the next
/// step begins. A rename is written through by the call itself; a deletion has nothing to flush.
#[test]
fn flushes_come_before_every_next_step() {
    for scenario in ALL {
        let root = TempDir::new("flush");
        let dir = root.path().join("store");
        scenario.build(&dir);
        let watch = Watch::default();
        let Opened { mut store, mut history, .. } = FileStore::open_with(&dir, scenario.settings(), watch.options(true));
        watch.clear();
        scenario.run(&mut history, &mut store);
        let trace = watch.trace();
        let steps: Vec<&str> = trace.iter().copied().filter(|s| *s != FLUSH).collect();
        assert_eq!(steps, scenario.steps(), "{}", scenario.name());
        for (i, s) in trace.iter().enumerate() {
            let writes = [step::WRITE, step::APPEND, step::ZERO, step::OVERWRITE, step::CUT, step::LOG_WRITE].contains(s);
            if writes {
                assert!(i > 0 && trace[i - 1] == FLUSH, "{}: {s} at {i} is not flushed", scenario.name());
            }
        }
    }
}
