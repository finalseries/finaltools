//! How the Windows side behaves when something fails or is slow: unreadable shortcut files, scans that hang,
//! slow existence checks, change bursts, failed folder lookups, failed writes, unreadable stored files, the
//! log, the icon cache, the single-instance name, the monitor fallback and the launch mailbox. Each test fails
//! without the behaviour it names. Everything runs on temporary folders.

use std::collections::{HashMap, HashSet};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ft_launcher_core::catalog::{CatalogBuilder, CatalogSnapshot, EntryKey, RawItem, RawTarget, ScanOutcome, SourceHealth, SourceId};
use ft_launcher_core::persist::{encode_user_data, USER_DATA_FILE};
use ft_launcher_core::session::LaunchOutcome;
use ft_launcher_core::user::UserData;
use ft_launcher_win::app::{icon_keep, prune_icons};
use ft_launcher_win::indexer::{self, FromIndexer, Scanned, Scanner, SystemScanner, Timing, ToIndexer};
use ft_launcher_win::instance::window_title;
use ft_launcher_win::live::LaunchMailbox;
use ft_launcher_win::monitors;
use ft_launcher_win::sources::{scan_folder, Folder, SourceDirs};
use ft_launcher_win::storage::Store;
use ft_launcher_win::util::{Apartment, LogFile};
use windows::core::{Interface, GUID, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("ft-failures-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Temp(p)
    }
    fn dir(&self, rel: &str) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_lnk(file: &Path, target: &str, args: &str, workdir: &str) {
    // SAFETY: COM calls on a shell link created here; strings outlive the calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.SetPath(&HSTRING::from(target)).unwrap();
        link.SetArguments(&HSTRING::from(args)).unwrap();
        link.SetWorkingDirectory(&HSTRING::from(workdir)).unwrap();
        link.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(file.as_os_str()), true).unwrap();
    }
}

fn names(snapshot: &CatalogSnapshot) -> Vec<String> {
    let mut v: Vec<String> = snapshot.entries.iter().map(|e| e.name.display.to_string()).collect();
    v.sort();
    v
}

fn item(name: &str) -> RawItem {
    RawItem {
        source: SourceId::PackagedApps,
        file: None,
        display_name: name.into(),
        target: RawTarget::Packaged { app_id: format!("Test.{name}_0000000000000!App") },
    }
}

fn wait_catalog(rx: &Receiver<FromIndexer>, within: Duration, what: &str, pred: impl Fn(&CatalogSnapshot) -> bool) -> Arc<CatalogSnapshot> {
    let end = Instant::now() + within;
    let mut last = None;
    while Instant::now() < end {
        if let Ok(FromIndexer::Catalog(c)) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if pred(&c) {
                return c;
            }
            last = Some(c);
        }
    }
    panic!("{what}: not seen within {within:?}; last catalog {:?}", last.map(|c| names(&c)));
}

/// A scanner for the packaged-apps source only, whose items, blocking and existence checks the test controls.
struct Fake {
    items: Mutex<Vec<RawItem>>,
    scans: AtomicUsize,
    running: AtomicUsize,
    most_at_once: AtomicUsize,
    /// While set, a scan waits for a message on this channel before it returns.
    hold: Mutex<Option<Receiver<()>>>,
    /// Existence checks of this path never return until the test ends.
    slow_path: String,
    slow_gate: Mutex<Option<Receiver<()>>>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            items: Mutex::new(Vec::new()),
            scans: AtomicUsize::new(0),
            running: AtomicUsize::new(0),
            most_at_once: AtomicUsize::new(0),
            hold: Mutex::new(None),
            slow_path: "C:/slow/item.exe".into(),
            slow_gate: Mutex::new(None),
        }
    }
}

