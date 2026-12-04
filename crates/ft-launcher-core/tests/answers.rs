//! Rules the code owner gave on 2026-12-04 for terms the spec uses without defining. Each test pins one rule
//! through the matcher, and through the search where the order is part of the rule.

use std::collections::HashSet;

use ft_launcher_core::catalog::{CatalogBuilder, RawItem, RawTarget, ScanOutcome, SourceId};
use ft_launcher_core::matcher::{Form, Matcher, Tier};
use ft_launcher_core::name::IndexedName;
use ft_launcher_core::search::{search, SearchSet};
use ft_launcher_core::text::Query;
use ft_launcher_core::user::UserData;

/// The form and the uncommon-reading count of the best match of `q` on `name`.
fn form(q: &str, name: &str) -> Option<(Form, u16)> {
    Matcher::new().match_name(&Query::parse(q).unwrap(), &IndexedName::new(name)).map(|m| (m.form, m.alt))
}

/// A `ü` in a reading may be typed as `v`, as `u` or as `ü`, in full readings and in their prefixes.
#[test]
fn u_umlaut_is_typed_as_v_or_u() {
    for q in ["lv", "lu", "lü", "lvs", "lus", "lvse", "luse", "lüse"] {
        assert_eq!(form(q, "绿色"), Some((Form::Readings, 0)), "{q} on 绿色: through the common reading lü");
    }
    for q in ["nv", "nu", "nü", "nvr", "nur", "nvren", "nuren"] {
        assert_eq!(form(q, "女人"), Some((Form::Readings, 0)), "{q} on 女人");
    }
    // Inside a syllable as well: lüe.
    for q in ["lve", "lue", "lüe"] {
        assert!(form(q, "略").is_some_and(|(f, _)| f == Form::Readings), "{q} on 略");
    }
    // Reading initials and other letters are unchanged.
    assert_eq!(form("ls", "绿色"), Some((Form::ReadingInitials, 0)));
    assert_eq!(form("ln", "绿色"), None);
    assert_eq!(form("le", "绿色"), None);
}

/// The English word starts of `name`, as the characters that start them.
fn word_starts(name: &str) -> String {
    let n = IndexedName::new(name);
    let shown: Vec<char> = name.chars().collect();
    n.chars.iter().filter(|c| c.word_start).map(|c| shown[c.src as usize]).collect()
}

/// Inside one run of letters and digits, lower case to upper case starts a word, and so does a change
/// between a letter and a digit either way; upper case to upper case does not.
#[test]
fn case_and_letter_digit_changes_start_words() {
    assert_eq!(word_starts("CodeBlocks"), "CB");
    assert_eq!(word_starts("PowerShell"), "PS");
    assert_eq!(word_starts("iPhone"), "iP");
    assert_eq!(word_starts("XMLHttpRequest"), "XR");
    assert_eq!(word_starts("CBS"), "C");
    assert_eq!(word_starts("Win10Pro"), "W1P");
    assert_eq!(word_starts("a1b2"), "a1b2");
    assert_eq!(word_starts("Visual Studio Code"), "VSC");
    assert_eq!(form("cb", "CodeBlocks"), Some((Form::WordInitials, 0)));
    assert_eq!(form("ps", "PowerShell"), Some((Form::WordInitials, 0)));
    assert_eq!(form("xr", "XMLHttpRequest"), Some((Form::WordInitials, 0)));
    assert_eq!(form("xh", "XMLHttpRequest"), None, "upper case after upper case starts no word");
}

