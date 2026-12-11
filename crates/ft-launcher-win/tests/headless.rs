//! Windows tests without a window: real folder scans over temporary trees with shortcut files made at test time,
//! the packaged apps of this machine (read only), storage, launch failures, and the indexer's refresh. Nothing
//! here touches the operator's Start menu, desktop or settings.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use ft_launcher_core::catalog::{CatalogBuilder, CatalogSnapshot, LaunchTarget, ScanOutcome, SourceHealth, SourceId, SOURCES};
use ft_launcher_core::persist::{SETTINGS_FILE, USER_DATA_FILE};
use ft_launcher_core::session::{LaunchOutcome, LaunchRequest};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;
use ft_launcher_win::icons;
use ft_launcher_win::indexer::{self, FromIndexer, ToIndexer, REFRESH_BOUND};
use ft_launcher_win::launch::launch;
use ft_launcher_win::sources::{self, scan, scan_folder, scan_packaged, Folder, SourceDirs};
use ft_launcher_win::storage::Store;
use ft_launcher_win::util::Apartment;
use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("ft-headless-{name}-{}-{n}", std::process::id()));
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

fn make_url(file: &Path, url: &str) {
    std::fs::write(file, format!("[InternetShortcut]\r\nURL={url}\r\n")).unwrap();
}

fn names(snapshot: &CatalogSnapshot) -> Vec<String> {
    let mut v: Vec<String> = snapshot.entries.iter().map(|e| e.name.display.to_string()).collect();
    v.sort();
    v
}

/// The SRC layout on real folders: a user menu, a common menu and a desktop under a temporary root. Targets
/// are created where a vector needs one to exist; the rest are names only, as the vectors give them.
#[test]
fn src_vectors_on_real_shortcut_files() {
    let _com = Apartment::enter();
    let t = Temp::new("src");
    let user = t.dir("menu-user");
    let common = t.dir("menu-common");
    let desk = t.dir("desktop");
    let apps = t.dir("Apps");
    for sub in ["Weixin", "Npp", "Foo", "Bar1", "Baz", "Cleaner"] {
        t.dir(&format!("Apps/{sub}"));
    }
    let target = |rel: &str| apps.join(rel).display().to_string();
    make_lnk(&user.join("微信.lnk"), &target("Weixin\\Weixin.exe"), "", "");
    make_lnk(&t.dir("menu-user/工具").join("Notepad++.lnk"), &target("Npp\\notepad++.exe"), "", "");
    make_lnk(&t.dir("menu-user/微信").join("卸载微信.lnk"), &target("Weixin\\uninst.exe"), "", "");
    make_lnk(&t.dir("menu-common/Foo").join("Uninstall Foo.lnk"), &target("Foo\\unins000.exe"), "", "");
    make_lnk(&common.join("Foo").join("Foo 帮助文档.lnk"), &target("Foo\\help.chm"), "", "");
    make_url(&common.join("Foo").join("Foo 官方网站.url"), "https://example.com/");
    make_url(&desk.join("某游戏.url"), "ms-calculator:");
    make_url(&desk.join("新闻站.url"), "http://example.com/news");
    make_lnk(&user.join("Foo.lnk"), &target("Foo\\foo.exe"), "", "");
    make_lnk(&common.join("Foo.lnk"), &target("Foo\\foo.exe"), "", "");
    make_lnk(&user.join("Foo（安全模式）.lnk"), &target("Foo\\foo.exe"), "", "");
    make_lnk(&user.join("Bar.lnk"), &target("Bar1\\bar.exe"), "", "");
    let bar2 = t.dir("D/Bar2");
    make_lnk(&desk.join("Bar.lnk"), &bar2.join("bar.exe").display().to_string(), "", "");
    make_lnk(&user.join("Baz.lnk"), &target("Baz\\baz.exe"), "", "");
    make_lnk(&desk.join("Baz.lnk"), &target("Baz\\baz.exe").replace('\\', "/").to_uppercase(), "", "");
    make_lnk(&user.join("卸载管家.lnk"), &target("Cleaner\\cleaner.exe"), "", "");

    let dirs = SourceDirs {
        start_menu_user: Folder::Path(user),
        start_menu_common: Folder::Path(common),
        desktop_user: Folder::Path(desk),
        desktop_common: Folder::Off,
        packaged: false,
    };
    let mut b = CatalogBuilder::new();
    for s in SOURCES {
        b.apply(s, scan(s, &dirs));
    }
    let snap = b.build();
    let all = names(&snap);
    let count = |n: &str| all.iter().filter(|x| *x == n).count();
    assert_eq!(count("微信"), 1, "SRC-01: {all:?}");
    assert_eq!(count("Notepad++"), 1, "SRC-02");
    assert_eq!(count("卸载微信"), 0, "SRC-03");
    assert_eq!(count("Uninstall Foo"), 0, "SRC-04");
    assert_eq!(count("Foo 帮助文档"), 0, "SRC-05");
    assert_eq!(count("Foo 官方网站"), 0, "SRC-06");
    assert_eq!(count("某游戏"), 1, "SRC-07");
    assert_eq!(count("新闻站"), 0, "SRC-08");
    assert_eq!(count("Foo"), 1, "SRC-09");
    assert_eq!(count("Foo（安全模式）"), 1, "SRC-10");
    assert_eq!(count("Bar"), 2, "SRC-11");
    let bars: Vec<_> = snap.entries.iter().filter(|e| &*e.name.display == "Bar").collect();
    assert!(bars.iter().all(|e| e.detail.is_some()) && bars[0].detail != bars[1].detail, "SRC-11 details");
    assert_eq!(count("Baz"), 1, "SRC-12");
    assert_eq!(count("卸载管家"), 1, "SRC-14");
}