impl Scanner for Fake {
    fn enabled(&self, source: SourceId) -> bool {
        source == SourceId::PackagedApps
    }
    fn scan(&self, _source: SourceId, _want_watch: bool) -> Scanned {
        self.scans.fetch_add(1, Ordering::SeqCst);
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_at_once.fetch_max(now, Ordering::SeqCst);
        let hold = self.hold.lock().unwrap().take();
        if let Some(rx) = hold {
            let _ = rx.recv();
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
        Scanned { outcome: ScanOutcome::Ok(self.items.lock().unwrap().clone()), watch: None, watch_covers: false }
    }
    fn exists(&self, path: &str) -> bool {
        if path == self.slow_path {
            let gate = self.slow_gate.lock().unwrap().take();
            if let Some(rx) = gate {
                let _ = rx.recv();
            }
        }
        true
    }
    /// A catalog holding an entry named "Poison" cannot be built: the build panics.
    fn build(&self, builder: &CatalogBuilder) -> CatalogSnapshot {
        let c = builder.build();
        assert!(!names(&c).contains(&"Poison".to_string()), "a build that fails");
        c
    }
}

fn fast_timing() -> Timing {
    Timing {
        bound: Duration::from_millis(1500),
        quiet: Duration::from_millis(100),
        quiet_cap: Duration::from_millis(300),
        shown_rescan: Duration::from_millis(500),
        scan_deadline: Duration::from_millis(200),
        retry: [Duration::from_millis(50); 4],
    }
}

// ------------------------------------------------------------------------------------------- sources

/// REQ-27, finding 1: a shortcut that cannot be read (here: held open by another process without sharing)
/// keeps the item it gave before; the scan is partial, never a shorter list.
#[test]
fn a_shortcut_that_cannot_be_read_keeps_its_earlier_item() {
    let _com = Apartment::enter();
    let t = Temp::new("locked");
    let menu = t.dir("menu");
    let exe = t.dir("Apps").join("app.exe");
    std::fs::write(&exe, b"").unwrap();
    make_lnk(&menu.join("Alpha.lnk"), &exe.display().to_string(), "", "");
    make_lnk(&menu.join("Beta.lnk"), &exe.display().to_string(), "", "");
    let s = SourceId::StartMenuUser;
    let mut b = CatalogBuilder::new();
    b.apply(s, scan_folder(s, &menu, true));
    assert_eq!(names(&b.build()), ["Alpha", "Beta"]);
    let locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(menu.join("Beta.lnk")).unwrap();
    let outcome = scan_folder(s, &menu, true);
    assert!(matches!(&outcome, ScanOutcome::Partial { unreadable, .. } if unreadable.len() == 1 && unreadable[0].ends_with("Beta.lnk")), "{outcome:?}");
    b.apply(s, outcome);
    assert_eq!(names(&b.build()), ["Alpha", "Beta"]);
    assert_eq!(b.health(s), SourceHealth::Stale);
    drop(locked);
    b.apply(s, scan_folder(s, &menu, true));
    assert_eq!(b.health(s), SourceHealth::Fresh);
}

/// Finding 7: a known folder whose lookup fails is a failed source, kept and tried again, never a source
/// turned off.
#[test]
fn a_failed_known_folder_lookup_is_a_failed_source() {
    let nowhere = GUID::from_u128(0x0f1e2d3c_4b5a_6978_8796_a5b4c3d2e1f0);
    let dirs = SourceDirs { start_menu_user: Folder::Known(nowhere), ..SourceDirs::none() };
    assert!(dirs.enabled(SourceId::StartMenuUser), "a known folder is a source that is on");
    let scanner = SystemScanner(dirs);
    let done = scanner.scan(SourceId::StartMenuUser, true);
    assert_eq!(done.outcome, ScanOutcome::Failed);
    let (_ix, rx) = indexer::spawn_with(Arc::new(scanner), fast_timing(), 0, 0);
    let c = wait_catalog(&rx, Duration::from_secs(3), "the failed source", |c| c.health.get(&SourceId::StartMenuUser) == Some(&SourceHealth::Stale));
    assert!(c.all_scanned());
}

/// Finding 7: building the system's source list looks nothing up (it runs before the hotkey is registered).
#[test]
fn the_system_sources_are_looked_up_by_the_scans() {
    let dirs = SourceDirs::system();
    for s in [SourceId::StartMenuUser, SourceId::StartMenuCommon, SourceId::DesktopUser, SourceId::DesktopCommon] {
        assert!(matches!(dirs.folder(s), Folder::Known(_)), "{s:?}");
    }
}

// ------------------------------------------------------------------------------------------- indexer

/// Finding 2: a scan that hangs times out, its last items stay, and no second worker starts for the source
/// until the first returns.
#[test]
fn a_hung_scan_is_not_started_again_until_it_returns() {
    let fake = Arc::new(Fake::new());
    *fake.items.lock().unwrap() = vec![item("Kept")];
    let (_ix, rx) = indexer::spawn_with(fake.clone(), fast_timing(), 0, 0);
    wait_catalog(&rx, Duration::from_secs(3), "first scan", |c| names(c) == ["Kept"]);
    let (release, hold) = channel::<()>();
    *fake.hold.lock().unwrap() = Some(hold);
    let before = fake.scans.load(Ordering::SeqCst);
    // A summon long after the last scan asks for a rescan; it hangs.
    std::thread::sleep(Duration::from_millis(600));
    _ix.send(ToIndexer::Summoned { user_items: Vec::new() });
    let c = wait_catalog(&rx, Duration::from_secs(3), "timed out", |c| c.health.get(&SourceId::PackagedApps) == Some(&SourceHealth::Stale));
    assert_eq!(names(&c), ["Kept"], "the last good items stay");
    // Retries are due every 50 ms, summons keep asking, and while shown the rescan time keeps passing; still
    // one worker.
    _ix.send(ToIndexer::Shown(true));
    for _ in 0..10 {
        _ix.send(ToIndexer::Summoned { user_items: Vec::new() });
        std::thread::sleep(Duration::from_millis(60));
    }
    assert_eq!(fake.scans.load(Ordering::SeqCst), before + 1, "no second worker while the first hangs");
    assert_eq!(fake.most_at_once.load(Ordering::SeqCst), 1);
    *fake.items.lock().unwrap() = vec![item("Kept"), item("After")];
    release.send(()).unwrap();
    wait_catalog(&rx, Duration::from_secs(3), "scans resume", |c| names(c).contains(&"After".to_string()));
}

/// A panic while building the catalog is contained at that build: nothing is sent, so the last good catalog
/// stays in place, and the indexer thread goes on: the next scan still publishes.
#[test]
fn a_build_that_panics_keeps_the_last_good_catalog_and_the_next_scan_publishes() {
    let fake = Arc::new(Fake::new());
    *fake.items.lock().unwrap() = vec![item("Kept")];
    let (ix, rx) = indexer::spawn_with(fake.clone(), fast_timing(), 0, 0);
    wait_catalog(&rx, Duration::from_secs(3), "first scan", |c| names(c) == ["Kept"]);
    // While shown, the source is rescanned every 500 ms; each of these builds panics.
    *fake.items.lock().unwrap() = vec![item("Kept"), item("Poison")];
    let before = fake.scans.load(Ordering::SeqCst);
    ix.send(ToIndexer::Shown(true));
    let end = Instant::now() + Duration::from_millis(1600);
    while Instant::now() < end {
        if let Ok(FromIndexer::Catalog(c)) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            assert_eq!(names(&c), ["Kept"], "while every build panics, only the last good catalog is ever sent");
        }
    }
    assert!(fake.scans.load(Ordering::SeqCst) >= before + 2, "the source was scanned again after a build panicked");
    *fake.items.lock().unwrap() = vec![item("Kept"), item("After")];
    wait_catalog(&rx, Duration::from_secs(3), "the next scan publishes", |c| names(c) == ["After", "Kept"]);
}