/// A run of digits is a word: its first digit is its initial (REQ-43), and a mixed form (REQ-46) gives it
/// as written.
#[test]
fn a_digit_run_is_a_word() {
    assert_eq!(word_starts("Visual Studio 2022"), "VS2");
    assert_eq!(form("vs2", "Visual Studio 2022"), Some((Form::WordInitials, 0)));
    assert_eq!(form("vs", "Visual Studio 2022"), Some((Form::WordInitials, 0)));
    assert_eq!(form("vs20", "Visual Studio 2022"), None, "only the first digit is the initial");
    assert_eq!(form("o3", "Office 365"), Some((Form::WordInitials, 0)));
    assert_eq!(form("w1p", "Win10Pro"), Some((Form::WordInitials, 0)));
    assert_eq!(form("wp", "Win10Pro"), None, "the digit word's initial is not skipped");
    assert_eq!(form("2g", "2048 Game"), Some((Form::WordInitials, 0)), "a name may start with a digit word");
    // Mixed forms: the digits as written, the Han run as full readings or as reading initials.
    assert_eq!(form("weixin2", "微信2"), Some((Form::Mixed, 0)));
    assert_eq!(form("wx2", "微信2"), Some((Form::Mixed, 0)));
    assert_eq!(form("wx2", "微信 2"), Some((Form::Mixed, 0)));
    assert_eq!(form("qq2026yy", "QQ2026音乐"), Some((Form::Mixed, 0)));
    assert_eq!(form("wx", "微信2"), Some((Form::ReadingInitials, 0)), "reading initials stop at the digits");
}

/// A match through initials or readings passes over symbols and white space between the units it uses, and
/// never over a letter, a digit or a Han character. It still starts at the beginning of the name, and a
/// symbol typed in the query is literal.
#[test]
fn initials_and_readings_pass_over_symbols_only() {
    assert_eq!(form("wxw", "微信·网页版"), Some((Form::ReadingInitials, 0)));
    assert_eq!(form("wxwyb", "微信·网页版"), Some((Form::ReadingInitials, 0)));
    assert_eq!(form("weixinwang", "微信·网页版"), Some((Form::Readings, 0)));
    assert_eq!(form("wxw", "微信-网页版"), Some((Form::ReadingInitials, 0)));
    assert_eq!(form("wxw", "微信_网页版"), Some((Form::ReadingInitials, 0)));
    assert_eq!(form("wxw", "微信 · 网页版"), Some((Form::ReadingInitials, 0)));
    let m = Matcher::new().match_name(&Query::parse("wxw").unwrap(), &IndexedName::new("微信·网页版")).unwrap();
    assert_eq!(m.highlights, vec![0, 1, 3], "the symbol passed over is not marked");
    // Never over a letter, a digit or a Han character.
    assert_eq!(form("wxb", "微信PC版"), None);
    assert_eq!(form("wxh", "微信2号"), None);
    assert_eq!(form("qp", "QQ音乐 Player"), None);
    assert_eq!(form("vsc", "Visual Studio 代码 Code"), None);
    // Words separated by symbols, as before.
    assert_eq!(form("fb", "Foo-Bar"), Some((Form::WordInitials, 0)));
    assert_eq!(form("fbb", "Foo (Beta) Bar"), Some((Form::WordInitials, 0)));
    // The start rule is unchanged: a name that begins with a symbol is not reached by skipping it.
    assert_eq!(form("wx", "·微信"), None);
    assert_eq!(form("fb", "+foo Bar"), None);
    // A symbol in the query is literal.
    assert_eq!(form("微信·网", "微信·网页版"), Some((Form::Literal, 0)));
    assert_eq!(form("wx·w", "微信·网页版"), None);
}

/// The REQ-55 level each name reaches for `q`, and the order of the names, through the search.
fn ranked(names: &[&str], q: &str) -> Vec<(String, u8)> {
    let items = names
        .iter()
        .enumerate()
        .map(|(i, n)| RawItem {
            source: SourceId::StartMenuUser,
            file: Some(format!("C:\\Menu\\{i}.lnk")),
            display_name: n.to_string(),
            target: RawTarget::File { path: format!("C:\\Apps\\{i}\\a.exe"), arguments: String::new(), working_dir: String::new() },
        })
        .collect();
    let mut b = CatalogBuilder::new();
    b.apply(SourceId::StartMenuUser, ScanOutcome::Ok(items));
    let set = SearchSet::new(&b.build(), &UserData::default(), &HashSet::new());
    search(&Query::parse(q).unwrap(), &set, &Default::default(), true, &mut Matcher::new())
        .into_iter()
        .map(|h| (h.entry.name.display.to_string(), h.class))
        .collect()
}