/// SRC-13 on this machine's applications folder (read only): Calculator is listed under the name the shell
/// shows and has an icon.
#[test]
fn src13_packaged_calculator_has_name_and_icon() {
    let _com = Apartment::enter();
    let ScanOutcome::Ok(items) = scan_packaged() else { panic!("the applications folder could not be read") };
    let calc = items
        .iter()
        .find(|i| matches!(&i.target, ft_launcher_core::catalog::RawTarget::Packaged { app_id } if app_id == "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"))
        .expect("Calculator is installed on the test machine");
    let shown = sources::display_name(&sources::app_parsing_name("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")).unwrap();
    assert_eq!(calc.display_name, shown);
    let mut b = CatalogBuilder::new();
    b.apply(SourceId::PackagedApps, ScanOutcome::Ok(vec![calc.clone()]));
    let entry = b.build().entries[0].clone();
    assert!(entry.location.is_none(), "O-09: a packaged app has no file to point at");
    let (tx, rx) = icons::spawn(0, 0);
    tx.send(icons::IconRequest { key: entry.key.clone(), source: icons::source_of(&entry), px: 48 }).unwrap();
    let ready = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let pixels = ready.pixels.expect("an icon");
    assert_eq!(pixels.len(), 48 * 48 * 4);
    assert!(pixels.chunks(4).any(|p| p[3] != 0), "the icon has visible pixels");
}

/// REQ-25: an item the shell has no icon for comes back as `None`, which is drawn as the placeholder.
#[test]
fn a_missing_file_has_no_icon_and_gets_the_placeholder() {
    let t = Temp::new("icon");
    let (tx, rx) = icons::spawn(0, 0);
    let key = ft_launcher_core::catalog::EntryKey::new("x");
    tx.send(icons::IconRequest { key, source: t.0.join("gone.exe").display().to_string(), px: 32 }).unwrap();
    assert!(rx.recv_timeout(Duration::from_secs(10)).unwrap().pixels.is_none());
}

/// REQ-27: a folder that cannot be read fails as a whole, so the last good items stay.
#[test]
fn an_unreadable_folder_fails_the_scan() {
    let t = Temp::new("missing");
    assert_eq!(scan_folder(SourceId::StartMenuUser, &t.0.join("not-there"), true), ScanOutcome::Failed);
}

/// REQ-73 data: the shortcut's own arguments and start directory are read, and the shortcut file is what the
/// shell is handed.
#[test]
fn a_shortcut_keeps_its_arguments_and_start_directory() {
    let _com = Apartment::enter();
    let t = Temp::new("args");
    let work = t.dir("Work");
    let exe = t.dir("Tool").join("tool.exe");
    std::fs::write(&exe, b"").unwrap();
    let lnk = t.0.join("Tool.lnk");
    make_lnk(&lnk, &exe.display().to_string(), "--safe", &work.display().to_string());
    let link = sources::read_link(&lnk.display().to_string()).unwrap();
    assert_eq!(link.arguments, "--safe");
    assert_eq!(Path::new(&link.working_dir), work);
    let item = sources::read_item(SourceId::StartMenuUser, &lnk).unwrap();
    let mut b = CatalogBuilder::new();
    b.apply(SourceId::StartMenuUser, ScanOutcome::Ok(vec![item]));
    let e = b.build().entries[0].clone();
    assert_eq!(e.launch, LaunchTarget::ShellFile { file: lnk.display().to_string(), working_dir: None });
}