/// A rescan that finds the source as it was sends no catalog: every catalog sent makes the window rebuild its
/// search set and prune its icons on the UI thread, and while shown an unwatched source is rescanned every few
/// seconds. A change is still sent.
#[test]
fn a_rescan_that_finds_nothing_changed_sends_no_catalog() {
    let fake = Arc::new(Fake::new());
    *fake.items.lock().unwrap() = vec![item("Same")];
    let (ix, rx) = indexer::spawn_with(fake.clone(), fast_timing(), 0, 0);
    wait_catalog(&rx, Duration::from_secs(3), "first scan", |c| c.all_scanned() && names(c) == ["Same"]);
    while rx.try_recv().is_ok() {}
    let before = fake.scans.load(Ordering::SeqCst);
    ix.send(ToIndexer::Shown(true));
    let end = Instant::now() + Duration::from_millis(1600);
    let mut sent = 0;
    while Instant::now() < end {
        if let Ok(FromIndexer::Catalog(_)) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            sent += 1;
        }
    }
    assert!(fake.scans.load(Ordering::SeqCst) >= before + 2, "the source was rescanned while shown");
    assert_eq!(sent, 0, "rescans that found nothing changed sent catalogs");
    *fake.items.lock().unwrap() = vec![item("Same"), item("New")];
    wait_catalog(&rx, Duration::from_secs(3), "a change is sent", |c| names(c) == ["New", "Same"]);
}

