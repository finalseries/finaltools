//! The forms through which a query matches a name, one per requirement, and the combinations no
//! requirement states, which do not match. design.md holds the same table.

use ft_launcher_core::matcher::{Form, Matcher, Tier};
use ft_launcher_core::name::IndexedName;
use ft_launcher_core::text::Query;

fn found(name: &str, q: &str) -> Option<(Form, Tier)> {
    Matcher::new()
        .match_name(&Query::parse(q).unwrap(), &IndexedName::new(name))
        .map(|m| (m.form, m.tier))
}

#[test]
fn stated_forms_match() {
    use Form::*;
    use Tier::*;
    let kept: &[(&str, &str, Form, Tier)] = &[
        // REQ-42, REQ-41, REQ-48, REQ-49
        ("Edge", "edge", Literal, Exact),
        ("Google Chrome", "chrome", Literal, Inner),
        ("Google Chrome", "googlechrome", Literal, Prefix),
        ("Visual Studio Code", "studio c", Literal, Inner),
        ("Notepad++", "notepad++", Literal, Exact),
        ("网易云音乐", "易云", Literal, Inner),
        // REQ-43
        ("Visual Studio Code", "vsc", WordInitials, InitialsFromStart),
        ("Visual Studio Code", "vs", WordInitials, InitialsFromStart),
        ("Foo (Beta) Bar", "fbb", WordInitials, InitialsFromStart),
        ("CodeBlocks", "cb", WordInitials, InitialsFromStart),
        ("Visual Studio 2022", "vs2", WordInitials, InitialsFromStart),
        ("2048 Game", "2g", WordInitials, InitialsFromStart),
        // REQ-44, REQ-47
        ("微信", "weixin", Readings, Prefix),
        ("微信", "weix", Readings, Prefix),
        ("网易云音乐", "wangyiyunyinle", Readings, Prefix),
        ("腾讯 会议", "tengxunhuiyi", Readings, Prefix),
        ("绿色", "lvse", Readings, Prefix),
        ("绿色", "luse", Readings, Prefix),
        // REQ-45
        ("微信", "wx", ReadingInitials, Prefix),
        ("网易云音乐", "wyy", ReadingInitials, Prefix),
        // REQ-43 to REQ-45 passing over a symbol between the units used
        ("微信·网页版", "wxw", ReadingInitials, Prefix),
        ("微信·网页版", "weixinwang", Readings, Prefix),
        // REQ-46
        ("QQ音乐", "qqyy", Mixed, Prefix),
        ("QQ音乐", "qqyinyue", Mixed, Prefix),
        ("QQ音乐 Player", "qqyyplayer", Mixed, Prefix),
        ("微信 PC版", "weixinpcban", Mixed, Prefix),
        ("微信2", "wx2", Mixed, Prefix),
        ("微信2", "weixin2", Mixed, Prefix),
        // REQ-83 in the mixed form: punctuation, symbols and white space between two units passed over, or
        // typed whole as written (the fifteenth entry, answered on 2026-12-04: the present behaviour stays).
        ("Office·助手", "officezs", Mixed, Prefix),
        ("Office·助手", "office·zs", Mixed, Prefix),
        ("Office··助手", "office··zs", Mixed, Prefix),
        // The sixteenth entry, answered on 2026-12-04: the characters after the last unit left out whole, or
        // typed whole.
        ("QQ音乐!", "qqyy", Mixed, Prefix),
        ("QQ音乐!", "qqyy!", Mixed, Prefix),
        ("QQ音乐é", "qqyy", Mixed, Prefix),
    ];
    for (name, q, form, tier) in kept {
        assert_eq!(found(name, q), Some((*form, *tier)), "{q} on {name}");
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
        ("·微信", "wx"),
        // Initials or readings passing over a letter, a digit or a Han character.
        ("微信PC版", "wxb"),
        ("QQ音乐 Player", "qp"),
        ("Win10Pro", "wp"),
        // Upper case after upper case as a word start; more than the first digit of a digit word.
        ("XMLHttpRequest", "xh"),
        ("Visual Studio 2022", "vs20"),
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
        // A name that begins with white space or a symbol (REQ-82); the mixed form crossing a character that
        // is neither a unit nor punctuation, a symbol or white space (REQ-83).
        (" 微信", "wx"),
        ("·QQ音乐", "·qqyy"),
        ("QQ½音乐", "qq½yy"),
        ("Café音乐", "caféyy"),
        // A part of a run of marks between two units (the fifteenth entry) or of the characters after the last unit
        // (the sixteenth entry): each run is left out or typed whole.
        ("Office··助手", "office·zs"),
        ("QQ音乐!?", "qqyy!"),
        ("QQ音乐!?", "qqyy?"),
        // A prefix of a mixed form stays missing when N has characters after its last unit.
        ("QQ音乐!", "qqy"),
        // A character that only folds to an English letter is not one (the seventeenth entry): the Kelvin sign U+212A.
        ("\u{212A}elvin Tools", "kt"),
        ("\u{212A}音乐", "kyy"),
    ];
    for (name, q) in removed {
        assert_eq!(found(name, q), None, "{q} must not match {name}");
    }
}