/// REQ-74 and O-05: a target that is gone fails without asking the shell; so does a shortcut whose target is
/// gone, and "open location" of a file that is gone.
#[test]
fn launching_what_is_gone_fails() {
    let _com = Apartment::enter();
    let t = Temp::new("gone");
    let gone = t.0.join("gone.exe").display().to_string();
    let open = |file: String| launch(&LaunchRequest::Open(LaunchTarget::ShellFile { file, working_dir: None }));
    assert_eq!(open(gone.clone()), LaunchOutcome::Failed);
    let lnk = t.0.join("Gone.lnk");
    make_lnk(&lnk, &gone, "", "");
    assert_eq!(open(lnk.display().to_string()), LaunchOutcome::Failed);
    assert_eq!(launch(&LaunchRequest::OpenLocation { path: gone }), LaunchOutcome::Failed);
    let bad_app = LaunchRequest::Open(LaunchTarget::Packaged { app_id: "FinalTools.NoSuchPackage_0000000000000!App".into() });
    assert_eq!(launch(&bad_app), LaunchOutcome::Failed);
}

/// A stored file that does not parse is set aside under another name, never deleted, and the program starts
/// from defaults; the next save writes a good file.
#[test]
fn an_unreadable_store_is_set_aside_and_defaults_apply() {
    let t = Temp::new("store");
    std::fs::write(t.0.join(SETTINGS_FILE), "{ not json").unwrap();
    std::fs::write(t.0.join(USER_DATA_FILE), [0xFFu8, 0xFE, 0x00]).unwrap();
    {
        let store = Store::open(&t.0).unwrap();
        assert_eq!(store.load_settings(), Settings::default());
        assert_eq!(store.load_user_data(), UserData::default());
        let kept: Vec<String> = std::fs::read_dir(&t.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert!(kept.iter().any(|n| n.starts_with("settings.json.unreadable-")), "{kept:?}");
        assert!(kept.iter().any(|n| n.starts_with("userdata.json.unreadable-")), "{kept:?}");
        assert!(!t.0.join(SETTINGS_FILE).exists());
        store.save_settings(&Settings { recents_limit: 3, ..Settings::default() });
    }
    let again = Store::open(&t.0).unwrap();
    assert_eq!(again.load_settings().recents_limit, 3);
    let aside = std::fs::read_dir(&t.0).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains("unreadable")).count();
    assert_eq!(aside, 2, "the set-aside files are still there");
}

