//! Attached content (03's REQ-302 with something attached, REQ-325 to REQ-330, SAFE-303; K-12 to K-14): what a
//! summon brings in, what the result area shows with it, how Backspace, a paste of files and a hide change it, and
//! that an action run from it keeps no content. The window gives the copy as `LastCopy` right before the summon.

use ft_actions_core::content::{Attached, Context};
use ft_actions_core::offer::{offer, ContentAction, Offer};
use ft_actions_core::registry::ContentKind;
use ft_actions_core::search::Engine;
use ft_actions_core::settings::BringIn;
use ft_launcher_core::catalog::{CatalogBuilder, ScanOutcome, SOURCES};
use ft_launcher_core::chip;
use ft_launcher_core::persist::encode_user_data;
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use ft_launcher_core::session::{
    Action, ActionOutcome, ActionSettings, Attachment, Command, Copied, Effect, Event, Failure, Key, LaunchOutcome, LaunchRequest,
    Line, Notice, PastedPaths, Pick, Section, Session, Status,
};
use ft_launcher_core::settings::{InputRetention, Settings};
use ft_launcher_core::user::UserData;

const AT: PlaceInput = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };
const SEARCHES: [&str; 3] = ["用Google搜索", "用必应搜索", "用百度搜索"];

/// The default list with every engine switched on: Google, 必应, 百度. The default itself enables Google alone.
fn all_on() -> ActionSettings {
    let mut s = ActionSettings::default();
    for e in &mut s.engines {
        e.enabled = true;
    }
    s
}

fn monitors() -> Vec<MonitorInfo> {
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
    vec![MonitorInfo { primary: true, bounds: b, work: RectPx { bottom: 1032, ..b }, dpi: Dpi(96) }]
}

struct H {
    s: Session,
    now: u64,
}

impl H {
    /// A hidden session with every source scanned, these user items, and the first pinned.
    fn new(actions: ActionSettings, items: &[&str]) -> H {
        H::from(Session::with_actions(Settings::default(), UserData::default(), monitors(), actions), items)
    }

    fn from(s: Session, items: &[&str]) -> H {
        let mut h = H { s, now: 0 };
        let mut b = CatalogBuilder::new();
        for src in SOURCES {
            b.apply(src, ScanOutcome::Ok(Vec::new()));
        }
        h.ev(Event::CatalogReady(std::sync::Arc::new(b.build())));
        for p in items {
            h.ev(Event::Command(Command::AddUserItem { path: (*p).into(), is_dir: false }));
        }
        if let Some(first) = items.first() {
            let key = ft_launcher_core::catalog::EntryKey::for_user_item(first);
            h.ev(Event::Command(Command::Pin(key)));
        }
        h
    }

    fn ev(&mut self, e: Event) -> Vec<Effect> {
        self.now += 1;
        self.s.handle(self.now, e)
    }

    /// The window's summon: the last copy first, when the session may bring one in, then the hotkey.
    fn summon_with(&mut self, copy: Option<Copied>) -> Vec<Effect> {
        if let Some(c) = copy {
            if self.s.may_bring_in() {
                self.ev(Event::LastCopy(c));
            }
        }
        self.ev(Event::Hotkey { focused: false, at: AT })
    }

    /// Copies `text` `age_ms` before a summon.
    fn summon_after_copy(&mut self, text: &str, age_ms: u32) -> Vec<Effect> {
        self.summon_with(Some(copied(text, age_ms)))
    }

    fn type_text(&mut self, text: &str) -> Vec<Effect> {
        self.ev(Event::TextChanged(text.into()))
    }

    fn key(&mut self, key: Key) -> Vec<Effect> {
        self.ev(Event::KeyMade { key, composing: false, held: false, made: 0 })
    }

    fn picks(&self) -> Vec<String> {
        self.s
            .view()
            .picks()
            .map(|(_, p)| match p {
                Pick::Entry(r) => r.entry.name.display.to_string(),
                Pick::Extension(r) => r.extension.display.to_string(),
                Pick::Action(a) => a.action.display().into_owned(),
            })
            .collect()
    }

    fn sections(&self) -> Vec<Section> {
        self.s
            .view()
            .picks()
            .map(|(_, p)| match p {
                Pick::Entry(r) => r.section,
                Pick::Extension(r) => r.section,
                Pick::Action(a) => a.section,
            })
            .collect()
    }

    fn attached_text(&self) -> Option<String> {
        self.s.attachment().and_then(|a| a.as_text()).map(str::to_string)
    }

