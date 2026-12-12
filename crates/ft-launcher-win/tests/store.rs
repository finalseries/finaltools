//! The settings store through its public API, with no window: the five loads, the links, the group watches with
//! their start checks and the cutoff, in `app::run`'s order; saves through the writer thread; and what the startup
//! notice is told. Files live in a temporary folder per test.

use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use ft_actions_core::registry::{Builtin, NAMED};
use ft_actions_core::settings::ActionSettings;
use ft_clip_core::settings::ClipSettings;
use ft_common::summon::Hotkey;
use ft_launcher_core::catalog::EntryKey;
use ft_launcher_core::persist::USER_DATA_FILE;
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;
use ft_launcher_win::live::{Links, SettingsFileWatch};
use ft_launcher_win::storage::{Kept, Report, Start, Store};
use ft_launcher_win::util::{flush_log, open_log};
use ft_prefs_core::groups::{Field, Group, Holder, Refused, Value};
use ft_prefs_core::prefs::{CommandHotkey, CommandHotkeys, CommandTarget, Prefs};

const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_DELETE: u32 = 4;

/// A fresh, empty folder for one test, removed when dropped.
struct Folder(PathBuf);

impl std::ops::Deref for Folder {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn folder(name: &str) -> Folder {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("ft-store-it-{name}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Folder(dir)
}

/// The process's log, in a folder of its own that lasts the whole run: the logger is one per process.
fn log_file() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    // Kept for the whole process: the log thread writes into it until the process ends.
    let dir = DIR.get_or_init(|| {
        let dir = std::mem::ManuallyDrop::new(folder("log"));
        open_log(&dir);
        dir.0.clone()
    });
    dir.join("launcher.log")
}

/// Whether `f` holds within a few seconds.
fn wait_until(mut f: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

fn logged() -> String {
    flush_log(Duration::from_secs(2));
    std::fs::read_to_string(log_file()).unwrap_or_default()
}

/// A value of group `g` for each `n` in 1 to 50, different for different `n`.
fn val(g: Group, n: u16) -> Value {
    match g {
        Group::Launcher => Value::Launcher(Settings { pinned_limit: n, ..Settings::default() }),
        Group::Clipboard => Value::Clipboard(ClipSettings { max_items: u32::from(n), ..ClipSettings::default() }),
        Group::Actions => {
            let disabled = NAMED.iter().enumerate().filter(|(i, _)| n & (1 << i) != 0).filter_map(|(_, r)| Builtin::from_id(r.id)).collect();
            Value::Actions(ActionSettings { disabled, ..ActionSettings::default() })
        }
        Group::Preferences => {
            let hotkey = Hotkey { ctrl: true, alt: true, shift: false, win: false, virtual_key: 0x4C };
            let target = CommandTarget::new(EntryKey::new(format!("item|{n}"))).unwrap();
            Value::Preferences(Prefs { command_hotkeys: CommandHotkeys::new(vec![CommandHotkey { hotkey, target }]).unwrap(), ..Prefs::default() })
        }
    }
}

fn path(dir: &Path, g: Group) -> PathBuf {
    dir.join(g.file())
}

fn put(dir: &Path, g: Group, n: u16) {
    std::fs::write(path(dir, g), val(g, n).encode()).unwrap();
}

fn on_disk(dir: &Path, g: Group) -> Value {
    ft_prefs_core::groups::decode(g, &std::fs::read_to_string(path(dir, g)).unwrap()).unwrap()
}

/// What `start` gives group `g` to run.
fn running(s: &Start, g: Group) -> Value {
    match g {
        Group::Launcher => Value::Launcher(s.settings.clone()),
        Group::Clipboard => Value::Clipboard(s.clip),
        Group::Actions => Value::Actions(s.actions.clone()),
        Group::Preferences => Value::Preferences(s.prefs.clone()),
    }
}

fn link(links: &Links, g: Group) -> Option<Value> {
    match g {
        Group::Launcher => links.settings.take().map(Value::Launcher),
        Group::Clipboard => links.clip.take().map(Value::Clipboard),
        Group::Actions => links.actions.take().map(Value::Actions),
        Group::Preferences => links.prefs.take().map(Value::Preferences),
    }
}

/// Opened exclusively (`share` 0), or for renaming only (`FILE_SHARE_DELETE`): no one else reads it meanwhile.
fn locked(path: &Path, share: u32) -> std::fs::File {
    std::fs::OpenOptions::new().read(true).share_mode(share).open(path).unwrap()
}

/// The five loads, then everything up to the cutoff, in `app::run`'s order.
struct Started {
    store: Store,
    links: Links,
    user: UserData,
    _watches: Vec<SettingsFileWatch>,
}

fn load_all(store: &Store) -> UserData {
    let _ = store.load_settings();
    let user = store.load_user_data();
    let _ = store.load_clip_settings();
    let _ = store.load_action_settings();
    let _ = store.load_prefs();
    user
}

/// After the loads: the links, the four group watches with their start checks, then the cutoff.
fn start_after_load(store: Store, user: UserData) -> (Started, Start) {
    let links = Links::new();
    store.connect(links.clone());
    let checker = store.checker();
    let watches = Group::ALL.iter().filter_map(|g| SettingsFileWatch::start_group(store.dir(), *g, checker.clone())).collect();
    let start = store.cutoff();
    (Started { store, links, user, _watches: watches }, start)
}

fn start_dir(dir: &Path) -> (Started, Start) {
    let store = Store::open(dir).unwrap();
    let user = load_all(&store);
    start_after_load(store, user)
}

fn aside(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".unreadable-"))
        .collect();
    v.sort();
    v
}