/// A query that equals the whole name only after removing spaces, or only through readings, is at the
/// prefix level (1), not the exact level (0).
#[test]
fn a_whole_name_through_removed_spaces_or_readings_is_a_prefix_match() {
    assert_eq!(ranked(&["Goo gle Chrome"], "googlechrome"), vec![("Goo gle Chrome".into(), 1)]);
    assert_eq!(ranked(&["微信"], "weixin"), vec![("微信".into(), 1)]);
    assert_eq!(ranked(&["QQ音乐"], "qqyinyue"), vec![("QQ音乐".into(), 1)]);
    // Only the name typed as written is exact, and it comes first.
    assert_eq!(ranked(&["微信", "weixin"], "weixin"), vec![("weixin".into(), 0), ("微信".into(), 1)]);
    // Two prefix matches are ordered by the later keys: the shorter name first.
    assert_eq!(
        ranked(&["Goo gle Chrome", "googlechromes"], "googlechrome"),
        vec![("googlechromes".into(), 1), ("Goo gle Chrome".into(), 1)]
    );
}

/// Readings the standard spelling writes with `u` (ju, qu, xu, yu) match `u` as before and nothing else.
#[test]
fn readings_written_with_u_are_unchanged() {
    for (name, ok, other) in [("居", "ju", "jv"), ("去", "qu", "qv"), ("需", "xu", "xv"), ("鱼", "yu", "yv")] {
        assert!(form(ok, name).is_some_and(|(f, _)| f == Form::Readings), "{ok} on {name}");
        assert_eq!(form(other, name), None, "{other} on {name}");
    }
}

/// REQ-82: a name that starts with white space, punctuation or a symbol has no match through initials or
/// readings, the mixed form included; a literal match still finds it.
#[test]
fn a_name_that_starts_with_white_space_or_a_symbol_has_no_initials_or_readings_match() {
    let none: &[(&str, &str)] = &[
        (" 微信", "wx"),
        (" 微信", "weixin"),
        ("\u{3000}微信", "wx"),
        (" Visual Studio Code", "vsc"),
        (" QQ音乐", "qqyy"),
        (" QQ音乐", "qqyinyue"),
        ("·QQ音乐", "qqyy"),
        ("·QQ音乐", "·qqyy"),
        ("+QQ音乐", "+qqyy"),
    ];
    for (name, q) in none {
        assert_eq!(form(q, name), None, "{q} on {name:?}");
    }
    assert_eq!(form("微信", " 微信"), Some((Form::Literal, 0)));
    assert_eq!(form("qq音乐", "·QQ音乐"), Some((Form::Literal, 0)));
}

/// REQ-83 in the mixed form (REQ-46 is one of the initials and readings forms): punctuation, symbols and
/// white space between two of the units it uses are passed over, and any other character stops it.
#[test]
fn the_mixed_form_passes_over_symbols_between_units_and_stops_at_anything_else() {
    let kept: &[(&str, &str)] = &[
        ("Office·助手", "officezs"),
        ("Office·助手", "officezhushou"),
        ("Office-助手", "officezs"),
        ("Office，助手", "officezs"),
        ("QQ音乐·Player", "qqyyplayer"),
        ("QQ音乐 · Player", "qqyinyueplayer"),
        ("微信·PC", "wxpc"),
        ("微信（PC）版", "wxpcb"),
    ];
    for (name, q) in kept {
        assert_eq!(form(q, name), Some((Form::Mixed, 0)), "{q} on {name:?}");
    }
    let none: &[(&str, &str)] = &[
        // A number that is not 0 to 9, a Latin letter with a diacritic, a combining mark, a format character.
        ("QQ½音乐", "qqyy"),
        ("QQ½音乐", "qq½yy"),
        ("Café音乐", "caféyy"),
        ("Café音乐", "cafyy"),
        ("Café音乐", "cafeyy"),
        ("QQ\u{301}音乐", "qq\u{301}yy"),
        ("QQ\u{200B}音乐", "qq\u{200B}yy"),
        ("QQ\u{200B}音乐", "qqyy"),
    ];
    for (name, q) in none {
        let f = form(q, name).map(|f| f.0);
        assert!(f.is_none() || f == Some(Form::Literal), "{q} on {name:?}: {f:?}");
    }
}