/// Finding 3: an existence check that never returns does not hold up refreshes.
#[test]
fn a_slow_existence_check_does_not_hold_up_refresh() {
    let fake = Arc::new(Fake::new());
    let (release, gate) = channel::<()>();
    *fake.slow_gate.lock().unwrap() = Some(gate);
    let (ix, rx) = indexer::spawn_with(fake.clone(), fast_timing(), 0, 0);
    wait_catalog(&rx, Duration::from_secs(3), "first scan", |c| c.all_scanned());
    ix.send(ToIndexer::Shown(true));
    ix.send(ToIndexer::Summoned { user_items: vec![(EntryKey::for_user_item(&fake.slow_path), fake.slow_path.clone())] });
    std::thread::sleep(Duration::from_millis(100));
    *fake.items.lock().unwrap() = vec![item("New")];
    let t0 = Instant::now();
    wait_catalog(&rx, Duration::from_secs(3), "refresh while the check hangs", |c| names(c) == ["New"]);
    assert!(t0.elapsed() <= fast_timing().bound, "within the bound: {:?}", t0.elapsed());
    release.send(()).unwrap();
}

/// Finding 6: while shown, a source with no reliable signal is scanned again within the bound.
#[test]
fn an_unwatched_source_is_kept_within_the_bound_while_shown() {
    let fake = Arc::new(Fake::new());
    let timing = fast_timing();
    let (ix, rx) = indexer::spawn_with(fake.clone(), timing, 0, 0);
    wait_catalog(&rx, Duration::from_secs(3), "first scan", |c| c.all_scanned());
    ix.send(ToIndexer::Shown(true));
    for round in 0..5 {
        std::thread::sleep(Duration::from_millis(137 * round));
        let name = format!("App{round}");
        *fake.items.lock().unwrap() = vec![item(&name)];
        let t0 = Instant::now();
        wait_catalog(&rx, timing.bound * 2, &name, |c| names(c) == [name.clone()]);
        assert!(t0.elapsed() <= timing.bound, "{name} after {:?}", t0.elapsed());
    }
    // Hidden: no timed rescans.
    ix.send(ToIndexer::Shown(false));
    std::thread::sleep(Duration::from_millis(200));
    let n = fake.scans.load(Ordering::SeqCst);
    std::thread::sleep(timing.shown_rescan * 3);
    assert_eq!(fake.scans.load(Ordering::SeqCst), n, "no scans while hidden and healthy");
}

