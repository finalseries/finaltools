//! What a result row runs, as the launcher and the system crate share it (REQ-304, REQ-306).

use ft_actions_core::action::Action;
use ft_actions_core::content::{Attached, Context, FileRef, ItemKind};
use ft_actions_core::offer::{offer, ContentAction, Offer};
use ft_actions_core::settings::ActionSettings;

fn after(typed: &str) -> Vec<ContentAction> {
    match offer(&Context { attached: None, typed, window: None }, &ActionSettings::default()) {
        Offer::Query { after, .. } => after,
        other => panic!("{typed:?}: {other:?}"),
    }
}

#[test]
fn an_action_shows_the_name_of_its_content_action() {
    let names: Vec<String> = after("github.com").into_iter().map(|c| Action::Content(c).display().into_owned()).collect();
    assert_eq!(names, ["打开网址", "用必应搜索", "用Google搜索", "用百度搜索"]);
}

/// Every action of PR 2 hands its target to another window: the browser or the file manager.
#[test]
fn content_actions_but_copy_path_open_a_window() {
    for c in after(r"D:\资料").into_iter().chain(after("github.com")) {
        assert!(Action::Content(c.clone()).opens_window(), "{c:?}");
    }
}

/// REQ-306: copy path opens no window, so the focus goes back to the window in front at summon; open in terminal
/// starts a window of its own.
#[test]
fn copy_path_opens_no_window() {
    let files = Attached::Files(vec![FileRef { path: r"D:\x".into(), kind: ItemKind::Unknown }]);
    let Offer::Attached(list) = offer(&Context { attached: Some(&files), typed: "", window: None }, &ActionSettings::default()) else {
        panic!("attached")
    };
    let opens: Vec<(String, bool)> = list.into_iter().map(|c| (c.display().into_owned(), Action::Content(c).opens_window())).collect();
    assert_eq!(opens, [("复制路径".to_owned(), false), ("在终端打开".to_owned(), true)]);
}

/// Amendment 8: a web search exposes the text it searches, trimmed, which is the attached text when there is one.
#[test]
fn a_web_search_exposes_the_text_it_searches() {
    let typed: Vec<String> = after("  a&b #1 中文 ")
        .into_iter()
        .filter_map(|c| match c {
            ContentAction::WebSearch(s) => Some(s.query().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(typed, ["a&b #1 中文"; 3]);
    let attached = Attached::Text(" hello ".into());
    let Offer::Query { searched, .. } = offer(&Context { attached: Some(&attached), typed: "bing", window: None }, &ActionSettings::default())
    else {
        panic!("a query with attached text");
    };
    let queries: Vec<&str> = searched
        .iter()
        .filter_map(|c| match c {
            ContentAction::WebSearch(s) => Some(s.query()),
            _ => None,
        })
        .collect();
    assert_eq!(queries, ["hello"; 3]);
}

/// REQ-306: a named action opens no window of its own, so the focus goes back to the window in front at summon; only
/// screenshot hands over to the system's snipping tool, a window of its own (REQ-336).
#[test]
fn named_actions_open_no_window() {
    use ft_actions_core::registry::{Named, NAMED};
    for row in &NAMED {
        let a = Action::Named(row.action);
        assert_eq!(a.opens_window(), row.action == Named::Screenshot, "{:?}", row.action);
        assert_eq!(a.display(), row.display, "the row shows the display name");
    }
}

/// REQ-312 to REQ-314: exactly lock, sleep, sign out, restart and shut down reach the system's power calls; clear
/// usage history and the four tools do not.
#[test]
fn only_the_five_have_power() {
    use ft_actions_core::action::Power;
    use ft_actions_core::registry::Named;
    let expected = [
        (Named::Lock, Some(Power::Lock)),
        (Named::Sleep, Some(Power::Sleep)),
        (Named::SignOut, Some(Power::SignOut)),
        (Named::Restart, Some(Power::Restart)),
        (Named::ShutDown, Some(Power::ShutDown)),
        (Named::ClearUsageHistory, None),
        (Named::WindowInfo, None),
        (Named::ClipboardHistory, None),
        (Named::Screenshot, None),
        (Named::ColorPicker, None),
    ];
    for (n, p) in expected {
        assert_eq!(n.power(), p, "{n:?}");
    }
}

/// Sign out, restart and shut down end the session; lock and sleep come back to it.
#[test]
fn only_three_end_the_session() {
    use ft_actions_core::action::Power;
    let ending: Vec<Power> =
        [Power::Lock, Power::Sleep, Power::SignOut, Power::Restart, Power::ShutDown].into_iter().filter(|p| p.ends_session()).collect();
    assert_eq!(ending, [Power::SignOut, Power::Restart, Power::ShutDown]);
}

/// Every action that ends the session confirms first (REQ-311): a power action without a confirm step comes back
/// to the session.
#[test]
fn every_session_ending_action_confirms_first() {
    use ft_actions_core::registry::NAMED;
    for row in &NAMED {
        if row.action.power().is_some_and(|p| p.ends_session()) {
            assert!(row.confirm, "{:?}", row.action);
        }
    }
}

/// The second line of a named row matched through its display name: its English name.
#[test]
fn every_named_action_has_an_english_name() {
    use ft_actions_core::registry::Named;
    let english: Vec<&str> = [Named::Lock, Named::Sleep, Named::SignOut, Named::Restart, Named::ShutDown, Named::ClearUsageHistory]
        .into_iter()
        .map(|n| n.row().english())
        .collect();
    assert_eq!(english, ["Lock Screen", "Sleep", "Sign Out", "Restart", "Shutdown", "Clear History"]);
}