/// REQ-408 and K-429 at store level: each group unreadable alone gets its defaults and is named; the others run their
/// files.
#[test]
fn each_group_unreadable_alone() {
    for bad in Group::ALL {
        let dir = folder("alone");
        for g in Group::ALL {
            if g == bad {
                std::fs::write(path(&dir, g), "garbage").unwrap();
            } else {
                put(&dir, g, 7);
            }
        }
        let (_s, start) = start_dir(&dir);
        let kept = aside(&dir);
        assert_eq!(kept.len(), 1, "{bad:?}");
        assert_eq!(std::fs::read_to_string(dir.join(&kept[0])).unwrap(), "garbage");
        assert_eq!(start.report, vec![(Holder::Group(bad), Report::Defaults(kept[0].clone()))]);
        for g in Group::ALL {
            let want = if g == bad { Value::default_for(g) } else { val(g, 7) };
            assert_eq!(running(&start, g), want, "{bad:?} bad, {g:?}");
        }
    }
}

#[test]
fn a_newer_version_resets_and_missing_does_not() {
    let dir = folder("version");
    for g in Group::ALL {
        let text = val(g, 3).compact();
        let newer = text.replacen("\"v\":1", "\"v\":2", 1);
        assert_ne!(newer, text, "{g:?}: the text carries its version");
        std::fs::write(path(&dir, g), newer).unwrap();
    }
    let (_s, start) = start_dir(&dir);
    let kept = aside(&dir);
    assert_eq!(kept.len(), 4);
    let named: Vec<Holder> = start.report.iter().map(|(h, _)| *h).collect();
    assert_eq!(named, Group::ALL.map(Holder::Group).to_vec(), "in ALL order");
    for ((h, r), g) in start.report.iter().zip(Group::ALL) {
        let Report::Defaults(name) = r else { panic!("{h:?}: {r:?}") };
        assert!(name.starts_with(&format!("{}.unreadable-", g.file())), "{name}");
        assert_eq!(running(&start, g), Value::default_for(g));
    }

    let empty = folder("missing");
    let (_s, start) = start_dir(&empty);
    assert!(start.report.is_empty(), "missing files are not named");
}

/// v2 finding 2: a load that could not read the file, then a start check that could: nothing is named, the group
/// starts on the file, and the link holds nothing to apply twice.
#[test]
fn a_start_check_after_a_locked_load_names_nothing() {
    for g in Group::ALL {
        let dir = folder("locked-load");
        put(&dir, g, 9);
        let store = Store::open(&dir).unwrap();
        let held = locked(&path(&dir, g), 0);
        let user = load_all(&store);
        drop(held);
        let (s, start) = start_after_load(store, user);
        assert!(start.report.is_empty(), "{g:?}: {:?}", start.report);
        assert_eq!(running(&start, g), val(g, 9));
        assert_eq!(link(&s.links, g), None);
        assert!(aside(&dir).is_empty());
    }
}