#[test]
fn highlights_are_the_characters_used() {
    let hl = |name: &str, q: &str| {
        Matcher::new().match_name(&Query::parse(q).unwrap(), &IndexedName::new(name)).unwrap().highlights
    };
    assert_eq!(hl("Google Chrome", "e c"), vec![5, 7]);
    assert_eq!(hl("Foo (Beta) Bar", "fbb"), vec![0, 5, 11]);
    assert_eq!(hl("网易云音乐", "wangyiy"), vec![0, 1, 2]);
    assert_eq!(hl("QQ音乐 Player", "qqyyplayer"), (0..11).filter(|i| *i != 4).collect::<Vec<u32>>());
}

/// Character classes after REQ-41 folding, as the lead ruled on the third review (confirmed by the code owner
/// on 2026-12-04): English letters are `a` to `z`, digits `0` to `9`; initials and readings pass over punctuation,
/// symbols and white space only; anything else stops them, and a name that begins with it has no initials or
/// reading match. Literal matching is untouched.
#[test]
fn character_classes_after_folding() {
    let removed: &[(&str, &str)] = &[
        // A combining mark or a format character between two Han characters is not passed over.
        ("微\u{301}信", "wx"),
        ("微\u{301}信", "weixin"),
        ("微\u{200B}信", "wx"),
        ("微\u{200B}信", "weixin"),
        // A fraction is not a digit: it makes no word and is not passed over.
        ("Office ½ Tools", "o½t"),
        ("Office ½ Tools", "ot"),
        ("微信½", "wx½"),
        // Other numerals are not digits either.
        ("Tool ٣ Box", "t٣b"),
        ("Tool ① Box", "t①b"),
        // A letter of another script is not English: no mixed form for a name without English or digits.
        ("Ж音乐", "жyy"),
        ("Ж音乐", "жyinyue"),
        // A Latin letter with a diacritic is not English: it ends the initials.
        ("Café Tools", "ct"),
        // A name that begins with such a character has no initials or reading match.
        ("\u{200B}微信", "wx"),
        ("Ébène Tools", "ét"),
        ("½ Tools Box", "½tb"),
    ];
    for (name, q) in removed {
        assert_eq!(found(name, q), None, "{q} must not match {name:?}");
    }
    use Form::*;
    use Tier::*;
    let kept: &[(&str, &str, Form, Tier)] = &[
        // The same names still match their literal parts.
        ("微\u{301}信", "微\u{301}", Literal, Prefix),
        ("微\u{200B}信", "\u{200B}信", Literal, Inner),
        ("Office ½ Tools", "½ t", Literal, Inner),
        ("Office ½ Tools", "office", Literal, Prefix),
        ("微信½", "信½", Literal, Inner),
        ("Ж音乐", "ж音", Literal, Prefix),
        ("Café Tools", "caf", Literal, Prefix),
        ("Café Tools", "é t", Literal, Inner),
        // Punctuation, symbols and white space are still passed over: a middle dot, a hyphen, a low line, a
        // space and a full-width comma.
        ("微信·网页版", "wxw", ReadingInitials, Prefix),
        ("微信-网页版", "wxw", ReadingInitials, Prefix),
        ("微信_网页版", "wxw", ReadingInitials, Prefix),
        ("微信 网页版", "wxw", ReadingInitials, Prefix),
        ("微信，网页版", "wxw", ReadingInitials, Prefix),
        ("微信，网页版", "weixinwang", Readings, Prefix),
        ("Foo·Bar", "fb", WordInitials, InitialsFromStart),
        ("Foo-Bar", "fb", WordInitials, InitialsFromStart),
        ("Foo_Bar", "fb", WordInitials, InitialsFromStart),
        ("Foo Bar", "fb", WordInitials, InitialsFromStart),
        ("Foo，Bar", "fb", WordInitials, InitialsFromStart),
        // Full-width letters and digits fold to English letters and digits.
        ("Ｆｏｏ Ｂａｒ ２", "fb2", WordInitials, InitialsFromStart),
    ];
    for (name, q, form, tier) in kept {
        assert_eq!(found(name, q), Some((*form, *tier)), "{q} on {name:?}");
    }
}

/// REQ-51 in the mixed form: the row marks what Q used, every unit and each mark run typed as written; a mark
/// run passed over between two units is not marked, as initials and readings do not mark what they pass over.
#[test]
fn mixed_marks_only_what_the_query_used() {
    let marked = |name: &str, q: &str| -> Vec<u32> {
        let m = Matcher::new().match_name(&Query::parse(q).unwrap(), &IndexedName::new(name)).unwrap_or_else(|| panic!("{q} on {name}"));
        assert_eq!(m.form, Form::Mixed, "{q} on {name}");
        m.highlights
    };
    let all_but = |name: &str, skip: &[u32]| -> Vec<u32> { (0..name.chars().count() as u32).filter(|i| !skip.contains(i)).collect() };
    let cases: &[(&str, &str, &[u32])] = &[
        ("Office·助手", "officezs", &[6]),
        ("Office·助手", "office·zs", &[]),
        ("Office·助手", "officezhushou", &[6]),
        ("Office··助手", "officezs", &[6, 7]),
        ("Office··助手", "office··zs", &[]),
        ("微信·PC", "wxpc", &[2]),
        ("微信·PC", "weixin·pc", &[]),
        // Two gaps, each typed or passed over on its own.
        ("Office·助手·Pro", "officezspro", &[6, 9]),
        ("Office·助手·Pro", "office·zspro", &[9]),
        ("Office·助手·Pro", "officezs·pro", &[6]),
        ("Office·助手·Pro", "office·zs·pro", &[]),
    ];
    for (name, q, skip) in cases {
        assert_eq!(marked(name, q), all_but(name, skip), "{q} on {name}");
    }
}