/// REQ-83 names the characters passed over: general categories P, S and Z, and the White_Space property.
/// Every Unicode scalar value that is neither Han nor an English letter or digit as written (the seventeenth entry) is
/// passed over by word initials exactly when it is one of them (`ab` on `ax?by`, which no literal match finds).
#[test]
fn exactly_punctuation_symbols_separators_and_white_space_are_passed_over() {
    use unicode_general_category::get_general_category;
    let mut checked = 0u32;
    let mut m = Matcher::new();
    let q = Query::parse("ab").unwrap();
    for c in (0..=0x10FFFFu32).filter_map(char::from_u32) {
        if c.is_ascii_alphanumeric() || ft_launcher_core::text::full_width_to_ascii(c) != c {
            continue;
        }
        let name = IndexedName::new(&format!("ax{c}by"));
        if name.chars.iter().any(|ch| ch.is_han()) {
            continue;
        }
        let cat = get_general_category(c).abbreviation();
        let listed = matches!(cat.as_bytes()[0], b'P' | b'S' | b'Z') || c.is_whitespace();
        let passed = m.match_name(&q, &name).is_some_and(|x| x.form == Form::WordInitials);
        assert_eq!(passed, listed, "U+{:04X} ({cat})", c as u32);
        checked += 1;
    }
    assert!(checked > 1_000_000, "{checked}");
}

/// The best match of `q` on `name` when it is through the mixed form: its tier and highlights.
fn mixed(q: &str, name: &str) -> Option<(Tier, Vec<u32>)> {
    Matcher::new()
        .match_name(&Query::parse(q).unwrap(), &IndexedName::new(name))
        .filter(|m| m.form == Form::Mixed)
        .map(|m| (m.tier, m.highlights))
}

/// The fifteenth entry, answered on 2026-12-04: the present behaviour stays. In the mixed form a run of punctuation and
/// symbols between two units is passed over or typed whole as written; separate runs each on their own; a
/// part of one run is neither. Anything else between two units stops the match, typed or not (REQ-83).
#[test]
fn gap_15_a_run_of_marks_between_units_is_passed_over_or_typed_whole() {
    let kept: &[(&str, &str)] = &[
        ("Office·助手", "officezs"),
        ("Office·助手", "office·zs"),
        ("Office··助手", "officezs"),
        ("Office··助手", "office··zs"),
        ("Office · 助手", "office·zs"),
        ("Office·助手·Pro", "officezspro"),
        ("Office·助手·Pro", "office·zspro"),
        ("Office·助手·Pro", "officezs·pro"),
        ("Office·助手·Pro", "office·zs·pro"),
    ];
    for (name, q) in kept {
        assert_eq!(mixed(q, name).map(|m| m.0), Some(Tier::Prefix), "{q} on {name}");
    }
    let none: &[(&str, &str)] = &[
        ("Office··助手", "office·zs"),
        ("Office·-助手", "office-zs"),
        ("Office·-助手", "office·zs"),
        ("QQ½音乐", "qqyy"),
        ("QQ½音乐", "qq½yy"),
    ];
    for (name, q) in none {
        assert_eq!(mixed(q, name), None, "{q} on {name}");
    }
}

