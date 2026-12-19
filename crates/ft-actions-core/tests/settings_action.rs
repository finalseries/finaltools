//! 04-preferences' 设置 in 03's table: its row (its REQ-401 way 1, 03's REQ-305 and REQ-308), and the switch that
//! never turns it off (its SAFE-401) on every path through `actions.json`.

use ft_actions_core::registry::{Builtin, Named, NAMED};
use ft_actions_core::settings::{decode, encode, ActionSettings};

/// REQ-401's four names, the owner's four Traditional ones, a stable id, no power call and no confirm step.
#[test]
fn req_401_the_settings_row() {
    let row = Named::Settings.row();
    assert_eq!((row.action, row.id, row.display, row.confirm), (Named::Settings, "settings", "FinalTools 设置", false));
    for name in [
        "FinalTools 设置",
        "FinalTools Settings",
        "FinalTools 設置",
        "FinalTools 設定",
        "FinalTools 偏好设置",
        "FinalTools 偏好設置",
        "FinalTools 偏好設定",
        "FinalTools Preferences",
        "设置",
        "偏好设置",
        "Settings",
        "Preferences",
        "設定",
        "偏好設定",
        "設置",
        "偏好設置",
    ] {
        assert!(row.names.contains(&name), "设置 is found by {name}");
    }
    assert_eq!(row.english(), "FinalTools Settings");
    assert_eq!(Named::Settings.power(), None);
    assert_eq!(Named::from_id("settings"), Some(Named::Settings));
    assert_eq!(Builtin::from_id("settings"), Some(Builtin::Named(Named::Settings)));
    assert_eq!(NAMED.last().map(|r| r.action), Some(Named::Settings), "appended: the ten before it keep their place");
}

/// SAFE-401: a file that switches 设置 off loads with it on, and keeps every other switch.
#[test]
fn safe_401_decode_drops_settings_from_disabled() {
    let text = r#"{ "v": 1, "data": { "disabled": ["settings", "lock", "open-url"] } }"#;
    let s = decode(text).expect("a valid file");
    assert!(s.enabled(Named::Settings));
    assert!(!s.enabled(Named::Lock));
    assert!(!s.enabled(ft_actions_core::registry::ContentKind::OpenUrl));
    assert_eq!(s.disabled.len(), 2);
}

/// SAFE-401: settings that hold 设置 switched off are written without it; the rest are written.
#[test]
fn safe_401_encode_never_writes_settings() {
    let mut s = ActionSettings::default();
    s.disabled.insert(Named::Settings.into());
    s.disabled.insert(Named::Lock.into());
    let text = encode(&s);
    assert!(!text.contains("\"settings\""), "{text}");
    assert!(text.contains("\"lock\""), "{text}");
    let back = decode(&text).expect("its own text");
    assert!(back.enabled(Named::Settings) && !back.enabled(Named::Lock));
}

/// SAFE-401: `with_settings_on` takes 设置 out of `disabled` and changes nothing else.
#[test]
fn safe_401_with_settings_on() {
    let mut s = ActionSettings::default();
    s.disabled.insert(Named::Settings.into());
    s.disabled.insert(Named::ShutDown.into());
    let on = s.clone().with_settings_on();
    assert!(on.enabled(Named::Settings));
    assert!(!on.enabled(Named::ShutDown));
    assert_eq!(on.with_settings_on().disabled.len(), 1, "a second call changes nothing");
    assert_eq!(ActionSettings::default().with_settings_on(), ActionSettings::default());
}
