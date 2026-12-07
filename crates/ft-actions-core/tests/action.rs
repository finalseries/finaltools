//! What a result row runs, as the launcher and the system crate share it (REQ-304, REQ-306).

use ft_actions_core::action::Action;
use ft_actions_core::content::{Attached, Context};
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
fn every_content_action_opens_a_window_of_its_own() {
    for c in after(r"D:\资料").into_iter().chain(after("github.com")) {
        assert!(Action::Content(c.clone()).opens_window(), "{c:?}");
    }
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
