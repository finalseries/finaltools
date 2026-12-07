//! Which content actions appear, and where (REQ-301 to REQ-303, REQ-309, REQ-323, REQ-331, REQ-332, K-06 to
//! K-08, K-12, K-19, K-20, K-25).

use ft_actions_core::content::{Attached, Context, FileKind, FileRef, FrontWindow, Rule, TextForm, WindowKind};
use ft_actions_core::offer::{named_actions, offer, ContentAction, Offer};
use ft_actions_core::recognize::PathForm;
use ft_actions_core::registry::{ContentKind, Named};
use ft_actions_core::search::{Engine, SEARCH_TEXT_LIMIT};
use ft_actions_core::settings::ActionSettings;

fn cx<'a>(attached: Option<&'a Attached>, typed: &'a str, window: Option<&'a FrontWindow>) -> Context<'a> {
    Context { attached, typed, window }
}

fn folder(path: &str) -> FileRef {
    FileRef { path: path.into(), is_dir: true }
}

fn file(path: &str) -> FileRef {
    FileRef { path: path.into(), is_dir: false }
}

fn explorer(folder: Option<&str>) -> FrontWindow {
    FrontWindow { program: "explorer.exe".into(), kind: WindowKind::FileManager { folder: folder.map(Into::into) } }
}

fn editor() -> FrontWindow {
    FrontWindow { program: "notepad.exe".into(), kind: WindowKind::Other }
}

/// The three default engines' actions for a text that encodes as `encoded`, in list order (REQ-322, REQ-323).
fn searches(encoded: &str) -> Vec<ContentAction> {
    [
        ("必应", "www.bing.com", "https://www.bing.com/search?q="),
        ("Google", "www.google.com", "https://www.google.com/search?q="),
        ("百度", "www.baidu.com", "https://www.baidu.com/s?wd="),
    ]
    .into_iter()
    .map(|(engine, host, prefix)| ContentAction::WebSearch {
        engine: engine.into(),
        host: host.into(),
        url: format!("{prefix}{encoded}"),
    })
    .collect()
}

fn on(path: &str) -> [ContentAction; 2] {
    [ContentAction::CopyPath(Some(path.into())), ContentAction::OpenInTerminal(Some(path.into()))]
}

/// REQ-309 in every combination of attachment, typed text and front window.
#[test]
fn req_309_which_content_the_rules_look_at() {
    let text = Attached::Text("example.com".into());
    let files = Attached::Files(vec![folder(r"D:\资料")]);
    let window = explorer(Some(r"E:\窗口"));
    let typed = r"D:\x";

    let typed_after: Vec<ContentAction> =
        std::iter::once(ContentAction::GoToPath { text: typed.into(), form: PathForm::Drive })
            .chain(searches("D%3A%5Cx"))
            .collect();
    let on_text: Vec<ContentAction> =
        std::iter::once(ContentAction::OpenUrl("https://example.com".into())).chain(searches("example.com")).collect();
    let on_files = on(r"D:\资料").to_vec();
    let on_window = on(r"E:\窗口").to_vec();

    let cases = [
        // Nothing attached: typed text is the text; window rules hold.
        (None, "", None, Offer::Idle(vec![])),
        (None, "", Some(&window), Offer::Idle(on_window.clone())),
        (None, typed, None, Offer::Query { searched: vec![], after: typed_after.clone() }),
        (None, typed, Some(&window), Offer::Query { searched: on_window.clone(), after: typed_after.clone() }),
        // Attached text: only it is the text; window rules do not hold.
        (Some(&text), "", None, Offer::Attached(on_text.clone())),
        (Some(&text), "", Some(&window), Offer::Attached(on_text.clone())),
        (Some(&text), typed, None, Offer::Query { searched: on_text.clone(), after: vec![] }),
        (Some(&text), typed, Some(&window), Offer::Query { searched: on_text.clone(), after: vec![] }),
        // Attached files: no text rule and no window rule holds.
        (Some(&files), "", None, Offer::Attached(on_files.clone())),
        (Some(&files), "", Some(&window), Offer::Attached(on_files.clone())),
        (Some(&files), typed, None, Offer::Query { searched: on_files.clone(), after: vec![] }),
        (Some(&files), typed, Some(&window), Offer::Query { searched: on_files.clone(), after: vec![] }),
    ];
    let settings = ActionSettings::default();
    for (i, (attached, typed, window, expected)) in cases.into_iter().enumerate() {
        assert_eq!(offer(&cx(attached, typed, window), &settings), expected, "case {i}");
    }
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
    let after = |typed: &str| match offer(&cx(None, typed, None), &settings) {
        Offer::Query { after, .. } => after,
        other => panic!("{other:?}"),
    };
    assert_eq!(after("github.com/rust-lang")[0], ContentAction::OpenUrl("https://github.com/rust-lang".into()));
    for typed in ["3.14", "v1.2", "hello world.com"] {
        let kinds: Vec<ContentKind> = after(typed).iter().map(ContentAction::kind).collect();
        assert_eq!(kinds, [ContentKind::WebSearch; 3], "{typed:?}");
    }
    // K-08: recognition looks only at the text, so `readme.txt` gets open URL whatever the catalog holds; the
    // caller lists it after the name matches, where the catalog entry ranks.
    let readme = after("readme.txt");
    assert_eq!(readme[0], ContentAction::OpenUrl("https://readme.txt".into()));
    assert_eq!(readme[1..], searches("readme.txt"));
}