    /// Enter on the pick that shows `label`; what it runs.
    fn run(&mut self, label: &str) -> (u64, Action) {
        let n = self.picks().iter().position(|p| p == label).unwrap_or_else(|| panic!("{label} in {:?}", self.picks()));
        let fx = self.ev(Event::RowClicked(n));
        run_of(&fx)
    }
}

fn copied(text: &str, age_ms: u32) -> Copied {
    Copied { age_ms, content: Attachment::text(text.to_string()) }
}

fn run_of(fx: &[Effect]) -> (u64, Action) {
    fx.iter()
        .find_map(|e| match e {
            Effect::Run { ticket, action } => Some((*ticket, action.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("an action is run: {fx:?}"))
}

fn search_of(a: &Action) -> (String, String) {
    let Action::Content(ContentAction::WebSearch(s)) = a else { panic!("{a:?} is not a web search") };
    (s.engine().to_string(), s.query().to_string())
}

fn notices(fx: &[Effect]) -> Vec<Notice> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Notify(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}

fn with_bring_in(b: BringIn) -> ActionSettings {
    ActionSettings { bring_in: b, ..ActionSettings::default() }
}

/// K-12: a copied `hello` brought in shows as attached text, and the result area holds only its content actions,
/// the three web searches, with no pinned or recent area (REQ-302, REQ-325).
#[test]
fn k12_attached_text_offers_only_its_content_actions() {
    let mut h = H::new(all_on(), &[r"D:\docs\readme.txt"]);
    h.summon_after_copy("hello", 500);
    assert_eq!(h.attached_text().as_deref(), Some("hello"));
    assert_eq!(h.picks(), SEARCHES);
    assert_eq!(h.sections(), [Section::WebSearch; 3]);
    assert!(!h.s.view().lines.iter().any(|l| matches!(l, Line::Header(_))), "no pinned or recent area");
    assert_eq!(h.s.view().selected, Some(0));
}

/// K-12: typing finds entries and named actions by name as without an attachment; the web searches join the name
/// search and still search the attached text; nothing recognizes or searches the typed text (REQ-302, REQ-309).
#[test]
fn k12_typing_finds_names_and_the_web_search_still_searches_the_attached_text() {
    let mut h = H::new(all_on(), &[r"D:\docs\readme.txt"]);
    h.summon_after_copy("hello", 500);
    h.type_text("bing");
    assert_eq!(h.picks(), ["用必应搜索", "取色", "截图"]);
    let (_, action) = h.run("用必应搜索");
    assert_eq!(search_of(&action), ("必应".to_string(), "hello".to_string()));

    h.summon_after_copy("hello again", 100);
    h.type_text("readme");
    assert_eq!(h.picks(), ["readme.txt"], "the typed text is searched by name only");
    h.type_text("https://example.com");
    assert!(!h.picks().iter().any(|p| p == "打开网址"), "{:?}", h.picks());
    assert_eq!(h.s.view().lines, [Line::Status(Status::NoMatch { loading: false })]);
    let fx = h.ev(Event::Key { key: Key::Enter, composing: false });
    assert!(fx.iter().all(|e| !matches!(e, Effect::Run { .. } | Effect::Launch { .. })));
}

/// K-12: Backspace on an empty box removes the attachment and the area is the one without it: pinned and recent.
/// With text in the box it removes nothing (the window lets the box have it).
#[test]
fn k12_backspace_removes_the_attachment() {
    let mut h = H::new(ActionSettings::default(), &[r"D:\docs\readme.txt"]);
    h.summon_after_copy("hello", 500);
    h.type_text("ab");
    h.key(Key::Backspace);
    assert!(h.s.attachment().is_some(), "text in the box: the box takes the key");
    h.type_text("");
    let held = h.ev(Event::KeyMade { key: Key::Backspace, composing: false, held: true, made: 0 });
    assert!(h.s.attachment().is_some(), "a held Backspace removes nothing: {held:?}");
    let composing = h.ev(Event::KeyMade { key: Key::Backspace, composing: true, held: false, made: 0 });
    assert!(h.s.attachment().is_some(), "nor one an input method holds: {composing:?}");
    let fx = h.key(Key::Backspace);
    assert!(fx.contains(&Effect::Redraw));
    assert!(h.s.attachment().is_none());
    assert_eq!(h.s.view().lines[0], Line::Header(Section::Pinned));
    assert_eq!(h.picks(), ["readme.txt"]);
}

/// K-14, REQ-325: a copy as old as the limit is brought in, a millisecond older is not; with bring-in off nothing
/// is, and the window is told not to take one.
#[test]
fn k14_the_limit_is_inclusive() {
    for (b, limit) in [(BringIn::OneSecond, 1000), (BringIn::ThreeSeconds, 3000), (BringIn::TenSeconds, 10_000)] {
        let mut h = H::new(with_bring_in(b), &[]);
        h.summon_after_copy("at the limit", limit);
        assert_eq!(h.attached_text().as_deref(), Some("at the limit"), "{b:?}");
        h.key(Key::Escape);
        h.summon_after_copy("past it", limit + 1);
        assert!(h.s.attachment().is_none(), "{b:?}");
        h.key(Key::Escape);
    }
    let mut h = H::new(with_bring_in(BringIn::Off), &[]);
    assert!(!h.s.may_bring_in());
    h.ev(Event::LastCopy(copied("off", 0)));
    h.ev(Event::Hotkey { focused: false, at: AT });
    assert!(h.s.attachment().is_none());
}

/// The copy given lives for the one event after it: a summon later brings in nothing.
#[test]
fn a_copy_not_followed_by_a_summon_is_dropped() {
    let mut h = H::new(ActionSettings::default(), &[]);
    h.ev(Event::LastCopy(copied("stray", 10)));
    h.ev(Event::TextChanged(String::new()));
    h.ev(Event::Hotkey { focused: false, at: AT });
    assert!(h.s.attachment().is_none());
}

/// A summon of a window already shown brings in nothing (the operator's item 6).
#[test]
fn a_summon_of_a_shown_window_brings_in_nothing() {
    let mut h = H::new(ActionSettings::default(), &[]);
    h.summon_with(None);
    assert!(!h.s.may_bring_in(), "shown");
    h.ev(Event::LastCopy(copied("late", 10)));
    h.ev(Event::Hotkey { focused: false, at: AT });
    assert!(h.s.attachment().is_none());
    h.ev(Event::LastCopy(copied("late", 10)));
    h.ev(Event::SecondInstance { at: AT });
    assert!(h.s.attachment().is_none());
}

/// A second start of the program summons and brings in like the hotkey (the operator's item 6).
#[test]
fn the_second_start_brings_in_like_the_hotkey() {
    let mut h = H::new(ActionSettings::default(), &[]);
    assert!(h.s.may_bring_in());
    h.ev(Event::LastCopy(copied("second", 10)));
    h.ev(Event::SecondInstance { at: AT });
    assert_eq!(h.attached_text().as_deref(), Some("second"));
}

/// REQ-330: a hide drops the attachment whatever the input retention keeps; the view of the hidden window holds
/// no action built from it; the next summon brings in nothing by itself.
#[test]
fn hiding_drops_it_and_the_view_holds_no_content_action() {
    let settings = Settings { input_retention: InputRetention::Never, ..Settings::default() };
    let s = Session::with_actions(settings, UserData::default(), monitors(), ActionSettings::default());
    let mut h = H::from(s, &[]);
    h.summon_after_copy("secret-ish", 100);
    assert!(format!("{:?}", h.s.view()).contains("secret-ish"), "the shown searches carry the text");
    h.ev(Event::Hotkey { focused: true, at: AT });
    assert!(!h.s.visible());
    assert!(h.s.attachment().is_none());
    assert!(!format!("{:?}", h.s.view()).contains("secret-ish"));
    h.summon_after_copy("secret-ish", 100);
    h.type_text("ab");
    h.ev(Event::Hotkey { focused: true, at: AT });
    h.summon_with(None);
    assert_eq!(h.s.text(), "ab", "the typed text is kept as 01 says");
    assert!(h.s.attachment().is_none());
    assert!(!format!("{:?}", h.s.view()).contains("secret-ish"));
}

/// An action run from the attachment keeps nothing of it once the window hides: its failure names the kind and
/// the engine, not the text (03's REQ-307 leaves the wording open; the sketch's codex 1).
#[test]
fn a_running_attached_action_keeps_no_content() {
    let mut h = H::new(all_on(), &[]);
    h.summon_after_copy("hello", 100);
    let (ticket, action) = h.run("用必应搜索");
    assert_eq!(search_of(&action).1, "hello", "the run itself carries the text to the executor");
    assert!(!h.s.visible());
    assert!(!format!("{:?}", h.s.view()).contains("hello"));
    let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Failed(Failure::Refused) });
    let n = notices(&fx);
    assert_eq!(
        n,
        [Notice::AttachedFailed { kind: ContentKind::WebSearch, engine: Some("必应".into()), failure: Failure::Refused }]
    );
    assert!(!format!("{n:?}").contains("hello"));
    let (ticket, _) = {
        h.summon_after_copy("hello", 100);
        h.run("用百度搜索")
    };
    let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Done });
    assert!(notices(&fx).is_empty());
    assert!(fx.iter().all(|e| !matches!(e, Effect::SaveUserData)), "a content action is not learned");
}