fn wait_catalog(rx: &Receiver<FromIndexer>, within: Duration, what: &str, pred: impl Fn(&CatalogSnapshot) -> bool) -> std::sync::Arc<CatalogSnapshot> {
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

/// U-01, U-02, U-04 and U-05 on the indexer: the first snapshot comes as soon as a source is scanned; a new
/// shortcut is found and a removed one is gone within the declared bound; a source folder that cannot be read
/// keeps its earlier entries while the other sources go on.
#[test]
fn indexer_refreshes_within_the_bound_and_keeps_a_failed_source() {
    let _com = Apartment::enter();
    let t = Temp::new("indexer");
    let user = t.dir("menu-user");
    let desk = t.dir("desktop");
    let exe = t.dir("Apps").join("app.exe");
    std::fs::write(&exe, b"").unwrap();
    make_lnk(&user.join("Old.lnk"), &exe.display().to_string(), "", "");
    make_lnk(&desk.join("Desk.lnk"), &exe.display().to_string(), "", "");
    let dirs = SourceDirs { start_menu_user: Folder::Path(user.clone()), desktop_user: Folder::Path(desk.clone()), ..SourceDirs::none() };
    let (ix, rx) = indexer::spawn(dirs, 0, 0);

    // U-05: entries come in as they are ready. The two sources scan in parallel, so when the desktop finishes
    // first, the catalog that brings Old is already the one with every source scanned, and no other follows.
    let first = wait_catalog(&rx, Duration::from_secs(5), "first snapshot", |c| c.entries.iter().any(|e| &*e.name.display == "Old"));
    assert!(names(&first).contains(&"Old".to_string()));
    if !first.all_scanned() {
        wait_catalog(&rx, Duration::from_secs(5), "all sources scanned", |c| c.all_scanned());
    }

    // U-01.
    let t0 = Instant::now();
    make_lnk(&user.join("NewApp.lnk"), &exe.display().to_string(), "", "");
    wait_catalog(&rx, REFRESH_BOUND, "U-01 NewApp", |c| names(c).contains(&"NewApp".to_string()));
    println!("U-01 seen after {:?}", t0.elapsed());

    // U-02.
    let t0 = Instant::now();
    std::fs::remove_file(user.join("NewApp.lnk")).unwrap();
    wait_catalog(&rx, REFRESH_BOUND, "U-02 NewApp gone", |c| !names(c).contains(&"NewApp".to_string()));
    println!("U-02 seen after {:?}", t0.elapsed());

    // U-04: deny reading the user menu folder, make it signal, and wait past the bound.
    let folder = user.display().to_string();
    let deny = std::process::Command::new("icacls").args([folder.as_str(), "/deny", "*S-1-1-0:(RD)"]).output().unwrap();
    assert!(deny.status.success(), "icacls deny: {}", String::from_utf8_lossy(&deny.stdout));
    let restore = || {
        let _ = std::process::Command::new("icacls").args([folder.as_str(), "/remove:d", "*S-1-1-0"]).output();
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(std::fs::read_dir(&user).is_err(), "the folder is unreadable now");
        make_lnk(&desk.join("Desk2.lnk"), &exe.display().to_string(), "", "");
        ix.send(ToIndexer::Summoned { user_items: Vec::new() });
        let c = wait_catalog(&rx, REFRESH_BOUND, "U-04 other source goes on", |c| names(c).contains(&"Desk2".to_string()));
        std::thread::sleep(REFRESH_BOUND);
        ix.send(ToIndexer::Summoned { user_items: Vec::new() });
        let later = rx.try_iter().filter_map(|m| if let FromIndexer::Catalog(c) = m { Some(c) } else { None }).last().unwrap_or(c);
        let n = names(&later);
        assert!(n.contains(&"Old".to_string()) && n.contains(&"Desk".to_string()) && n.contains(&"Desk2".to_string()), "U-04: {n:?}");
    }));
    restore();
    if let Err(p) = result {
        std::panic::resume_unwind(p);
    }
}

/// A failed scan marks its source stale and keeps its entries (REQ-27), in the builder the indexer uses.
#[test]
fn a_failed_scan_keeps_the_last_good_items() {
    let _com = Apartment::enter();
    let t = Temp::new("stale");
    let user = t.dir("menu-user");
    make_lnk(&user.join("Keep.lnk"), "C:\\Apps\\keep.exe", "", "");
    let mut b = CatalogBuilder::new();
    b.apply(SourceId::StartMenuUser, scan_folder(SourceId::StartMenuUser, &user, true));
    b.apply(SourceId::StartMenuUser, scan_folder(SourceId::StartMenuUser, &t.0.join("gone"), true));
    assert_eq!(b.health(SourceId::StartMenuUser), SourceHealth::Stale);
    assert_eq!(names(&b.build()), vec!["Keep".to_string()]);
}

/// The four source folders of N-02 under a temporary root, with a target that exists.
struct FourSources {
    t: Temp,
    user_menu: PathBuf,
    common_menu: PathBuf,
    user_desk: PathBuf,
    public_desk: PathBuf,
    target: String,
}

impl FourSources {
    fn new(name: &str) -> FourSources {
        let t = Temp::new(name);
        let exe = t.dir("Apps/Foo").join("foo.exe");
        std::fs::write(&exe, b"").unwrap();
        FourSources {
            user_menu: t.dir("menu-user"),
            common_menu: t.dir("menu-common"),
            user_desk: t.dir("desktop-user"),
            public_desk: t.dir("desktop-public"),
            target: exe.display().to_string(),
            t,
        }
    }

    fn dirs(&self) -> SourceDirs {
        SourceDirs {
            start_menu_user: Folder::Path(self.user_menu.clone()),
            start_menu_common: Folder::Path(self.common_menu.clone()),
            desktop_user: Folder::Path(self.user_desk.clone()),
            desktop_common: Folder::Path(self.public_desk.clone()),
            packaged: false,
        }
    }

    /// A fresh scan of every source: the entries as a newly started program has them.
    fn scanned(&self) -> CatalogSnapshot {
        let mut b = CatalogBuilder::new();
        for s in SOURCES.into_iter().filter(|s| *s != SourceId::PackagedApps) {
            b.apply(s, scan(s, &self.dirs()));
        }
        b.build()
    }
}

