//! `clipboard.json` (REQ-297, plan 1.2): the settings as the data folder keeps them.

use ft_clip_core::settings::{decode, encode, ClipSettings, LoadError, Setting, TakeMode, MB};
use ft_common::summon::Hotkey;

#[test]
fn req_297_every_setting_survives_the_file() {
    let s = ClipSettings {
        record: false,
        hotkey: Hotkey { ctrl: true, alt: false, shift: true, win: false, virtual_key: 0x48 },
        max_items: 10_000,
        retention_days: 1,
        text_limit: 4 * MB,
        image_limit: 1,
        image_total: 8_192 * MB,
        file_list_limit: 1_000,
        default_take: TakeMode::CopyOnly,
    };
    assert_eq!(decode(&encode(&s)), Ok(s));
    assert_eq!(decode(&encode(&ClipSettings::default())), Ok(ClipSettings::default()));
}

#[test]
fn req_297_a_setting_the_file_leaves_out_has_its_default() {
    let s = decode(r#"{ "v": 1, "data": { "max_items": 50 } }"#).unwrap();
    assert_eq!(s, ClipSettings { max_items: 50, ..ClipSettings::default() });
    assert_eq!(decode(r#"{ "v": 1, "data": {} }"#), Ok(ClipSettings::default()));
}

#[test]
fn req_297_a_value_out_of_its_range_makes_the_file_unusable() {
    assert_eq!(decode(r#"{ "v": 1, "data": { "max_items": 0 } }"#), Err(LoadError::OutOfRange(Setting::MaxItems)));
    assert_eq!(decode(r#"{ "v": 1, "data": { "retention_days": 3651 } }"#), Err(LoadError::OutOfRange(Setting::RetentionDays)));
    let over = format!(r#"{{ "v": 1, "data": {{ "text_limit": {} }} }}"#, 4 * MB + 1);
    assert_eq!(decode(&over), Err(LoadError::OutOfRange(Setting::TextLimit)));
}

#[test]
fn req_297_a_file_of_another_format_or_not_json_is_not_used() {
    assert_eq!(decode(r#"{ "v": 2, "data": {} }"#), Err(LoadError::Version(2)));
    assert_eq!(decode("not json"), Err(LoadError::Unreadable));
    assert_eq!(decode(r#"{ "v": 1, "data": { "max_items": "many" } }"#), Err(LoadError::Unreadable));
}