/// A content action run from typed text fails as before PR 4: the notice carries the action.
#[test]
fn a_typed_content_action_fails_as_before() {
    let mut h = H::new(all_on(), &[]);
    h.summon_with(None);
    h.type_text("hello");
    let (ticket, action) = h.run("用必应搜索");
    let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Failed(Failure::Refused) });
    assert_eq!(notices(&fx), [Notice::ActionFailed { action, failure: Failure::Refused }]);
}

/// 01's session never brings anything in, whatever it is given.
#[test]
fn session_new_never_attaches() {
    let mut h = H::from(Session::new(Settings::default(), UserData::default(), monitors()), &[]);
    assert!(!h.s.may_bring_in());
    h.ev(Event::LastCopy(copied("never", 0)));
    h.ev(Event::Hotkey { focused: false, at: AT });
    assert!(h.s.attachment().is_none());
}

/// REQ-328: a paste of files replaces what is attached; files show their own status line until PR 5 gives them
/// actions, and the names still search.
#[test]
fn pasted_files_replace_the_attachment() {
    let mut h = H::new(ActionSettings::default(), &[r"D:\docs\readme.txt"]);
    h.summon_after_copy("hello", 100);
    h.ev(Event::Pasted(PastedPaths(vec![r"D:\工程 A&B".into(), r"D:\b.txt".into()])));
    let files = h.s.attachment().and_then(|a| a.files()).map(<[String]>::to_vec);
    assert_eq!(files, Some(vec![r"D:\工程 A&B".to_string(), r"D:\b.txt".to_string()]));
    assert_eq!(h.picks(), ["复制路径"]);
    assert_eq!(h.s.view().selected, Some(0));
}