/// N-02 on real shortcut files in the four sources: the two Foo shortcuts are one entry, and it launches the
/// shortcut of the first source, whose own arguments and start directory the shell then applies (REQ-79,
/// REQ-73). In one source, the one whose path sorts first, the same on every scan and after a restart.
#[test]
fn n02_merged_shortcuts_on_real_files() {
    let _com = Apartment::enter();
    type Pick = fn(&FourSources) -> PathBuf;
    let cases: [(&str, Pick, Pick, bool); 4] = [
        ("N-02a", |f| f.user_menu.join("Foo.lnk"), |f| f.public_desk.join("Foo.lnk"), true),
        ("N-02b", |f| f.common_menu.join("Foo.lnk"), |f| f.user_desk.join("Foo.lnk"), false),
        ("N-02c", |f| f.user_desk.join("Foo.lnk"), |f| f.public_desk.join("Foo.lnk"), false),
        ("N-02d", |f| f.user_menu.join("甲").join("Foo.lnk"), |f| f.user_menu.join("乙").join("Foo.lnk"), false),
    ];
    for (case, jia, yi, with_dirs) in cases {
        let f = FourSources::new(&case.to_lowercase());
        let (jia, yi) = (jia(&f), yi(&f));
        let (dir_a, dir_b) = (f.t.dir("A"), f.t.dir("B"));
        let dir = |d: &Path| if with_dirs { d.display().to_string() } else { String::new() };
        for p in [&jia, &yi] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        }
        make_lnk(&jia, &f.target, "--a", &dir(&dir_a));
        make_lnk(&yi, &f.target, "--b", &dir(&dir_b));
        // N-02d: the implementation notes' order, the paths compared as the catalog compares them for
        // identity, ascending: 乙 (U+4E59) before 甲 (U+7532).
        let (chosen, args, start) = if case == "N-02d" { (&yi, "--b", &dir_b) } else { (&jia, "--a", &dir_a) };
        for run in 0..3 {
            let snap = f.scanned();
            let foo: Vec<_> = snap.entries.iter().filter(|e| &*e.name.display == "Foo").collect();
            assert_eq!(foo.len(), 1, "{case} run {run}: {:?}", names(&snap));
            let LaunchTarget::ShellFile { file, working_dir: None } = &foo[0].launch else { panic!("{case}: {:?}", foo[0].launch) };
            assert_eq!(Path::new(file), chosen.as_path(), "{case} run {run}");
            let link = sources::read_link(file).unwrap();
            assert_eq!(link.arguments, args, "{case}");
            if with_dirs {
                assert_eq!(Path::new(&link.working_dir), start.as_path(), "{case}");
            }
        }
    }
}

/// N-03 on real files: the Windows crate reads the shortcut's target, and that target's extension, compared
/// without case, makes the entry executable (REQ-88). A folder and a protocol entry are not.
#[test]
fn n03_executable_entries_from_real_shortcuts() {
    let _com = Apartment::enter();
    let t = Temp::new("n03");
    let menu = t.dir("menu-user");
    let desk = t.dir("desktop-user");
    let tools = t.dir("Tools");
    let file = |n: &str| {
        let p = tools.join(n);
        std::fs::write(&p, b"").unwrap();
        p.display().to_string()
    };
    make_lnk(&menu.join("run.lnk"), &file("run.bat"), "", "");
    // N-03b names `OLD.COM`, but this machine's shell link object refuses to save any shortcut to a `.com`
    // target (E_FAIL, whether the file exists or not); the core decides `OLD.COM` (vector n_03b), and here an
    // upper-case `.CMD` target checks that the extension read from a real shortcut is compared without case.
    make_lnk(&menu.join("OLD.lnk"), &file("OLD.CMD"), "", "");
    make_lnk(&menu.join("job.lnk"), &file("job.cmd"), "", "");
    make_lnk(&menu.join("Tools folder.lnk"), &tools.display().to_string(), "", "");
    make_url(&desk.join("某游戏.url"), "ms-calculator:");
    let dirs = SourceDirs {
        start_menu_user: Folder::Path(menu),
        start_menu_common: Folder::Off,
        desktop_user: Folder::Path(desk),
        desktop_common: Folder::Off,
        packaged: false,
    };
    let mut b = CatalogBuilder::new();
    for s in SOURCES.into_iter().filter(|s| *s != SourceId::PackagedApps) {
        b.apply(s, scan(s, &dirs));
    }
    let snap = b.build();
    let class = |n: &str| snap.entries.iter().find(|e| &*e.name.display == n).unwrap_or_else(|| panic!("{n} in {:?}", names(&snap))).target_class;
    use ft_launcher_core::catalog::TargetClass::{Exe, Other};
    assert_eq!(class("run"), Exe, "N-03a");
    assert_eq!(class("OLD"), Exe, "N-03b");
    assert_eq!(class("job"), Exe);
    assert_eq!(class("Tools folder"), Other);
    let game = snap.entries.iter().find(|e| &*e.name.display == "某游戏").expect("N-03f: the protocol entry");
    assert_eq!((game.target_class, game.location.as_deref()), (Other, None), "N-03f");
}