/// Finding 6: a burst of changes in a watched folder cannot postpone its scan past the cap.
#[test]
fn a_burst_of_changes_cannot_postpone_the_scan() {
    let _com = Apartment::enter();
    let t = Temp::new("burst");
    let menu = t.dir("menu");
    let exe = t.dir("Apps").join("app.exe");
    std::fs::write(&exe, b"").unwrap();
    let dirs = SourceDirs { start_menu_user: Folder::Path(menu.clone()), ..SourceDirs::none() };
    let timing = Timing::default();
    let (_ix, rx) = indexer::spawn_with(Arc::new(SystemScanner(dirs)), timing, 0, 0);
    wait_catalog(&rx, Duration::from_secs(5), "first scan", |c| c.all_scanned());
    std::thread::sleep(Duration::from_millis(300));
    let t0 = Instant::now();
    make_lnk(&menu.join("NewApp.lnk"), &exe.display().to_string(), "", "");
    // Keep the folder busy for longer than the cap, more often than the quiet period.
    let busy = menu.join("busy.txt");
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = stop.clone();
    let writer = std::thread::spawn(move || {
        let mut i = 0u32;
        while !s2.load(Ordering::SeqCst) {
            let _ = std::fs::write(&busy, i.to_string());
            i += 1;
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    let seen = std::panic::catch_unwind(|| wait_catalog(&rx, timing.bound, "NewApp during the burst", |c| names(c).contains(&"NewApp".to_string())));
    stop.store(true, Ordering::SeqCst);
    writer.join().unwrap();
    assert!(seen.is_ok(), "the new shortcut was not published during the burst");
    let took = t0.elapsed();
    println!("burst: seen after {took:?}");
    assert!(took <= timing.quiet_cap + Duration::from_secs(2), "{took:?}");
}

/// Finding 20: dropping the indexer stops its thread, which lets go of everything it held.
#[test]
fn dropping_the_indexer_stops_its_thread() {
    let fake = Arc::new(Fake::new());
    let (ix, rx) = indexer::spawn_with(fake.clone(), fast_timing(), 0, 0);
    wait_catalog(&rx, Duration::from_secs(3), "first scan", |c| c.all_scanned());
    assert!(Arc::strong_count(&fake) >= 2);
    let t0 = Instant::now();
    drop(ix);
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert_eq!(Arc::strong_count(&fake), 1, "the indexer thread has ended and dropped its scanner");
}

// ------------------------------------------------------------------------------------------- storage

fn wait_until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

/// Findings 9 and 15: a failed write is kept and tried again, and only the newest snapshot is written.
#[test]
fn a_failed_save_is_tried_again_with_the_newest_data() {
    let t = Temp::new("retry");
    let store = Store::open(&t.0).unwrap();
    // A folder where the temporary file goes makes every write fail.
    let blocker = t.0.join(format!("{USER_DATA_FILE}.tmp"));
    std::fs::create_dir_all(&blocker).unwrap();
    let mut u = UserData::default();
    for i in 0..300u32 {
        u.recents = vec![EntryKey::new(format!("K{i}"))];
        store.save_user_data(&u);
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(!t.0.join(USER_DATA_FILE).exists(), "nothing written while writes fail");
    std::fs::remove_dir(&blocker).unwrap();
    assert!(wait_until(Duration::from_secs(5), || t.0.join(USER_DATA_FILE).exists()), "the write was tried again");
    drop(store);
    let back = Store::open(&t.0).unwrap().load_user_data();
    assert_eq!(back.recents, vec![EntryKey::new("K299")], "the newest snapshot");
}

/// Finding 9: a stored file that exists but cannot be read at start is never replaced; the first save sets it
/// aside under another name.
#[test]
fn a_stored_file_that_cannot_be_read_is_set_aside_before_the_first_save() {
    let t = Temp::new("protect");
    let u = UserData { recents: vec![EntryKey::new("Precious")], ..UserData::default() };
    let original = encode_user_data(&u);
    std::fs::write(t.0.join(USER_DATA_FILE), &original).unwrap();
    let locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(t.0.join(USER_DATA_FILE)).unwrap();
    let store = Store::open(&t.0).unwrap();
    assert_eq!(store.load_user_data(), UserData::default(), "could not be read: defaults");
    drop(locked);
    store.save_user_data(&UserData::default());
    drop(store);
    let aside: Vec<PathBuf> = std::fs::read_dir(&t.0)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("userdata.json.unreadable-"))
        .collect();
    assert_eq!(aside.len(), 1, "set aside once");
    assert_eq!(std::fs::read_to_string(&aside[0]).unwrap(), original, "the unreadable data is kept as it was");
    assert!(t.0.join(USER_DATA_FILE).exists());
}

/// Finding 10: the log starts afresh while running once it passes its limit; the full one is kept.
#[test]
fn the_log_rotates_while_running() {
    let t = Temp::new("log");
    let path = t.0.join("launcher.log");
    let mut log = LogFile::open(&path, 10_000);
    let lines: Vec<String> = (0..2000).map(|i| format!("line {i:05} of the log")).collect();
    for chunk in lines.chunks(50) {
        log.write_lines(chunk);
    }
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size <= 10_000 + 64, "the live log stays near its limit: {size}");
    let kept = t.0.join("launcher.log.1");
    assert!(kept.exists(), "the full log is kept");
    let last = std::fs::read_to_string(&path).unwrap();
    assert!(last.trim_end().ends_with("line 01999 of the log"));
}

// ------------------------------------------------------------------------------------------- the rest

/// Finding 8: icons of entries that left the catalog are dropped, and failed icons are asked for again.
#[test]
fn the_icon_cache_follows_the_catalog() {
    let k = |s: &str| EntryKey::new(s);
    let mut icons: HashMap<(EntryKey, u32), Option<u8>> = HashMap::new();
    let mut asked: HashSet<(EntryKey, u32)> = HashSet::new();
    for (key, v) in [("kept", Some(1u8)), ("gone", Some(2)), ("failed", None)] {
        icons.insert((k(key), 48), v);
        asked.insert((k(key), 48));
    }
    asked.insert((k("in-flight"), 48));
    asked.insert((k("gone-in-flight"), 48));
    let current: HashSet<EntryKey> = ["kept", "failed", "in-flight"].iter().map(|s| k(s)).collect();
    prune_icons(&mut icons, &mut asked, |key| current.contains(key));
    assert_eq!(icons.keys().map(|(key, _)| key.as_str().to_string()).collect::<Vec<_>>(), ["kept"]);
    let mut left: Vec<String> = asked.iter().map(|(key, _)| key.as_str().to_string()).collect();
    left.sort();
    assert_eq!(left, ["in-flight", "kept"], "the failed icon will be asked for again");
}

/// After a catalog replacement the icon cache is pruned on the UI thread. With 2,000 user items, each holding
/// an icon, deciding which icons stay makes each user item's key once, not once per cached icon (that took
/// hundreds of milliseconds in the release build and held up typing).
#[test]
fn pruning_the_icons_of_many_user_items_makes_each_key_once() {
    let mut user = UserData::default();
    for n in ft_launcher_core::bench::bench_names(2000) {
        user.add_user_item(&format!("C:/Users/someone/AppData/Local/Temp/bench/{n}"), false);
    }
    let mut icons: HashMap<(EntryKey, u32), Option<u8>> = HashMap::new();
    let mut asked: HashSet<(EntryKey, u32)> = HashSet::new();
    for u in &user.user_items {
        icons.insert((EntryKey::for_user_item(&u.path), 48), Some(1));
        asked.insert((EntryKey::for_user_item(&u.path), 48));
    }
    let gone = user.user_items.pop().unwrap();
    let catalog = CatalogBuilder::new().build();
    let t = Instant::now();
    prune_icons(&mut icons, &mut asked, icon_keep(&catalog, &user.user_items));
    let took = t.elapsed();
    assert_eq!(icons.len(), 1999, "every remaining user item keeps its icon");
    assert!(!icons.contains_key(&(EntryKey::for_user_item(&gone.path), 48)), "the removed item's icon is dropped");
    assert!(took < Duration::from_millis(250), "pruning 2,000 icons took {took:?}");
}

/// Finding 12: every spelling of one data folder gives one single-instance name.
#[test]
fn every_spelling_of_a_data_folder_gives_one_instance() {
    let t = Temp::new("spelling");
    let data = t.dir("Data");
    let plain = data.display().to_string();
    let spellings = [
        plain.to_uppercase(),
        format!("{plain}\\"),
        format!("{}\\.\\Data", t.0.display()),
        format!("{}\\Other\\..\\Data", t.0.display()),
        plain.replace('\\', "/"),
    ];
    std::fs::create_dir_all(t.0.join("Other")).unwrap();
    let title = window_title(&data);
    for s in spellings {
        assert_eq!(window_title(Path::new(&s)), title, "{s}");
    }
    assert_ne!(window_title(&t.dir("Elsewhere")), title);
}

/// Finding 21: without monitor enumeration, the system's own primary work area stands in; nothing is made up.
#[test]
fn the_monitor_fallback_is_the_systems_primary_work_area() {
    let m = monitors::primary_from_system().expect("the system reports a primary work area");
    let listed = monitors::enumerate();
    let primary = listed.infos.iter().find(|i| i.primary).expect("a primary monitor");
    assert_eq!(m.work, primary.work);
    assert_eq!(m.bounds, primary.bounds);
}

/// Finding 24: a launch outcome whose message cannot be posted still reaches the window thread.
#[test]
fn a_launch_outcome_is_kept_when_its_message_cannot_be_posted() {
    let mailbox = LaunchMailbox::default();
    let invalid_window = 0x7fff_fff0isize;
    assert!(!mailbox.deliver(invalid_window, 0x8004, 7, LaunchOutcome::Started), "the post fails");
    assert_eq!(mailbox.drain(), vec![(7, LaunchOutcome::Started)]);
    assert!(mailbox.drain().is_empty());
}