#[test]
fn req_301_whitespace_alone_is_an_empty_input() {
    let settings = ActionSettings::default();
    assert_eq!(offer(&cx(None, " \t ", None), &settings), Offer::Idle(vec![]));
    let window = explorer(Some(r"D:\资料"));
    assert_eq!(offer(&cx(None, "  ", Some(&window)), &settings), Offer::Idle(on(r"D:\资料").to_vec()));
}

#[test]
fn k12_attached_text_is_searched_and_found_by_engine_name() {
    let settings = ActionSettings::default();
    let hello = Attached::Text("hello".into());
    assert_eq!(offer(&cx(Some(&hello), "", None), &settings), Offer::Attached(searches("hello")));
    let Offer::Query { searched, after } = offer(&cx(Some(&hello), "bing", None), &settings) else { panic!() };
    assert_eq!(searched, searches("hello"));
    assert_eq!(after, []);
    let names: Vec<String> = searched[0].names().into_iter().map(|n| n.into_owned()).collect();
    assert_eq!(searched[0].display(), "用必应搜索");
    assert_eq!(names[0], "用必应搜索");
    for name in ["必应", "网页搜索", "Web Search", "網頁搜尋"] {
        assert!(names.contains(&name.to_owned()), "{name}: {names:?}");
    }
    assert!(names.iter().any(|n| n.contains("bing")), "{names:?}");
}

#[test]
fn k19_k20_window_actions_only_on_a_file_manager() {
    let settings = ActionSettings::default();
    let shown = explorer(Some(r"D:\资料"));
    assert_eq!(offer(&cx(None, "", Some(&shown)), &settings), Offer::Idle(on(r"D:\资料").to_vec()));
    let Offer::Query { searched, .. } = offer(&cx(None, "复制路径", Some(&shown)), &settings) else { panic!() };
    assert_eq!(searched, on(r"D:\资料"));

    let editor = editor();
    assert_eq!(offer(&cx(None, "", Some(&editor)), &settings), Offer::Idle(vec![]));
    let Offer::Query { searched, after } = offer(&cx(None, "复制路径", Some(&editor)), &settings) else { panic!() };
    assert_eq!(searched, []);
    assert!(after.iter().all(|a| a.kind() == ContentKind::WebSearch));
}

#[test]
fn req_331_a_file_manager_place_with_no_path_still_offers_and_fails_later() {
    let virtual_place = explorer(None);
    assert_eq!(
        offer(&cx(None, "", Some(&virtual_place)), &ActionSettings::default()),
        Offer::Idle(vec![ContentAction::CopyPath(None), ContentAction::OpenInTerminal(None)])
    );
}