/// One attached item offers copy path and open in terminal with nothing typed; typed text finds the names.
#[test]
fn attached_files_offer_copy_path_and_terminal() {
    let mut h = H::new(ActionSettings::default(), &[r"D:\docs\readme.txt"]);
    h.summon_with(None);
    h.ev(Event::Pasted(PastedPaths(vec![r"D:\a".into()])));
    assert_eq!(h.picks(), ["复制路径", "在终端打开"]);
    h.type_text("readme");
    assert_eq!(h.picks(), ["readme.txt"]);
    h.type_text("复制路径");
    assert_eq!(h.picks(), ["复制路径"]);
    h.type_text("");
    h.key(Key::Backspace);
    assert!(h.s.attachment().is_none());
    assert_eq!(h.picks(), ["readme.txt"]);
}

/// Attached text with every content action switched off shows the status line too.
#[test]
fn attached_text_with_no_action_on_shows_the_status_line() {
    let mut s = ActionSettings::default();
    s.engines.clear();
    let mut h = H::new(s, &[]);
    h.summon_after_copy("hello", 100);
    assert!(h.s.attachment().is_some());
    assert_eq!(h.s.view().lines, [Line::Status(Status::NoActions)]);
}

/// The confirm step opens from a named action found with something attached; a paste of files closes it and
/// attaches them; nothing runs.
#[test]
fn the_confirm_step_with_an_attachment() {
    let mut h = H::new(ActionSettings::default(), &[]);
    h.summon_after_copy("hello", 100);
    h.type_text("重启");
    assert_eq!(h.picks(), ["重启"]);
    h.ev(Event::RowClicked(0));
    assert!(h.s.confirm().is_some());
    let fx = h.ev(Event::Pasted(PastedPaths(vec![r"D:\a".into()])));
    assert!(h.s.confirm().is_none());
    assert!(fx.iter().all(|e| !matches!(e, Effect::Run { .. })));
    assert!(h.s.attachment().and_then(|a| a.files()).is_some());
}