/// v2 finding 2: an edit saved after the load and before the watch starts is what the group starts on.
#[test]
fn an_edit_saved_between_load_and_start_group_is_what_the_group_starts_on() {
    for g in Group::ALL {
        let dir = folder("between");
        put(&dir, g, 3);
        let store = Store::open(&dir).unwrap();
        let user = load_all(&store);
        put(&dir, g, 4);
        let (s, start) = start_after_load(store, user);
        assert_eq!(running(&start, g), val(g, 4), "{g:?}");
        assert!(start.report.is_empty());
        assert_eq!(link(&s.links, g), None, "{g:?}: in the start values, so not on the link");
    }
}

/// v3 findings 1 and 3: the cutoff names what each group starts on.
#[test]
fn the_cutoff_names_what_the_group_starts_on() {
    for g in Group::ALL {
        let dir = folder("cutoff-defaults");
        std::fs::write(path(&dir, g), "{").unwrap();
        let (_s, start) = start_dir(&dir);
        let kept = aside(&dir);
        assert_eq!(running(&start, g), Value::default_for(g));
        assert_eq!(start.report, vec![(Holder::Group(g), Report::Defaults(kept[0].clone()))]);

        let dir = folder("cutoff-recovered");
        std::fs::write(path(&dir, g), "{").unwrap();
        let store = Store::open(&dir).unwrap();
        let user = load_all(&store);
        let kept = aside(&dir);
        put(&dir, g, 5);
        let (s, start) = start_after_load(store, user);
        assert_eq!(running(&start, g), val(g, 5), "{g:?}: the replacement runs");
        let report = vec![(Holder::Group(g), Report::Recovered(kept[0].clone()))];
        assert_eq!(start.report, report);
        // After the cutoff: the value reaches the link, and the report stays what the cutoff read.
        put(&dir, g, 6);
        s.store.checker().check(g).unwrap();
        assert_eq!(link(&s.links, g), Some(val(g, 6)));
        assert_eq!(s.store.cutoff().report, report);
    }
}

/// Finding 1: bytes that are not UTF-8, seen by the start check, are kept at the next save.
#[test]
fn a_non_utf8_file_seen_by_the_start_check_is_kept_at_the_next_save() {
    let dir = folder("non-utf8");
    put(&dir, Group::Launcher, 10);
    let store = Store::open(&dir).unwrap();
    let user = load_all(&store);
    std::fs::write(path(&dir, Group::Launcher), [0xFF, 0xFE]).unwrap();
    let (s, start) = start_after_load(store, user);
    assert_eq!(running(&start, Group::Launcher), val(Group::Launcher, 10), "the load's value stays");
    s.store.save_settings(&Settings { pinned_limit: 12, ..Settings::default() });
    assert!(s.store.flush(Duration::from_secs(5)));
    let kept = aside(&dir);
    assert_eq!(std::fs::read(dir.join(&kept[0])).unwrap(), vec![0xFF, 0xFE]);
    assert_eq!(
        s.store.take_kept(),
        vec![Kept { holder: Holder::Group(Group::Launcher), name: kept[0].clone(), unread: false, saved: true }]
    );
    assert_eq!(on_disk(&dir, Group::Launcher), val(Group::Launcher, 12));
}

#[test]
fn a_hand_edit_reaches_the_link() {
    for g in Group::ALL {
        let dir = folder("hand-edit");
        put(&dir, g, 1);
        let store = Store::open(&dir).unwrap();
        load_all(&store);
        let links = Links::new();
        store.connect(links.clone());
        put(&dir, g, 2);
        store.checker().check(g).unwrap();
        assert_eq!(link(&links, g), Some(val(g, 2)), "{g:?}");
        store.checker().check(g).unwrap();
        assert_eq!(link(&links, g), None, "{g:?}: once");
    }
}

#[test]
fn saves_round_trip() {
    let dir = folder("round-trip");
    let store = Store::open(&dir).unwrap();
    for g in Group::ALL {
        store.save(val(g, 8)).unwrap();
    }
    store.save_user_data(&UserData::default());
    assert!(store.flush(Duration::from_secs(5)));
    drop(store);
    let store = Store::open(&dir).unwrap();
    assert_eq!(Value::Launcher(store.load_settings()), val(Group::Launcher, 8));
    assert_eq!(Value::Clipboard(store.load_clip_settings()), val(Group::Clipboard, 8));
    assert_eq!(Value::Actions(store.load_action_settings()), val(Group::Actions, 8));
    assert_eq!(Value::Preferences(store.load_prefs()), val(Group::Preferences, 8));
    assert_eq!(store.load_user_data(), UserData::default());
    assert!(store.cutoff().report.is_empty());
}

