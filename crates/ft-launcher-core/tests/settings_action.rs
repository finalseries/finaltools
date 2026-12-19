//! 04-preferences' 设置 in the session (its REQ-401 way 1, SAFE-401): found by its names, run as a tool while the
//! launcher still shows, recorded as any named action, and never switched off in a session the program builds.

use std::sync::Arc;

use ft_actions_core::registry::{Builtin, Named};
use ft_launcher_core::catalog::{CatalogBuilder, EntryKey, RawItem, RawTarget, ScanOutcome, SourceId, SOURCES};
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use ft_launcher_core::session::{Action, ActionOutcome, ActionSettings, Command, Effect, Event, Key, Pick, Section, Session, Tool};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::{UserData, LEARN_AFTER};

const AT: PlaceInput = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };

fn monitors() -> Vec<MonitorInfo> {
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
    vec![MonitorInfo { primary: true, bounds: b, work: RectPx { bottom: 1032, ..b }, dpi: Dpi(96) }]
}

fn key() -> EntryKey {
    EntryKey::for_named(Named::Settings)
}

/// The Windows Settings app as a packaged app named 设置.
fn windows_settings_app() -> RawItem {
    RawItem {
        source: SourceId::PackagedApps,
        file: None,
        display_name: "设置".into(),
        target: RawTarget::Packaged { app_id: "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel".into() },
    }
}

struct H {
    s: Session,
    now: u64,
}

impl H {
    /// A shown session, every source scanned (`packaged` holds the packaged apps).
    fn with(s: Session, user_items: Vec<RawItem>) -> H {
        let mut h = H { s, now: 1_000 };
        let mut b = CatalogBuilder::new();
        for src in SOURCES {
            let items = user_items.iter().filter(|i| i.source == src).cloned().collect();
            b.apply(src, ScanOutcome::Ok(items));
        }
        h.ev(Event::CatalogReady(Arc::new(b.build())));
        h.ev(Event::Hotkey { focused: false, at: AT });
        h
    }

    fn program(actions: ActionSettings, user: UserData, packaged: Vec<RawItem>) -> H {
        H::with(Session::with_actions(Settings::default(), user, monitors(), actions), packaged)
    }

    fn ev(&mut self, e: Event) -> Vec<Effect> {
        self.now += 1;
        self.s.handle(self.now, e)
    }

    fn type_text(&mut self, text: &str) -> Vec<Effect> {
        self.ev(Event::TextChanged(text.into()))
    }

    fn enter(&mut self) -> Vec<Effect> {
        self.ev(Event::KeyMade { key: Key::Enter, composing: false, held: false, made: 0 })
    }

    /// What shows, in display order: a named action by its action, an entry by its key.
    fn picks(&self) -> Vec<(String, Section)> {
        self.s
            .view()
            .picks()
            .map(|(_, p)| match p {
                Pick::Action(a) => match &a.action {
                    Action::Named(n) => (format!("action {}", n.row().id), a.section),
                    Action::Content(c) => (format!("content {}", c.kind().row().id), a.section),
                },
                Pick::Entry(e) => (e.entry.key.as_str().to_string(), e.section),
                Pick::Extension(e) => (e.extension.key.as_str().to_string(), e.section),
            })
            .collect()
    }

    fn offers_settings(&self) -> bool {
        self.picks().iter().any(|(p, _)| p == "action settings")
    }
}

/// K-401's first half in the session: `shezhi` then Enter asks for the settings tool and nothing else. The launcher
/// stays until the settings window has the foreground.
#[test]
fn k401_shezhi_then_enter_asks_for_the_settings_tool() {
    let mut h = H::program(ActionSettings::default(), UserData::default(), Vec::new());
    h.type_text("shezhi");
    assert_eq!(h.picks().first().map(|p| p.0.as_str()), Some("action settings"), "{:?}", h.picks());
    let fx = h.enter();
    assert!(matches!(fx[..], [Effect::Tool { tool: Tool::Settings, .. }]), "{fx:?}");
    assert!(!fx.iter().any(|e| matches!(e, Effect::Hide { .. })), "no hide before the window is up: {fx:?}");
}