/// What an open from typed text learns is keyed on the typed text, never on the attached text.
#[test]
fn learning_keys_on_the_typed_text() {
    let mut h = H::new(ActionSettings::default(), &[r"D:\docs\readme.txt"]);
    h.summon_after_copy("attached-words", 100);
    h.type_text("readme");
    let fx = h.ev(Event::Key { key: Key::Enter, composing: false });
    let (ticket, request) = fx
        .iter()
        .find_map(|e| match e {
            Effect::Launch { ticket, request } => Some((*ticket, request.clone())),
            _ => None,
        })
        .expect("a launch");
    assert!(matches!(request, LaunchRequest::Open(_)));
    h.ev(Event::LaunchFinished { ticket, outcome: LaunchOutcome::Started });
    let bytes = encode_user_data(h.s.user());
    assert!(bytes.contains("readme"), "{bytes}");
    assert!(!bytes.contains("attached-words"), "{bytes}");
}

/// With text typed, content actions rank with entries and named actions by 01's order; content actions that tie
/// keep the order they are offered in.
#[test]
fn content_hits_rank_with_entries_and_named_actions_by_the_01_order() {
    let mut h = H::new(all_on(), &[r"D:\docs\搜索工具.txt"]);
    h.summon_after_copy("hello", 100);
    h.type_text("搜索");
    let expected = {
        // The entry is a prefix match; the searches match inside their names, the shorter display names first.
        vec!["搜索工具.txt", "用必应搜索", "用百度搜索", "用Google搜索"]
    };
    assert_eq!(h.picks(), expected);

    let s = ActionSettings {
        engines: vec![
            Engine::new("搜", "https://a.example/?q={q}", true).unwrap(),
            Engine::new("搜", "https://b.example/?q={q}", true).unwrap(),
        ],
        ..ActionSettings::default()
    };
    let mut h = H::new(s.clone(), &[]);
    h.summon_after_copy("x y", 100);
    h.type_text("搜");
    let urls: Vec<String> = h
        .s
        .view()
        .actions
        .iter()
        .map(|a| match &a.action {
            Action::Content(ContentAction::WebSearch(w)) => w.url().to_string(),
            other => panic!("{other:?}"),
        })
        .collect();
    let Offer::Query { searched, .. } =
        offer(&Context { attached: Some(&Attached::Text("x y".into())), typed: "搜", window: None }, &s)
    else {
        panic!("a query")
    };
    let offered: Vec<String> = searched
        .iter()
        .map(|c| match c {
            ContentAction::WebSearch(w) => w.url().to_string(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(urls, offered, "a tie keeps the offer order");
    assert_eq!(urls.len(), 2);
}

#[test]
fn chip_label_of_text_is_its_first_non_blank_line_cut_at_16() {
    assert_eq!(chip::label(&Attachment::text("hello".into())), "hello");
    assert_eq!(chip::label(&Attachment::text("\n  \n  first line\nsecond".into())), "first line");
    assert_eq!(chip::label(&Attachment::text("一二三四五六七八九十一二三四五六七".into())), "一二三四五六七八九十一二三四五六…");
    assert_eq!(chip::label(&Attachment::text("0123456789abcdef".into())), "0123456789abcdef", "16 fit");
}

#[test]
fn chip_label_of_files_is_the_first_name_and_the_count() {
    assert_eq!(chip::label(&Attachment::Files(vec![r"D:\工程 A&B".into()])), "工程 A&B");
    assert_eq!(chip::label(&Attachment::Files(vec![r"D:\a\one.txt".into(), r"D:\b".into(), r"E:\".into()])), "one.txt 等 3 项");
    assert_eq!(chip::label(&Attachment::Files(vec![r"E:\".into()])), r"E:\");
    let long = format!(r"C:\{}.txt", "n".repeat(40));
    assert_eq!(chip::label(&Attachment::Files(vec![long])).chars().count(), 25, "24 characters and the ellipsis");
}

#[test]
fn chip_label_is_one_line() {
    let l = chip::label(&Attachment::text("tab\there\u{0}\u{200B}x".into()));
    assert!(!l.chars().any(char::is_control), "{l:?}");
    assert_eq!(chip::one_line("a\tb\r\nc"), "a b c");
}

/// Neither the attachment nor a copy prints its content in `Debug`.
#[test]
fn debug_prints_no_content() {
    let c = copied("secret-ish", 7);
    let pasted = Event::Pasted(PastedPaths(vec![r"D:\secret-ish".into(), r"D:".into()]));
    let brought = Event::LastCopy(copied("secret-ish", 7));
    let printed =
        format!("{c:?} {:?} {:?} {pasted:?} {brought:?}", c.content, Attachment::Files(vec![r"D:\secret-ish".into()]));
    assert!(!printed.contains("secret-ish"), "{printed}");
    assert!(printed.contains("PastedPaths(2)"), "{printed}");
}