#[test]
fn req_331_332_attached_files() {
    let settings = ActionSettings::default();
    let show = |items: Vec<FileRef>| offer(&cx(Some(&Attached::Files(items)), "", None), &settings);
    let cases = [
        (vec![folder(r"D:\工程 A&B")], on(r"D:\工程 A&B").to_vec()),
        (
            vec![file(r"D:\资料\周报.txt")],
            vec![
                ContentAction::CopyPath(Some(r"D:\资料\周报.txt".into())),
                ContentAction::OpenInTerminal(Some(r"D:\资料".into())),
            ],
        ),
        (
            vec![file(r"D:\x.txt")],
            vec![ContentAction::CopyPath(Some(r"D:\x.txt".into())), ContentAction::OpenInTerminal(Some(r"D:\".into()))],
        ),
        (
            vec![file(r"\\host\share\f.txt")],
            vec![
                ContentAction::CopyPath(Some(r"\\host\share\f.txt".into())),
                ContentAction::OpenInTerminal(Some(r"\\host\share".into())),
            ],
        ),
        // Several: one path per line, and no terminal.
        (
            vec![file(r"D:\a.txt"), folder(r"E:\b")],
            vec![ContentAction::CopyPath(Some("D:\\a.txt\r\nE:\\b".into()))],
        ),
    ];
    for (items, expected) in cases {
        assert_eq!(show(items.clone()), Offer::Attached(expected), "{items:?}");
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
    let Offer::Query { after, .. } = offer(&cx(None, "x y", None), &settings) else { panic!() };
    assert_eq!(
        after,
        [
            ContentAction::WebSearch { engine: "B".into(), host: "b.example".into(), url: "https://b.example/?q=x%20y".into() },
            ContentAction::WebSearch { engine: "A".into(), host: "a.example".into(), url: "https://a.example/find/x%20y".into() },
        ]
    );
    assert_eq!(after[1].display(), "用A搜索");

    // REQ-324: `..` would leave A's path, so only B searches it.
    let Offer::Query { after, .. } = offer(&cx(None, "..", None), &settings) else { panic!() };
    let engines: Vec<String> = after.iter().map(|a| a.display().into_owned()).collect();
    assert_eq!(engines, ["用B搜索"]);
}

#[test]
fn spec_2_8_switched_off_actions_appear_nowhere() {
    let mut settings = ActionSettings::default();
    settings.disabled.insert(ContentKind::OpenUrl.into());
    settings.disabled.insert(ContentKind::OpenInTerminal.into());
    let Offer::Query { after, .. } = offer(&cx(None, "example.com", None), &settings) else { panic!() };
    assert_eq!(after, searches("example.com"));
    let window = explorer(Some(r"D:\x"));
    assert_eq!(offer(&cx(None, "", Some(&window)), &settings), Offer::Idle(vec![ContentAction::CopyPath(Some(r"D:\x".into()))]));

    settings.disabled.insert(ContentKind::WebSearch.into());
    assert_eq!(offer(&cx(None, "hello", None), &settings), Offer::Query { searched: vec![], after: vec![] });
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
    let cases = [
        (ContentAction::OpenUrl("https://x.com".into()), "打开网址", "Open URL", "開啟網址"),
        (ContentAction::GoToPath { text: r"D:\x".into(), form: PathForm::Drive }, "前往路径", "Go to Path", "前往路徑"),
        (ContentAction::CopyPath(None), "复制路径", "Copy Path", "複製路徑"),
        (ContentAction::OpenInTerminal(None), "在终端打开", "Open in Terminal", "在終端機開啟"),
    ];
    for (action, display, english, traditional) in cases {
        assert_eq!(action.display(), display);
        let names = action.names();
        for name in [display, english, traditional] {
            assert!(names.iter().any(|n| n == name), "{display}: {name}");
        }
    }
}