/// REQ-401: each of its names and the owner's Traditional ones finds it, first among the actions.
#[test]
fn req_401_every_name_finds_settings() {
    let mut h = H::program(ActionSettings::default(), UserData::default(), Vec::new());
    for q in ["设置", "偏好设置", "Settings", "settings", "Preferences", "設定", "偏好設定", "設置", "偏好設置", "shezhi", "sz", "pianhaoshezhi", "phsz"] {
        h.type_text(q);
        let first_action = h.picks().into_iter().find(|(p, _)| p.starts_with("action ")).map(|p| p.0);
        assert_eq!(first_action.as_deref(), Some("action settings"), "{q}: {:?}", h.picks());
    }
}

/// 03's REQ-305: a 设置 that ran is recent and learned, and it can be pinned.
#[test]
fn settings_becomes_recent_and_can_be_pinned() {
    let mut h = H::program(ActionSettings::default(), UserData::default(), Vec::new());
    h.type_text("shezhi");
    let ticket = match h.enter()[..] {
        [Effect::Tool { ticket, tool: Tool::Settings }] => ticket,
        ref other => panic!("{other:?}"),
    };
    h.ev(Event::ToolOpened { hand_back: false });
    assert_eq!(h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Done }), [Effect::SaveUserData]);
    assert_eq!(h.s.user().recents, [key()]);
    assert_eq!(h.s.user().history.by_query["shezhi"][&key()].count, 1);
    h.ev(Event::Command(Command::Pin(key())));
    assert_eq!(h.s.user().pinned, [key()]);
}

#[test]
fn windows_settings_then_finaltools_before_third_party_settings() {
    for display in ["设置", "設定", "Settings"] {
        let windows = RawItem { display_name: display.into(), ..windows_settings_app() };
        let dolby = RawItem { display_name: "Dolby Settings".into(), target: RawTarget::Packaged { app_id: "Dolby!App".into() }, ..windows_settings_app() };
        let clock =
            RawItem { display_name: "时钟".into(), target: RawTarget::Packaged { app_id: "Microsoft.WindowsAlarms!App".into() }, ..windows_settings_app() };
        let mut h = H::program(ActionSettings::default(), UserData::default(), vec![dolby, clock, windows]);
        for q in ["setting", "settings", "设置", "設定", "設置", "shezhi", "she", "设"] {
            h.type_text(q);
            let picks = h.picks();
            assert!(picks[0].0.starts_with("app|windows.immersivecontrolpanel"), "{display} {q}: {picks:?}");
            assert_eq!(picks[1].0, "action settings", "{display} {q}: {picks:?}");
            if matches!(q, "setting" | "settings") {
                assert_eq!(picks[2].0, "app|Dolby!App");
            }
        }
        // 时钟 shares the initials and sorts first by length or folded name (REQ-55).
        h.type_text("sz");
        let picks = h.picks();
        assert_eq!(picks[0].0, "app|Microsoft.WindowsAlarms!App", "{display}: {picks:?}");
        assert!(picks[1].0.starts_with("app|windows.immersivecontrolpanel"), "{display}: {picks:?}");
        assert_eq!(picks[2].0, "action settings", "{display}: {picks:?}");
        for q in ["finaltools", "finaltools setting", "finaltools 设置", "preferences", "偏好设置"] {
            h.type_text(q);
            assert_eq!(h.picks()[0].0, "action settings", "{display} {q}");
        }
    }
}

#[test]
fn req_55_exact_app_name_precedes_the_settings_prefix() {
    let app = RawItem { display_name: "FinalTools".into(), target: RawTarget::Packaged { app_id: "FinalTools!App".into() }, ..windows_settings_app() };
    let mut h = H::program(ActionSettings::default(), UserData::default(), vec![app]);
    h.type_text("finaltools");
    assert_eq!(h.picks()[0].0, "app|FinalTools!App");
    assert_eq!(h.picks()[1].0, "action settings");
}

