//! Rules the code owner gave on 2026-12-04 for terms the spec uses without defining. Each test pins one rule
//! through the matcher, and through the search where the order is part of the rule.

use ft_launcher_core::matcher::{Form, Matcher, DETERMINED};
use ft_launcher_core::name::IndexedName;
use ft_launcher_core::text::Query;

/// The form and the uncommon-reading count of the best match of `q` on `name`.
fn form(q: &str, name: &str) -> Option<(Form, u16)> {
    Matcher::new().match_name(&Query::parse(q).unwrap(), &IndexedName::new(name), DETERMINED).map(|m| (m.form, m.alt))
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

/// Readings the standard spelling writes with `u` (ju, qu, xu, yu) match `u` as before and nothing else.
#[test]
fn readings_written_with_u_are_unchanged() {
    for (name, ok, other) in [("居", "ju", "jv"), ("去", "qu", "qv"), ("需", "xu", "xv"), ("鱼", "yu", "yv")] {
        assert!(form(ok, name).is_some_and(|(f, _)| f == Form::Readings), "{ok} on {name}");
        assert_eq!(form(other, name), None, "{other} on {name}");
    }
}