/// 03's settings file at start (the operator's decision 7.3): missing gives the defaults; one that does not parse,
/// or holds a refused engine, is set aside, never deleted, and the defaults apply.
#[test]
fn an_unreadable_actions_file_is_set_aside_and_defaults_apply() {
    use ft_actions_core::settings::{ActionSettings, FILE};
    let t = Temp::new("actions-store");
    let store = Store::open(&t.0).unwrap();
    assert_eq!(store.load_action_settings(), ActionSettings::default(), "no file");
    for bad in ["{ not json", r#"{ "v": 1, "data": { "engines": [ { "name": "x", "template": "ftp://x/{q}", "enabled": true } ] } }"#] {
        std::fs::write(t.0.join(FILE), bad).unwrap();
        assert_eq!(store.load_action_settings(), ActionSettings::default(), "{bad}");
        assert!(!t.0.join(FILE).exists(), "{bad}: set aside");
    }
    let aside = std::fs::read_dir(&t.0).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("actions.json.unreadable-")).count();
    assert_eq!(aside, 2, "both kept");
    std::fs::write(t.0.join(FILE), r#"{ "v": 1, "data": { "disabled": ["web-search"] } }"#).unwrap();
    assert!(!store.load_action_settings().enabled(ft_actions_core::registry::ContentKind::WebSearch), "a good file is read");
}

/// The operator's decision 3 on 7.3: a custom command the check refuses does not make `actions.json` unusable at
/// start. The file stays where it is, nothing is set aside, and every setting in it is read; the command is
/// checked when it runs.
#[test]
fn an_actions_file_with_a_refused_custom_command_is_kept() {
    use ft_actions_core::registry::ContentKind::WebSearch;
    use ft_actions_core::settings::{BringIn, FILE};
    use ft_actions_core::terminal::Terminal;
    let t = Temp::new("actions-custom-kept");
    let text = r#"{ "v": 1, "data": { "bring_in_seconds": 10, "terminal": "custom", "custom_command": "cmd /k cd {path}", "disabled": ["web-search"] } }"#;
    std::fs::write(t.0.join(FILE), text).unwrap();
    let store = Store::open(&t.0).unwrap();
    let s = store.load_action_settings();
    assert_eq!((s.terminal.choice(), s.terminal.custom_command()), (Terminal::Custom, "cmd /k cd {path}"));
    assert_eq!(s.bring_in, BringIn::TenSeconds);
    assert!(!s.enabled(WebSearch), "the other settings are read");
    assert_eq!(std::fs::read_to_string(t.0.join(FILE)).unwrap(), text, "the file is where it was, unchanged");
    let aside = std::fs::read_dir(&t.0).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("actions.json.unreadable-")).count();
    assert_eq!(aside, 0, "nothing set aside");
}