#[test]
fn req_56_finaltools_settings_can_be_learned_ahead_of_windows_settings() {
    let mut h = H::program(ActionSettings::default(), UserData::default(), vec![windows_settings_app()]);
    h.type_text("setting");
    assert_eq!(h.picks()[1].0, "action settings");
    for _ in 0..LEARN_AFTER {
        let index = h.picks().iter().position(|(p, _)| p == "action settings").unwrap();
        for _ in 0..index {
            h.ev(Event::KeyMade { key: Key::Down, composing: false, held: false, made: 0 });
        }
        let ticket = match h.enter()[..] {
            [Effect::Tool { ticket, tool: Tool::Settings }] => ticket,
            ref other => panic!("{other:?}"),
        };
        h.ev(Event::ToolOpened { hand_back: false });
        h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Done });
        h.ev(Event::Hotkey { focused: false, at: AT });
        h.type_text("setting");
    }
    assert_eq!(h.s.user().history.learned("setting", &key()).0, LEARN_AFTER);
    assert_eq!(h.picks()[0].0, "action settings");
}

#[test]
fn localized_system_synonyms_are_searchable_but_never_aliases() {
    for (id, queries) in [
        ("Microsoft.WindowsCalculator_123!App", ["Calculator", "计算器", "計算機"]),
        ("Microsoft.WindowsNotepad!App", ["Notepad", "记事本", "記事本"]),
        ("Microsoft.Paint", ["Paint", "画图", "小畫家"]),
        ("Microsoft.WindowsTerminal", ["Terminal", "终端", "終端機"]),
        ("C:/Windows/System32/TaskMgr.EXE", ["Task Manager", "任务管理器", "工作管理員"]),
        ("C:/WINDOWS/system32/control.exe", ["Control Panel", "控制面板", "控制台"]),
        ("C:/Windows/explorer.exe", ["File Explorer", "文件资源管理器", "檔案總管"]),
    ] {
        let mut app = windows_settings_app();
        app.display_name = "Localized".into();
        if id.contains('/') {
            app.source = SourceId::StartMenuUser;
            app.file = Some("C:/Menu/app.lnk".into());
            app.target = RawTarget::File { path: id.into(), arguments: String::new(), working_dir: String::new() };
        } else {
            app.target = RawTarget::Packaged { app_id: id.into() };
        }
        let mut h = H::program(ActionSettings::default(), UserData::default(), vec![app]);
        for q in queries {
            h.type_text(q);
            let row = &h.s.view().rows[0];
            assert_eq!(row.alias, None);
            assert_eq!(row.matched.as_deref(), Some(q));
            assert!(row.highlights.iter().all(|&i| (i as usize) < q.chars().count()));
        }
    }
}

/// SAFE-401: a session the program builds offers 设置 even when its settings switch it off, at start and after an
/// update; the other switches still hold.
#[test]
fn safe_401_the_program_session_always_offers_settings() {
    let mut off = ActionSettings::default();
    off.disabled.insert(Builtin::from(Named::Settings));
    off.disabled.insert(Builtin::from(Named::Lock));
    let pinned = UserData { pinned: vec![key()], ..UserData::default() };
    let mut h = H::program(off.clone(), pinned, Vec::new());
    assert!(h.offers_settings(), "pinned at start: {:?}", h.picks());
    assert!(h.s.action_settings().enabled(Named::Settings));
    h.type_text("设置");
    assert!(h.offers_settings(), "by name at start");
    h.type_text("锁屏");
    assert!(!h.picks().iter().any(|(p, _)| p == "action lock"), "锁屏 stays off");

    let mut h = H::program(ActionSettings::default(), UserData::default(), Vec::new());
    h.ev(Event::ActionSettingsChanged(off));
    assert!(h.s.action_settings().enabled(Named::Settings));
    assert!(!h.s.action_settings().enabled(Named::Lock));
    h.type_text("设置");
    assert!(h.offers_settings(), "by name after an update");
}

/// `Session::new` keeps its meaning, 01 alone: no action shows, 设置 included.
#[test]
fn a_session_of_01_alone_offers_no_action() {
    let mut h = H::with(Session::new(Settings::default(), UserData::default(), monitors()), Vec::new());
    for q in ["设置", "shezhi", "Settings"] {
        h.type_text(q);
        assert!(!h.picks().iter().any(|(p, _)| p.starts_with("action ")), "{q}: {:?}", h.picks());
    }
}