/// Finding 10: the save boundary refuses what the decoder refuses, and says so in the log.
#[test]
fn a_refused_save_is_logged_and_not_written() {
    let _ = log_file();
    let dir = folder("refused");
    put(&dir, Group::Launcher, 10);
    let store = Store::open(&dir).unwrap();
    store.load_settings();
    let bad = Settings { pinned_limit: 51, ..Settings::default() };
    store.save_settings(&bad);
    assert!(store.flush(Duration::from_secs(5)));
    assert_eq!(on_disk(&dir, Group::Launcher), val(Group::Launcher, 10), "unchanged");
    assert_eq!(store.save(Value::Launcher(bad)), Err(Refused::Invalid(Field::PinnedLimit)));
    assert!(
        logged().contains("settings.json not saved (Invalid(PinnedLimit)); the value is outside what the file may hold"),
        "the log names the refusal"
    );
}

/// Finding 7 on the real writer thread: the file the store last saw unusable became valid; the save that meets it
/// is dropped, at whatever moment the writer takes it, and a flush after the store is gone succeeds.
#[test]
fn a_stop_that_finds_the_file_won_leaves_a_clean_flush() {
    let dir = folder("stop-won");
    put(&dir, Group::Launcher, 10);
    let store = Store::open(&dir).unwrap();
    store.load_settings();
    std::fs::write(path(&dir, Group::Launcher), "{").unwrap();
    assert!(store.checker().check(Group::Launcher).is_err());
    put(&dir, Group::Launcher, 22);
    store.save_settings(&Settings { pinned_limit: 13, ..Settings::default() });
    let flusher = store.flusher();
    drop(store);
    assert!(flusher.flush(Duration::from_secs(2)));
    assert_eq!(on_disk(&dir, Group::Launcher), val(Group::Launcher, 22));
    assert!(aside(&dir).is_empty());
}

#[test]
fn userdata_unreadable_at_start_is_named_and_announced() {
    let dir = folder("userdata-garbage");
    std::fs::write(dir.join(USER_DATA_FILE), "garbage").unwrap();
    let (s, start) = start_dir(&dir);
    let kept = aside(&dir);
    assert_eq!(start.report, vec![(Holder::UserData, Report::Defaults(kept[0].clone()))]);
    assert_eq!(s.user, UserData::default());

    let dir = folder("userdata-locked");
    let original = ft_launcher_core::persist::encode_user_data(&UserData::default());
    std::fs::write(dir.join(USER_DATA_FILE), &original).unwrap();
    let held = locked(&dir.join(USER_DATA_FILE), FILE_SHARE_DELETE);
    let (s, start) = start_dir(&dir);
    drop(held);
    assert_eq!(start.report, vec![(Holder::UserData, Report::Defaults(USER_DATA_FILE.to_string()))]);
    s.store.save_user_data(&UserData::default());
    assert!(s.store.flush(Duration::from_secs(5)));
    let kept = aside(&dir);
    assert_eq!(s.store.take_kept(), vec![Kept { holder: Holder::UserData, name: kept[0].clone(), unread: true, saved: true }]);
    assert_eq!(std::fs::read_to_string(dir.join(&kept[0])).unwrap(), original);
}