/// Spec 2.8: a change to `actions.json` while running reaches the link; a change that does not parse is left alone,
/// so the last good settings stay (the operator's decision 7.3).
#[test]
fn actions_json_changes_reach_the_link_and_a_bad_one_is_left_alone() {
    use ft_actions_core::settings::{ActionSettings, FILE};
    use ft_launcher_win::live::{ActionSettingsLink, SettingsFileWatch};
    let t = Temp::new("actions-watch");
    let link = ActionSettingsLink::new();
    let read = ft_launcher_win::live::Baseline::of(&t.0.join(FILE));
    let _watch = SettingsFileWatch::start_actions(&t.0, link.clone(), read).expect("the data folder is watched");
    let arrived = |within: Duration| {
        let end = Instant::now() + within;
        loop {
            if let Some(s) = link.take() {
                return Some(s);
            }
            if Instant::now() > end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    std::fs::write(t.0.join(FILE), r#"{ "v": 1, "data": { "disabled": ["open-url"] } }"#).unwrap();
    let s: ActionSettings = arrived(Duration::from_secs(5)).expect("the change arrives");
    assert!(!s.enabled(ft_actions_core::registry::ContentKind::OpenUrl));
    std::fs::write(t.0.join(FILE), "{ broken").unwrap();
    assert!(arrived(Duration::from_millis(1500)).is_none(), "a file that does not parse changes nothing");
    assert!(t.0.join(FILE).exists(), "and is left where it is");
}

/// Spec 2.8 at start: `actions.json` is read, then watched. An edit saved in between, to the file or as a new
/// file, is applied once the watch starts; with no edit in between, nothing arrives.
#[test]
fn an_actions_json_edit_saved_between_the_read_and_the_watch_is_applied() {
    use ft_actions_core::registry::ContentKind::{OpenUrl, WebSearch};
    use ft_actions_core::settings::{ActionSettings, FILE};
    use ft_launcher_win::live::{ActionSettingsLink, Baseline, SettingsFileWatch};
    fn arrived(link: &ActionSettingsLink, within: Duration) -> Option<ActionSettings> {
        let end = Instant::now() + within;
        loop {
            if let Some(s) = link.take() {
                return Some(s);
            }
            if Instant::now() > end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    const NO_SEARCH: &str = r#"{ "v": 1, "data": { "disabled": ["web-search"] } }"#;
    const NO_SEARCH_NO_URL: &str = r#"{ "v": 1, "data": { "disabled": ["web-search", "open-url"] } }"#;
    for (at_start, between) in [(Some(NO_SEARCH), Some(NO_SEARCH_NO_URL)), (None, Some(NO_SEARCH_NO_URL)), (Some(NO_SEARCH), None)] {
        let what = format!("{at_start:?} then {between:?}");
        let t = Temp::new("actions-gap");
        if let Some(text) = at_start {
            std::fs::write(t.0.join(FILE), text).unwrap();
        }
        let store = Store::open(&t.0).unwrap();
        let read = Baseline::of(&t.0.join(FILE));
        assert_eq!(store.load_action_settings().enabled(WebSearch), at_start.is_none(), "{what}: read at start");
        if let Some(text) = between {
            // Another size than the file read, so the stamp differs whatever the clock's resolution.
            std::fs::write(t.0.join(FILE), text).unwrap();
        }
        let link = ActionSettingsLink::new();
        let _watch = SettingsFileWatch::start_actions(&t.0, link.clone(), read).expect("the data folder is watched");
        match between {
            Some(_) => {
                let s = arrived(&link, Duration::from_secs(5)).unwrap_or_else(|| panic!("{what}: the edit arrives"));
                assert!(!s.enabled(OpenUrl) && !s.enabled(WebSearch), "{what}");
            }
            None => assert!(arrived(&link, Duration::from_millis(1500)).is_none(), "{what}: nothing changed, nothing arrives"),
        }
    }
}

/// An action outcome whose message cannot be posted still reaches the window thread.
#[test]
fn an_action_outcome_is_kept_when_its_message_cannot_be_posted() {
    use ft_actions_core::action::{Failure, Outcome};
    use ft_launcher_win::live::ActionMailbox;
    let mailbox = ActionMailbox::default();
    let other = mailbox.clone();
    assert!(!other.deliver(0x7fff_fff0, 0x800c, 3, Outcome::Failed(Failure::Missing)), "the post fails");
    assert_eq!(mailbox.drain(), vec![(3, Outcome::Failed(Failure::Missing))]);
    assert!(mailbox.drain().is_empty());
}

/// 03's sign out, restart and shut down wait for the data to be on disk: a flush returns once every save made
/// before it is written, and at once when nothing waits.
#[test]
fn flush_returns_once_pending_saves_are_written() {
    let t = Temp::new("flush");
    let store = Store::open(&t.0).unwrap();
    assert!(store.flush(Duration::from_secs(2)), "nothing waits");
    let mut user = UserData::default();
    user.pinned.push(ft_launcher_core::catalog::EntryKey::for_named(ft_actions_core::registry::Named::Lock));
    store.save_user_data(&user);
    store.save_settings(&Settings { recents_limit: 4, ..Settings::default() });
    assert!(store.flush(Duration::from_secs(2)));
    let disk = Store::open(&t.0).unwrap();
    assert_eq!(disk.load_user_data(), user, "on disk when the flush returned");
    assert_eq!(disk.load_settings().recents_limit, 4);
}

/// A writer waiting to try a failed write again is woken by a flush instead of waiting out its back-off.
#[test]
fn flush_wakes_a_writer_in_back_off() {
    let t = Temp::new("flush-backoff");
    let store = Store::open(&t.0).unwrap();
    // A folder where the file goes: the replace fails until it is removed.
    let block = t.dir(USER_DATA_FILE);
    let user = UserData { pinned: vec![ft_launcher_core::catalog::EntryKey::for_named(ft_actions_core::registry::Named::Sleep)], ..UserData::default() };
    store.save_user_data(&user);
    // Tries at 0 s and 1 s fail; the next would come at 3 s.
    std::thread::sleep(Duration::from_millis(1_400));
    std::fs::remove_dir(&block).unwrap();
    let start = Instant::now();
    assert!(store.flush(Duration::from_secs(1)), "the writer was woken");
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(Store::open(&t.0).unwrap().load_user_data(), user);
}

/// Review 5: a writer that stops with a save it could not write, after its last try, leaves every later flush
/// failing at once; one that wrote everything leaves them succeeding. The temporary file is blocked, so the data file
/// itself could be forced to disk: only the lost save fails the flush.
#[test]
fn a_flush_after_a_stop_that_lost_a_save_fails() {
    for blocked in [true, false] {
        let t = Temp::new("flush-lost");
        let store = Store::open(&t.0).unwrap();
        if blocked {
            t.dir(&format!("{USER_DATA_FILE}.tmp"));
        }
        store.save_user_data(&UserData::default());
        let flusher = store.flusher();
        drop(store);
        let start = Instant::now();
        assert_eq!(flusher.flush(Duration::from_secs(2)), !blocked, "blocked {blocked}");
        assert!(start.elapsed() < Duration::from_secs(1), "blocked {blocked}: at once, {:?}", start.elapsed());
    }
}

fn set_read_only(file: &Path, on: bool) {
    let mut perms = std::fs::metadata(file).unwrap().permissions();
    perms.set_readonly(on);
    std::fs::set_permissions(file, perms).unwrap();
}

/// Review 4 and B6: a flush forces to disk the files this run wrote since they were last forced. A written file that
/// cannot be forced fails it, until it can be; once forced, the same file read-only no longer matters.
#[test]
fn a_flush_forces_what_this_run_wrote() {
    let t = Temp::new("flush-sync");
    let store = Store::open(&t.0).unwrap();
    let file = t.0.join(USER_DATA_FILE);
    store.save_user_data(&UserData::default());
    let start = Instant::now();
    while !file.exists() {
        assert!(start.elapsed() < Duration::from_secs(5), "written");
        std::thread::sleep(Duration::from_millis(10));
    }
    set_read_only(&file, true);
    assert!(!store.flush(Duration::from_secs(2)), "a file this run wrote that cannot be forced fails the flush");
    set_read_only(&file, false);
    assert!(store.flush(Duration::from_secs(2)), "forced now");
    set_read_only(&file, true);
    assert!(store.flush(Duration::from_secs(2)), "nothing written since: nothing to force");
    set_read_only(&file, false);
}

/// Review B6: a data file that was only loaded, read-only or not, never fails a flush: a clean store opens nothing.
#[test]
fn a_clean_store_with_a_read_only_data_file_flushes() {
    let t = Temp::new("flush-clean");
    {
        let first = Store::open(&t.0).unwrap();
        first.save_user_data(&UserData::default());
        first.save_settings(&Settings::default());
        assert!(first.flush(Duration::from_secs(2)));
    }
    for name in [USER_DATA_FILE, SETTINGS_FILE] {
        set_read_only(&t.0.join(name), true);
    }
    let store = Store::open(&t.0).unwrap();
    let _ = store.load_user_data();
    let _ = store.load_settings();
    assert!(store.flush(Duration::from_secs(2)));
    for name in [USER_DATA_FILE, SETTINGS_FILE] {
        set_read_only(&t.0.join(name), false);
    }
}

/// A write that keeps failing makes the flush give up when its time is out, not before, not long after.
#[test]
fn flush_gives_up_after_its_time() {
    let t = Temp::new("flush-fails");
    let store = Store::open(&t.0).unwrap();
    let _block = t.dir(USER_DATA_FILE);
    store.save_user_data(&UserData::default());
    let start = Instant::now();
    assert!(!store.flush(Duration::from_millis(300)));
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(300) && took < Duration::from_secs(2), "{took:?}");
}
