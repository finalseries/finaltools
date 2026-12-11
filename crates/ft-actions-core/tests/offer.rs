//! Which content actions appear, and where (REQ-301 to REQ-303, REQ-309, REQ-323, REQ-331, REQ-332, K-06 to
//! K-08, K-12, K-19, K-20, K-25).

use ft_actions_core::content::{Attached, Context, FileKind, FileRef, FrontWindow, ItemKind, Rule, TextForm, Unread, WindowKind};
use ft_actions_core::offer::{named_actions, offer, ContentAction, Offer, StartAt};
use ft_actions_core::recognize::PathForm;
use ft_actions_core::registry::{ContentKind, Named};
use ft_actions_core::search::{Engine, SEARCH_TEXT_LIMIT};
use ft_actions_core::settings::ActionSettings;

/// A content action as its accessors read it.
#[derive(Clone, Debug, PartialEq)]
enum A {
    OpenUrl(String),
    GoToPath(String, PathForm),
    WebSearch { engine: String, url: String },
    CopyPath(Option<String>),
    OpenInTerminal(Option<String>),
}

fn view(action: &ContentAction) -> A {
    match action {
        ContentAction::OpenUrl(a) => A::OpenUrl(a.address().into()),
        ContentAction::GoToPath(a) => A::GoToPath(a.text().into(), a.form()),
        ContentAction::WebSearch(a) => A::WebSearch { engine: a.engine().into(), url: a.url().into() },
        ContentAction::CopyPath(a) => A::CopyPath(a.text().ok().map(Into::into)),
        ContentAction::OpenInTerminal(a) => A::OpenInTerminal(match a.at() {
            Ok(StartAt::Folder(f)) => Some(f.clone()),
            Ok(StartAt::Item(i)) => panic!("a known kind is offered its folder, not the item {}", i.len()),
            Err(_) => None,
        }),
    }
}

#[derive(Debug, PartialEq)]
enum O {
    Idle(Vec<A>),
    Attached(Vec<A>),
    Query { searched: Vec<A>, after: Vec<A> },
}

fn views(list: &[ContentAction]) -> Vec<A> {
    list.iter().map(view).collect()
}

fn show(cx: &Context, settings: &ActionSettings) -> O {
    match offer(cx, settings) {
        Offer::Idle(list) => O::Idle(views(&list)),
        Offer::Attached(list) => O::Attached(views(&list)),
        Offer::Query { searched, after } => O::Query { searched: views(&searched), after: views(&after) },
    }
}

/// The actions listed after the name matches for typed text with nothing attached.
fn after(typed: &str, settings: &ActionSettings) -> Vec<ContentAction> {
    match offer(&cx(None, typed, None), settings) {
        Offer::Query { after, .. } => after,
        other => panic!("{other:?}"),
    }
}

fn cx<'a>(attached: Option<&'a Attached>, typed: &'a str, window: Option<&'a FrontWindow>) -> Context<'a> {
    Context { attached, typed, window }
}

fn folder(path: &str) -> FileRef {
    FileRef { path: path.into(), kind: ItemKind::Folder }
}

fn file(path: &str) -> FileRef {
    FileRef { path: path.into(), kind: ItemKind::File }
}

fn explorer(folder: Option<&str>) -> FrontWindow {
    FrontWindow { program: "explorer.exe".into(), kind: WindowKind::FileManager { folder: folder.map(Into::into).ok_or(Unread::NoPath) } }
}

fn editor() -> FrontWindow {
    FrontWindow { program: "notepad.exe".into(), kind: WindowKind::Other }
}

/// The three default engines' actions for a text that encodes as `encoded`, in list order (REQ-322, REQ-323).
fn searches(encoded: &str) -> Vec<A> {
    [
        ("必应", "https://www.bing.com/search?q="),
        ("Google", "https://www.google.com/search?q="),
        ("百度", "https://www.baidu.com/s?wd="),
    ]
    .into_iter()
    .map(|(engine, prefix)| A::WebSearch { engine: engine.into(), url: format!("{prefix}{encoded}") })
    .collect()
}

fn on(path: &str) -> Vec<A> {
    vec![A::CopyPath(Some(path.into())), A::OpenInTerminal(Some(path.into()))]
}