/// Codex 4 at store level: a preferences.json whose `data` is an array is unreadable, so it is kept, named, and the
/// group runs its defaults.
#[test]
fn a_preferences_json_without_named_fields_is_reset_and_named() {
    let dir = folder("prefs-array");
    std::fs::write(path(&dir, Group::Preferences), r#"{"v":1,"data":[false,"dark"]}"#).unwrap();
    let (_s, start) = start_dir(&dir);
    let kept = aside(&dir);
    assert_eq!(kept.len(), 1);
    assert_eq!(start.report, vec![(Holder::Group(Group::Preferences), Report::Defaults(kept[0].clone()))]);
    assert_eq!(running(&start, Group::Preferences), Value::default_for(Group::Preferences));
}

/// Codex 2, stated as a limit. A file the writer could not rename while the program ran, renamed by the batch at
/// stop, is named in the log with the name it is kept under, and nowhere else: no window is left to show the kept
/// notice, and the next start reports nothing. Nothing in PR 1 carries it to the next start.
#[test]
fn limit_a_file_renamed_on_the_way_out_is_named_in_the_log_only() {
    let _ = log_file();
    let dir = folder("way-out");
    let file = path(&dir, Group::Launcher);
    put(&dir, Group::Launcher, 10);
    let store = Store::open(&dir).unwrap();
    store.load_settings();
    std::fs::write(&file, "bad").unwrap();
    // Held open for reading only: the store can read it, but not rename it.
    let held = locked(&file, FILE_SHARE_READ);
    assert!(store.checker().check(Group::Launcher).is_err());
    store.save_settings(&Settings { pinned_limit: 7, ..Settings::default() });
    let waits = format!("{} could not be set aside; the save waits", file.display());
    assert!(wait_until(|| logged().contains(&waits)), "the writer met the held file");
    assert!(store.take_kept().is_empty(), "the window thread's last drain finds nothing kept");
    drop(held);
    // The window is gone; dropping the store stops the writer, whose batch at stop renames the file and writes.
    drop(store);
    let kept = aside(&dir);
    assert_eq!(kept.len(), 1, "renamed on the way out");
    assert_eq!(std::fs::read_to_string(dir.join(&kept[0])).unwrap(), "bad");
    let named = format!("kept as {} before the save", dir.join(&kept[0]).display());
    assert!(wait_until(|| logged().contains(&named)), "the log names the kept file");
    let (_s, start) = start_dir(&dir);
    assert!(start.report.is_empty(), "the limit: the next start does not name it: {:?}", start.report);
    assert_eq!(running(&start, Group::Launcher), val(Group::Launcher, 7), "the save itself was written");
}

/// The owner's gap 3: one store holds the four groups and `userdata.json` at once. Saves for all five from five
/// threads, the four real watches and a thread checking every group meanwhile: every last save is on disk, and no
/// write of the store's own comes back on a link. Then a hand edit of every group reaches its own link only.
#[test]
fn four_groups_and_userdata_in_one_store() {
    let dir = folder("one-store");
    for g in Group::ALL {
        put(&dir, g, 1);
    }
    let (s, start) = start_dir(&dir);
    for g in Group::ALL {
        assert_eq!(running(&start, g), val(g, 1));
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    std::thread::scope(|scope| {
        let checker = s.store.checker();
        let stop2 = stop.clone();
        let watcher = scope.spawn(move || {
            let mut checks = 0u32;
            while !stop2.load(Ordering::SeqCst) {
                for g in Group::ALL {
                    let _ = checker.check(g);
                    checks += 1;
                }
            }
            checks
        });
        let savers: Vec<_> = Group::ALL
            .map(|g| {
                let store = &s.store;
                scope.spawn(move || {
                    for n in 2..=40 {
                        store.save(val(g, n)).unwrap();
                        std::thread::sleep(Duration::from_micros(300));
                    }
                })
            })
            .into_iter()
            .chain(std::iter::once(scope.spawn(|| {
                for _ in 0..40 {
                    s.store.save_user_data(&s.user);
                    std::thread::sleep(Duration::from_micros(300));
                }
            })))
            .collect();
        for t in savers {
            t.join().unwrap();
        }
        assert!(s.store.flush(Duration::from_secs(5)));
        stop.store(true, Ordering::SeqCst);
        let checks = watcher.join().unwrap();
        println!("{checks} checks alongside the saves");
    });
    for g in Group::ALL {
        assert_eq!(on_disk(&dir, g), val(g, 40), "{g:?}");
        s.store.checker().check(g).unwrap();
        assert_eq!(link(&s.links, g), None, "{g:?}: no own write came back");
    }
    assert!(dir.join(USER_DATA_FILE).exists());
    for (i, g) in Group::ALL.into_iter().enumerate() {
        put(&dir, g, 41 + i as u16);
    }
    for g in Group::ALL {
        s.store.checker().check(g).unwrap();
    }
    for (i, g) in Group::ALL.into_iter().enumerate() {
        assert_eq!(link(&s.links, g), Some(val(g, 41 + i as u16)), "{g:?}: its own value on its own link");
    }
    assert!(s.store.flush(Duration::from_secs(2)), "accepting queued nothing");
    assert!(aside(&dir).is_empty());
    assert!(s.store.take_kept().is_empty());
}