/// The sixteenth entry, answered on 2026-12-04: the characters of N after its last unit, whatever their class,
/// may be left out of Q, and typing them as written still matches; they are one run, left out or typed whole
/// (the lead's ruling). Such a match is at the prefix level (REQ-86) and marks only what Q used (REQ-51). A
/// prefix of the mixed form is still not a match.
#[test]
fn gap_16_the_characters_after_the_last_unit_may_be_left_out_whole() {
    let used = |n: u32| (0..n).collect::<Vec<u32>>();
    let kept: &[(&str, &str, Vec<u32>)] = &[
        ("QQ音乐!", "qqyy", used(4)),
        ("QQ音乐!", "qqyinyue", used(4)),
        ("QQ音乐!", "qqyy!", used(5)),
        ("QQ音乐é", "qqyy", used(4)),
        ("QQ音乐é", "qqyyé", used(5)),
        ("QQ音乐 ②", "qqyy", used(4)),
        ("QQ音乐 ②", "qqyy②", vec![0, 1, 2, 3, 5]),
        ("QQ音乐!?", "qqyy", used(4)),
        ("QQ音乐!?", "qqyy!?", used(6)),
        ("音乐QQ½", "yyqq", used(4)),
        ("Office·助手!", "office·zs", used(9)),
        ("Office·助手!", "officezs!", vec![0, 1, 2, 3, 4, 5, 7, 8, 9]),
    ];
    for (name, q, marks) in kept {
        assert_eq!(mixed(q, name), Some((Tier::Prefix, marks.clone())), "{q} on {name}");
    }
    let none: &[(&str, &str)] = &[
        ("QQ音乐!?", "qqyy!"),
        ("QQ音乐!?", "qqyy?"),
        ("QQ音乐!", "qqy"),
        ("QQ音乐!", "qqyin"),
        ("QQ音乐é", "qqyye"),
    ];
    for (name, q) in none {
        assert_eq!(mixed(q, name), None, "{q} on {name}");
    }
}

/// The seventeenth entry, answered on 2026-12-04: an English letter is `A` to `Z`, `a` to `z` or one of their
/// full-width forms, judged on the character as written in N. The Kelvin sign and the long s are Other
/// characters: they start no word and stop a match (REQ-81 to REQ-83). Literal matching and the query's
/// folding are unchanged.
#[test]
fn gap_17_english_letters_are_a_to_z_and_their_full_width_forms_as_written() {
    use ft_launcher_core::name::Class;
    let class = |c: char| IndexedName::new(&c.to_string()).chars[0].class.clone();
    for c in ['A', 'Z', 'a', 'z', '\u{FF21}', '\u{FF3A}', '\u{FF41}', '\u{FF5A}'] {
        assert_eq!(class(c), Class::English, "U+{:04X}", c as u32);
    }
    for c in ['\u{212A}', '\u{017F}', '\u{0130}', 'é'] {
        assert_eq!(class(c), Class::Other, "U+{:04X}", c as u32);
    }
    let none: &[(&str, &str)] = &[
        ("\u{212A}elvin Tools", "kt"),
        ("\u{212A}音乐", "kyy"),
        ("\u{212A}音乐", "\u{212A}yy"),
        ("Tool\u{212A}it", "tk"),
        ("QQ\u{212A}音乐", "qqkyy"),
        ("\u{017F}tar Tools", "st"),
    ];
    for (name, q) in none {
        assert_eq!(form(q, name), None, "{q} on {name}");
    }
    let kept: &[(&str, &str, Form)] = &[
        // Full-width letters are English letters.
        ("Ｖｉｓｕａｌ Ｓｔｕｄｉｏ", "vs", Form::WordInitials),
        ("\u{FF31}\u{FF31}音乐", "qqyy", Form::Mixed),
        // Literal matching folds both sides as before: the Kelvin sign is `k`, the long s stays itself.
        ("\u{212A}elvin Tools", "kelvin", Form::Literal),
        ("\u{212A}elvin Tools", "\u{212A}elvin", Form::Literal),
        ("\u{017F}tar Tools", "\u{017F}tar", Form::Literal),
        // A Kelvin sign typed in Q is a `k`.
        ("Kelvin Tools", "\u{212A}t", Form::WordInitials),
    ];
    for (name, q, f) in kept {
        assert_eq!(form(q, name).map(|x| x.0), Some(*f), "{q} on {name}");
    }
    assert_eq!(form("star", "\u{017F}tar Tools"), None);
}