/// REQ-309 in every combination of attachment, typed text and front window.
#[test]
fn req_309_which_content_the_rules_look_at() {
    let text = Attached::Text("example.com".into());
    let files = Attached::Files(vec![folder(r"D:\资料")]);
    let window = explorer(Some(r"E:\窗口"));
    let typed = r"D:\x";

    let typed_after: Vec<A> =
        std::iter::once(A::GoToPath(typed.into(), PathForm::Drive)).chain(searches("D%3A%5Cx")).collect();
    let on_text: Vec<A> =
        std::iter::once(A::OpenUrl("https://example.com".into())).chain(searches("example.com")).collect();
    let on_files = on(r"D:\资料");
    let on_window = on(r"E:\窗口");

    let cases = [
        // Nothing attached: typed text is the text; window rules hold.
        (None, "", None, O::Idle(vec![])),
        (None, "", Some(&window), O::Idle(on_window.clone())),
        (None, typed, None, O::Query { searched: vec![], after: typed_after.clone() }),
        (None, typed, Some(&window), O::Query { searched: on_window.clone(), after: typed_after.clone() }),
        // Attached text: only it is the text; window rules do not hold.
        (Some(&text), "", None, O::Attached(on_text.clone())),
        (Some(&text), "", Some(&window), O::Attached(on_text.clone())),
        (Some(&text), typed, None, O::Query { searched: on_text.clone(), after: vec![] }),
        (Some(&text), typed, Some(&window), O::Query { searched: on_text.clone(), after: vec![] }),
        // Attached files: no text rule and no window rule holds.
        (Some(&files), "", None, O::Attached(on_files.clone())),
        (Some(&files), "", Some(&window), O::Attached(on_files.clone())),
        (Some(&files), typed, None, O::Query { searched: on_files.clone(), after: vec![] }),
        (Some(&files), typed, Some(&window), O::Query { searched: on_files.clone(), after: vec![] }),
    ];
    let settings = ActionSettings::default();
    for (i, (attached, typed, window, expected)) in cases.into_iter().enumerate() {
        assert_eq!(show(&cx(attached, typed, window), &settings), expected, "case {i}");
    }
}

/// An empty list of attached files is nothing attached: the pinned and recent zones and the typed text's
/// actions still show.
#[test]
fn req_302_an_empty_file_list_is_nothing_attached() {
    let none = Attached::Files(vec![]);
    let window = explorer(Some(r"E:\窗口"));
    let settings = ActionSettings::default();
    for (typed, window) in [("", None), ("", Some(&window)), ("example.com", None), ("example.com", Some(&window))] {
        assert_eq!(
            show(&cx(Some(&none), typed, window), &settings),
            show(&cx(None, typed, window), &settings),
            "{typed:?} {window:?}"
        );
    }
    let url = Rule::Text { chars: 1..=usize::MAX, form: TextForm::Url };
    assert!(url.holds(&cx(Some(&none), "example.com", None)));
}

#[test]
fn req_309_rules_hold_on_the_content_the_precedence_picks() {
    let url = Rule::Text { chars: 1..=usize::MAX, form: TextForm::Url };
    let any_file = Rule::Files { count: 1..=usize::MAX, kind: FileKind::Any, extensions: &[] };
    let file_manager = Rule::Window { file_manager: true, programs: &[] };
    let text = Attached::Text("not a url".into());
    let files = Attached::Files(vec![file(r"D:\a.txt")]);
    let window = explorer(None);

    assert!(url.holds(&cx(None, "example.com", None)));
    assert!(!url.holds(&cx(Some(&text), "example.com", None)), "attached text replaces the typed text");
    assert!(!url.holds(&cx(Some(&files), "example.com", None)), "attached files silence text rules");
    assert!(any_file.holds(&cx(Some(&files), "", None)));
    assert!(file_manager.holds(&cx(None, "anything", Some(&window))));
    assert!(!file_manager.holds(&cx(Some(&text), "", Some(&window))), "window rules need nothing attached");
    assert!(!file_manager.holds(&cx(Some(&files), "", Some(&window))));
}

