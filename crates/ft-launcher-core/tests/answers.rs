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

/// Readings the standard spelling writes with `u` (ju, qu, xu, yu) match `u` as before and nothing else.
#[test]
fn readings_written_with_u_are_unchanged() {
    for (name, ok, other) in [("居", "ju", "jv"), ("去", "qu", "qv"), ("需", "xu", "xv"), ("鱼", "yu", "yv")] {
        assert!(form(ok, name).is_some_and(|(f, _)| f == Form::Readings), "{ok} on {name}");
        assert_eq!(form(other, name), None, "{other} on {name}");
    }
}
