//! The forms through which a query matches a name, one per requirement, and the combinations no
//! requirement states, which do not match. design.md holds the same table.

use ft_launcher_core::matcher::{Form, Matcher, Tier, DETERMINED};
use ft_launcher_core::name::IndexedName;
use ft_launcher_core::text::Query;

fn found(name: &str, q: &str) -> Option<(Form, Tier, bool)> {
    Matcher::new()
        .match_name(&Query::parse(q).unwrap(), &IndexedName::new(name), DETERMINED)
        .map(|m| (m.form, m.tier, m.whole_non_literal))
}

#[test]
fn stated_forms_match() {
    use Form::*;
    use Tier::*;
    let kept: &[(&str, &str, Form, Tier, bool)] = &[
        // REQ-42, REQ-41, REQ-48, REQ-49
        ("Edge", "edge", Literal, Exact, false),
        ("Google Chrome", "chrome", Literal, Inner, false),
        ("Google Chrome", "googlechrome", Literal, Prefix, true),
        ("Visual Studio Code", "studio c", Literal, Inner, false),
        ("Notepad++", "notepad++", Literal, Exact, false),
        ("网易云音乐", "易云", Literal, Inner, false),
        // REQ-43
        ("Visual Studio Code", "vsc", WordInitials, InitialsFromStart, false),
        ("Visual Studio Code", "vs", WordInitials, InitialsFromStart, false),
        ("Foo (Beta) Bar", "fbb", WordInitials, InitialsFromStart, false),
        // REQ-44, REQ-47
        ("微信", "weixin", Readings, Prefix, true),
        ("微信", "weix", Readings, Prefix, false),
        ("网易云音乐", "wangyiyunyinle", Readings, Prefix, true),
        ("腾讯 会议", "tengxunhuiyi", Readings, Prefix, true),
        // REQ-45
        ("微信", "wx", ReadingInitials, Prefix, false),
        ("网易云音乐", "wyy", ReadingInitials, Prefix, false),
        // REQ-46
        ("QQ音乐", "qqyy", Mixed, Prefix, false),
        ("QQ音乐", "qqyinyue", Mixed, Prefix, true),
        ("QQ音乐 Player", "qqyyplayer", Mixed, Prefix, false),
        ("微信 PC版", "weixinpcban", Mixed, Prefix, true),
    ];
    for (name, q, form, tier, whole) in kept {
        assert_eq!(found(name, q), Some((*form, *tier, *whole)), "{q} on {name}");
    }
}

#[test]
fn combinations_no_requirement_states_do_not_match() {
    let removed: &[(&str, &str)] = &[
        // Literal text after word initials.
        ("Visual Code", "vcod"),
        ("Visual Studio Code", "vscode"),
        ("Visual Studio Code", "visualsc"),
        // A symbol as a word initial; initials that do not start at the beginning of N.
        ("+foo Bar", "+b"),
        ("+foo Bar", "+fb"),
        ("+foo Bar", "fb"),
        // Full readings and initials mixed inside one Han run.
        ("微信", "wxin"),
        ("网易云音乐", "wangyy"),
        ("网易云音乐", "wyiyun"),
        // A Han character as written together with readings.
        ("微信", "微x"),
        ("微信", "w信"),
        // A prefix of a mixed form, and English word initials inside a mixed form.
        ("QQ音乐", "qqy"),
        ("QQ音乐", "qqyin"),
        ("Visual Studio 代码", "vsdm"),
        // Initials or readings starting later in N.
        ("QQ音乐", "yy"),
        ("Visual Studio Code", "sc"),
        // Reordered input (REQ-50).
        ("微信", "xw"),
    ];
    for (name, q) in removed {
        assert_eq!(found(name, q), None, "{q} must not match {name}");
    }
}

#[test]
fn highlights_are_the_characters_used() {
    let hl = |name: &str, q: &str| {
        Matcher::new().match_name(&Query::parse(q).unwrap(), &IndexedName::new(name), DETERMINED).unwrap().highlights
    };
    assert_eq!(hl("Google Chrome", "e c"), vec![5, 7]);
    assert_eq!(hl("Foo (Beta) Bar", "fbb"), vec![0, 5, 11]);
    assert_eq!(hl("网易云音乐", "wangyiy"), vec![0, 1, 2]);
    assert_eq!(hl("QQ音乐 Player", "qqyyplayer"), (0..11).filter(|i| *i != 4).collect::<Vec<u32>>());
}