#[test]
fn spec_2_2_file_and_window_conditions() {
    let docs = Rule::Files { count: 1..=2, kind: FileKind::Files, extensions: &["txt", "MD"] };
    let folders = Rule::Files { count: 1..=1, kind: FileKind::Folders, extensions: &[] };
    let notepad = Rule::Window { file_manager: false, programs: &["Notepad.exe"] };
    let holds = |rule: &Rule, items: Vec<FileRef>| rule.holds(&cx(Some(&Attached::Files(items)), "", None));

    assert!(holds(&docs, vec![file(r"D:\a.TXT"), file(r"D:\b.md")]), "extensions ignore case");
    assert!(!holds(&docs, vec![file(r"D:\a.txt"), file(r"D:\b.rs")]), "every item must hold");
    assert!(!holds(&docs, vec![file(r"D:\a.txt"), file(r"D:\b.txt"), file(r"D:\c.txt")]), "at most two");
    assert!(!holds(&docs, vec![file(r"D:\noext")]));
    assert!(!holds(&docs, vec![folder(r"D:\x.txt")]), "files only");
    assert!(!holds(&docs, vec![]), "at least one");
    assert!(holds(&folders, vec![folder(r"D:\x")]));
    assert!(!holds(&folders, vec![file(r"D:\x")]));

    assert!(notepad.holds(&cx(None, "", Some(&editor()))), "program names ignore case");
    assert!(!notepad.holds(&cx(None, "", Some(&explorer(None)))));
    assert!(!notepad.holds(&cx(None, "", None)));

    let short = Rule::Text { chars: 2..=3, form: TextForm::Any };
    assert!(short.holds(&cx(None, " 中文 ", None)), "counted in characters after trimming");
    assert!(!short.holds(&cx(None, "a", None)));
    assert!(!short.holds(&cx(None, "abcd", None)));
}

#[test]
fn k06_k07_k08_recognition_in_section_two_before_web_search() {
    let settings = ActionSettings::default();
    assert_eq!(view(&after("github.com/rust-lang", &settings)[0]), A::OpenUrl("https://github.com/rust-lang".into()));
    for typed in ["3.14", "v1.2", "hello world.com"] {
        let kinds: Vec<ContentKind> = after(typed, &settings).iter().map(ContentAction::kind).collect();
        assert_eq!(kinds, [ContentKind::WebSearch; 3], "{typed:?}");
    }
    // K-08: recognition looks only at the text, so `readme.txt` gets open URL whatever the catalog holds; the
    // caller lists it after the name matches, where the catalog entry ranks.
    let readme = views(&after("readme.txt", &settings));
    assert_eq!(readme[0], A::OpenUrl("https://readme.txt".into()));
    assert_eq!(readme[1..], searches("readme.txt"));
}

#[test]
fn req_301_whitespace_alone_is_an_empty_input() {
    let settings = ActionSettings::default();
    assert_eq!(show(&cx(None, " \t ", None), &settings), O::Idle(vec![]));
    let window = explorer(Some(r"D:\资料"));
    assert_eq!(show(&cx(None, "  ", Some(&window)), &settings), O::Idle(on(r"D:\资料")));
}

#[test]
fn k12_attached_text_is_searched_and_found_by_engine_name() {
    let settings = ActionSettings::default();
    let hello = Attached::Text("hello".into());
    assert_eq!(show(&cx(Some(&hello), "", None), &settings), O::Attached(searches("hello")));
    let Offer::Query { searched, after } = offer(&cx(Some(&hello), "bing", None), &settings) else { panic!() };
    assert_eq!(views(&searched), searches("hello"));
    assert_eq!(after, []);
    let names: Vec<String> = searched[0].names().into_iter().map(|n| n.into_owned()).collect();
    assert_eq!(searched[0].display(), "用必应搜索");
    assert_eq!(names[0], "用必应搜索");
    for name in ["必应", "bing", "网页搜索", "Web Search", "網頁搜尋"] {
        assert!(names.contains(&name.to_owned()), "{name}: {names:?}");
    }
}

/// The lookup name of each default engine is its host without `www.` and the top-level domain, so `com` and
/// `www` find none of them (the operator's decision of 2026-12-07).
#[test]
fn k12_the_default_engines_lookup_names() {
    let searched = after("hello", &ActionSettings::default());
    let names: Vec<Vec<String>> =
        searched.iter().map(|a| a.names().into_iter().map(|n| n.into_owned()).collect()).collect();
    let lookups: Vec<&str> = names.iter().map(|n| n[2].as_str()).collect();
    assert_eq!(lookups, ["bing", "google", "baidu"]);
    for (action, names) in searched.iter().zip(&names) {
        for typed in ["com", "www", ".com", "www."] {
            assert!(
                names.iter().all(|n| !n.to_lowercase().contains(typed)),
                "{}: {typed:?} is part of {names:?}",
                action.display()
            );
        }
    }
}

#[test]
fn k19_k20_window_actions_only_on_a_file_manager() {
    let settings = ActionSettings::default();
    let shown = explorer(Some(r"D:\资料"));
    assert_eq!(show(&cx(None, "", Some(&shown)), &settings), O::Idle(on(r"D:\资料")));
    let O::Query { searched, .. } = show(&cx(None, "复制路径", Some(&shown)), &settings) else { panic!() };
    assert_eq!(searched, on(r"D:\资料"));

    let editor = editor();
    assert_eq!(show(&cx(None, "", Some(&editor)), &settings), O::Idle(vec![]));
    let Offer::Query { searched, after } = offer(&cx(None, "复制路径", Some(&editor)), &settings) else { panic!() };
    assert_eq!(searched, []);
    assert!(after.iter().all(|a| a.kind() == ContentKind::WebSearch));
}

#[test]
fn req_331_a_file_manager_place_with_no_path_still_offers_and_fails_later() {
    let virtual_place = explorer(None);
    assert_eq!(
        show(&cx(None, "", Some(&virtual_place)), &ActionSettings::default()),
        O::Idle(vec![A::CopyPath(None), A::OpenInTerminal(None)])
    );
}

#[test]
fn req_331_332_attached_files() {
    let settings = ActionSettings::default();
    let cases = [
        (vec![folder(r"D:\工程 A&B")], on(r"D:\工程 A&B")),
        (
            vec![file(r"D:\资料\周报.txt")],
            vec![A::CopyPath(Some(r"D:\资料\周报.txt".into())), A::OpenInTerminal(Some(r"D:\资料".into()))],
        ),
        (vec![file(r"D:\x.txt")], vec![A::CopyPath(Some(r"D:\x.txt".into())), A::OpenInTerminal(Some(r"D:\".into()))]),
        (
            vec![file(r"\\host\share\f.txt")],
            vec![A::CopyPath(Some(r"\\host\share\f.txt".into())), A::OpenInTerminal(Some(r"\\host\share".into()))],
        ),
        // Several: one path per line, and no terminal.
        (vec![file(r"D:\a.txt"), folder(r"E:\b")], vec![A::CopyPath(Some("D:\\a.txt\r\nE:\\b".into()))]),
    ];
    for (items, expected) in cases {
        let attached = Attached::Files(items.clone());
        assert_eq!(show(&cx(Some(&attached), "", None), &settings), O::Attached(expected), "{items:?}");
    }
}

#[test]
fn req_323_the_text_limit() {
    let settings = ActionSettings::default();
    let kinds = |text: String| match offer(&cx(Some(&Attached::Text(text)), "", None), &settings) {
        Offer::Attached(list) => list.iter().filter(|a| a.kind() == ContentKind::WebSearch).count(),
        other => panic!("{other:?}"),
    };
    assert_eq!(kinds("中".repeat(SEARCH_TEXT_LIMIT)), 3);
    assert_eq!(kinds(format!("  {}\n", "中".repeat(SEARCH_TEXT_LIMIT))), 3, "white space at the ends is trimmed");
    assert_eq!(kinds("中".repeat(SEARCH_TEXT_LIMIT + 1)), 0);
    assert_eq!(kinds(" \n ".into()), 0);
}

const _: () = assert!(SEARCH_TEXT_LIMIT >= 2_000, "REQ-323 asks for at least 2,000 characters");

#[test]
fn req_323_one_action_per_enabled_engine_in_list_order() {
    let settings = ActionSettings {
        engines: vec![
            Engine::new("B", "https://b.example/?q={q}", true).unwrap(),
            Engine::new("Off", "https://off.example/?q={q}", false).unwrap(),
            Engine::new("A", "https://a.example/find/{q}", true).unwrap(),
        ],
        ..ActionSettings::default()
    };
    let list = after("x y", &settings);
    assert_eq!(
        views(&list),
        [
            A::WebSearch { engine: "B".into(), url: "https://b.example/?q=x%20y".into() },
            A::WebSearch { engine: "A".into(), url: "https://a.example/find/x%20y".into() },
        ]
    );
    assert_eq!(list[1].display(), "用A搜索");

    // REQ-324: `..` would leave A's path, so only B searches it.
    let engines: Vec<String> = after("..", &settings).iter().map(|a| a.display().into_owned()).collect();
    assert_eq!(engines, ["用B搜索"]);
}

#[test]
fn spec_2_8_switched_off_actions_appear_nowhere() {
    let mut settings = ActionSettings::default();
    settings.disabled.insert(ContentKind::OpenUrl.into());
    settings.disabled.insert(ContentKind::OpenInTerminal.into());
    assert_eq!(views(&after("example.com", &settings)), searches("example.com"));
    let window = explorer(Some(r"D:\x"));
    assert_eq!(show(&cx(None, "", Some(&window)), &settings), O::Idle(vec![A::CopyPath(Some(r"D:\x".into()))]));

    settings.disabled.insert(ContentKind::WebSearch.into());
    assert_eq!(show(&cx(None, "hello", None), &settings), O::Query { searched: vec![], after: vec![] });
}

#[test]
fn k25_a_switched_off_named_action_is_not_offered() {
    let all: Vec<Named> = named_actions(&ActionSettings::default()).map(|r| r.action).collect();
    assert_eq!(all.len(), 10);
    let mut settings = ActionSettings::default();
    settings.disabled.insert(Named::ShutDown.into());
    let left: Vec<Named> = named_actions(&settings).map(|r| r.action).collect();
    assert_eq!(left, all.into_iter().filter(|a| *a != Named::ShutDown).collect::<Vec<_>>());
    assert!(named_actions(&settings).all(|r| !r.names.contains(&"关机")));
}

#[test]
fn content_actions_are_found_by_their_names() {
    let settings = ActionSettings::default();
    let window = explorer(None);
    let Offer::Idle(on_window) = offer(&cx(None, "", Some(&window)), &settings) else { panic!() };
    let url = after("x.com", &settings).remove(0);
    let path = after(r"D:\x", &settings).remove(0);
    let cases = [
        (&url, "打开网址", "Open URL", "開啟網址"),
        (&path, "前往路径", "Go to Path", "前往路徑"),
        (&on_window[0], "复制路径", "Copy Path", "複製路徑"),
        (&on_window[1], "在终端打开", "Open in Terminal", "在終端機開啟"),
    ];
    for (action, display, english, traditional) in cases {
        assert_eq!(action.display(), display);
        let names = action.names();
        for name in [display, english, traditional] {
            assert!(names.iter().any(|n| n == name), "{display}: {name}");
        }
    }
}

fn unknown(path: &str) -> FileRef {
    FileRef { path: path.into(), kind: ItemKind::Unknown }
}

/// Spec 2.2: an item whose kind is not read yet satisfies "any" and neither "files" nor "folders".
#[test]
fn unknown_items_satisfy_any_only() {
    let files = Attached::Files(vec![unknown(r"D:\x")]);
    let c = cx(Some(&files), "", None);
    let rule = |kind| Rule::Files { count: 1..=1, kind, extensions: &[] };
    assert!(rule(FileKind::Any).holds(&c));
    assert!(!rule(FileKind::Files).holds(&c));
    assert!(!rule(FileKind::Folders).holds(&c));
}

/// The launcher attaches pasted or copied items without reading their kind: the terminal starts at the item,
/// whose kind is read when it runs.
#[test]
fn req_332_unknown_item_offers_terminal_on_the_item() {
    let files = Attached::Files(vec![unknown(r"D:\工程 A&B")]);
    let Offer::Attached(list) = offer(&cx(Some(&files), "", None), &ActionSettings::default()) else { panic!("attached") };
    let [ContentAction::CopyPath(copy), ContentAction::OpenInTerminal(term)] = list.as_slice() else { panic!("{list:?}") };
    assert_eq!(copy.text(), Ok(r"D:\工程 A&B"));
    assert_eq!(term.at(), Ok(&StartAt::Item(r"D:\工程 A&B".into())));
}

#[test]
fn req_332_two_items_offer_copy_path_only() {
    let files = Attached::Files(vec![unknown(r"D:\a.txt"), unknown(r"E:\b")]);
    let Offer::Attached(list) = offer(&cx(Some(&files), "", None), &ActionSettings::default()) else { panic!("attached") };
    let [ContentAction::CopyPath(copy)] = list.as_slice() else { panic!("{list:?}") };
    assert_eq!(copy.text(), Ok("D:\\a.txt\r\nE:\\b"));
}

/// The terminal row carries the terminal setting it was offered with.
#[test]
fn req_332_the_terminal_row_carries_the_setting() {
    let settings = ActionSettings::default();
    let shown = explorer(Some(r"D:\资料"));
    let Offer::Idle(list) = offer(&cx(None, "", Some(&shown)), &settings) else { panic!("idle") };
    let Some(ContentAction::OpenInTerminal(term)) = list.get(1) else { panic!("{list:?}") };
    assert_eq!(term.terminal(), &settings.terminal);
}
