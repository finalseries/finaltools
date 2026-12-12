//! The four settings groups, each kept in its own file in the data folder with its own decoder and encoder.
//!
//! A file that a group's [`decode`] refuses makes that group start from its defaults; the other groups are not
//! affected (REQ-408, SAFE-403). 02's and 03's decoders are used unchanged. 01's adds the ranges of D5: the pinned
//! and recent limits 1 to 50, and only the six retentions of REQ-409. A hotkey's form is never judged here: a stored
//! hotkey of a bad form loads with the rest of its group and is not registered ([`crate::hotkey`]).

use std::ops::RangeInclusive;

use ft_actions_core::settings::{self as actions, ActionSettings};
use ft_clip_core::settings::{self as clip, ClipSettings};
use ft_launcher_core::persist::{decode_settings, encode_settings, LoadError, SETTINGS_FILE};
use ft_launcher_core::settings::{InputRetention, Settings};

use crate::prefs::{self, Prefs};

/// A settings group, one file each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// 01's `settings.json`.
    Launcher,
    /// 02's `clipboard.json`.
    Clipboard,
    /// 03's `actions.json`.
    Actions,
    /// This module's `preferences.json`.
    Preferences,
}

impl Group {
    /// In the order notices name them.
    pub const ALL: [Group; 4] = [Group::Launcher, Group::Clipboard, Group::Actions, Group::Preferences];

    /// The group's file in the data folder.
    pub fn file(self) -> &'static str {
        match self {
            Group::Launcher => SETTINGS_FILE,
            Group::Clipboard => clip::FILE,
            Group::Actions => actions::FILE,
            Group::Preferences => prefs::FILE,
        }
    }
}

/// What a startup notice can name: a settings group, or `userdata.json`, which is data, not a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    Group(Group),
    UserData,
}

/// One group's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Launcher(Settings),
    Clipboard(ClipSettings),
    Actions(ActionSettings),
    Preferences(Prefs),
}

impl Value {
    pub fn group(&self) -> Group {
        match self {
            Value::Launcher(_) => Group::Launcher,
            Value::Clipboard(_) => Group::Clipboard,
            Value::Actions(_) => Group::Actions,
            Value::Preferences(_) => Group::Preferences,
        }
    }

    pub fn default_for(g: Group) -> Value {
        match g {
            Group::Launcher => Value::Launcher(Settings::default()),
            Group::Clipboard => Value::Clipboard(ClipSettings::default()),
            Group::Actions => Value::Actions(ActionSettings::default()),
            Group::Preferences => Value::Preferences(Prefs::default()),
        }
    }

    /// The file's text, from each module's own encoder.
    pub fn encode(&self) -> String {
        match self {
            Value::Launcher(s) => encode_settings(s),
            Value::Clipboard(c) => clip::encode(c),
            Value::Actions(a) => actions::encode(a),
            Value::Preferences(p) => prefs::encode(p),
        }
    }

    /// The same JSON on one line: compact output has no whitespace between tokens, and a tab or line break inside a
    /// string is escaped, so the line holds neither. [`decode`] reads it back to the same value.
    pub fn compact(&self) -> String {
        let v: serde_json::Value = serde_json::from_str(&self.encode()).expect("each module's encoder writes JSON");
        v.to_string()
    }
}

/// Why a group's file cannot be used; the group then starts from its defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not UTF-8, not JSON, or not the expected shape.
    Unreadable,
    /// Written by a newer format this build does not know.
    Version(u32),
    /// A value outside what the setting may hold.
    Invalid(Field),
}

/// The setting whose value was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    PinnedLimit,
    RecentsLimit,
    InputRetention,
    /// One of 02's ranges.
    Clipboard(clip::Setting),
    /// A value 03's decoder refuses: a bring-in time, or an engine.
    Actions,
    Accent,
    /// More command hotkeys than [`prefs::COMMAND_HOTKEY_CAP`].
    CommandHotkeysFull,
    CommandTarget { index: usize },
    NoSummon { index: usize },
    DisabledEntry { index: usize },
}

/// D5: 01's pinned limit.
pub const PINNED_LIMIT: RangeInclusive<u16> = 1..=50;
/// D5: 01's recents limit.
pub const RECENTS_LIMIT: RangeInclusive<u16> = 1..=50;
/// D5 and REQ-409: 立即清空, 30 秒, 1 分钟, 5 分钟, 10 分钟, 从不清空.
pub const RETENTION: [InputRetention; 6] = [
    InputRetention::Immediately,
    InputRetention::After { seconds: 30 },
    InputRetention::After { seconds: 60 },
    InputRetention::After { seconds: 300 },
    InputRetention::After { seconds: 600 },
    InputRetention::Never,
];

/// A group's settings from its file's text.
pub fn decode(g: Group, text: &str) -> Result<Value, Refused> {
    match g {
        Group::Launcher => decode_launcher(text).map(Value::Launcher),
        Group::Clipboard => clip::decode(text).map(Value::Clipboard).map_err(|e| match e {
            clip::LoadError::Unreadable => Refused::Unreadable,
            clip::LoadError::Version(v) => Refused::Version(v),
            clip::LoadError::OutOfRange(s) => Refused::Invalid(Field::Clipboard(s)),
        }),
        Group::Actions => actions::decode(text).map(Value::Actions).map_err(|e| match e {
            actions::LoadError::Unreadable => Refused::Unreadable,
            actions::LoadError::Version(v) => Refused::Version(v),
            actions::LoadError::BringIn(_) | actions::LoadError::Engine { .. } => Refused::Invalid(Field::Actions),
        }),
        Group::Preferences => prefs::decode(text).map(Value::Preferences),
    }
}

/// A group's settings from its file's bytes: bytes that are not UTF-8 are [`Refused::Unreadable`].
pub fn decode_bytes(g: Group, bytes: &[u8]) -> Result<Value, Refused> {
    let text = std::str::from_utf8(bytes).map_err(|_| Refused::Unreadable)?;
    decode(g, text)
}

/// 01's decoder, then D5's ranges.
fn decode_launcher(text: &str) -> Result<Settings, Refused> {
    let s = decode_settings(text).map_err(|e| match e {
        LoadError::Unreadable => Refused::Unreadable,
        LoadError::Version(v) => Refused::Version(v),
    })?;
    if !PINNED_LIMIT.contains(&s.pinned_limit) {
        return Err(Refused::Invalid(Field::PinnedLimit));
    }
    if !RECENTS_LIMIT.contains(&s.recents_limit) {
        return Err(Refused::Invalid(Field::RecentsLimit));
    }
    if !RETENTION.contains(&s.input_retention) {
        return Err(Refused::Invalid(Field::InputRetention));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ft_common::summon::Hotkey;

    fn launcher(s: &Settings) -> Result<Value, Refused> {
        decode(Group::Launcher, &encode_settings(s))
    }

    #[test]
    fn launcher_resets() {
        let base = Settings::default();
        for (what, s, field) in [
            ("pinned 0", Settings { pinned_limit: 0, ..base.clone() }, Field::PinnedLimit),
            ("pinned 51", Settings { pinned_limit: 51, ..base.clone() }, Field::PinnedLimit),
            ("recents 0", Settings { recents_limit: 0, ..base.clone() }, Field::RecentsLimit),
            ("recents 60", Settings { recents_limit: 60, ..base.clone() }, Field::RecentsLimit),
            ("retention 120", Settings { input_retention: InputRetention::After { seconds: 120 }, ..base.clone() }, Field::InputRetention),
        ] {
            assert!(decode_settings(&encode_settings(&s)).is_ok(), "{what}: 01's own decoder loads it");
            assert_eq!(launcher(&s), Err(Refused::Invalid(field)), "{what}: the group resets");
        }
        for n in [1, 50] {
            let s = Settings { pinned_limit: n, recents_limit: n, ..base.clone() };
            assert_eq!(launcher(&s), Ok(Value::Launcher(s.clone())), "limits {n}");
        }
        for r in RETENTION {
            let s = Settings { input_retention: r, ..base.clone() };
            assert_eq!(launcher(&s), Ok(Value::Launcher(s.clone())), "{r:?}");
        }
        // A bad-form hotkey loads with the rest of its group.
        for vk in [0x4B, 0x7B, 0x1FF] {
            let s = Settings { hotkey: Hotkey { ctrl: false, alt: false, shift: false, win: false, virtual_key: vk }, pinned_limit: 20, ..base.clone() };
            assert_eq!(launcher(&s), Ok(Value::Launcher(s.clone())), "{vk:#x}");
        }
        assert_eq!(decode(Group::Launcher, r#"{ "v": 2, "data": {} }"#), Err(Refused::Version(2)));
        assert_eq!(decode(Group::Launcher, "{ broken"), Err(Refused::Unreadable));
    }

    /// For fixed texts, the clipboard and actions groups decode exactly as 02's and 03's own decoders do.
    #[test]
    fn clipboard_and_actions_decode_unchanged() {
        let clip_texts = [
            // Fable 1's file: a bare-key hotkey and wide limits, all inside 02's ranges.
            r#"{ "v": 1, "data": { "hotkey": { "ctrl": false, "alt": false, "shift": false, "win": false, "virtual_key": 19 },
                "retention_days": 365, "max_items": 5000 } }"#,
            r#"{ "v": 2, "data": {} }"#,
            r#"{ "v": 1, "data": { "max_items": 0 } }"#,
            "{ broken",
        ];
        for t in clip_texts {
            let own = clip::decode(t);
            let ours = decode(Group::Clipboard, t);
            match (own, ours) {
                (Ok(a), Ok(Value::Clipboard(b))) => assert_eq!(a, b, "{t}"),
                (Err(clip::LoadError::Unreadable), Err(Refused::Unreadable)) => {}
                (Err(clip::LoadError::Version(a)), Err(Refused::Version(b))) => assert_eq!(a, b),
                (Err(clip::LoadError::OutOfRange(a)), Err(Refused::Invalid(Field::Clipboard(b)))) => assert_eq!(a, b),
                (a, b) => panic!("{t}: {a:?} against {b:?}"),
            }
        }
        let actions_texts = [
            r#"{ "v": 1, "data": { "terminal": "custom", "custom_command": "cmd /k cd {path}" } }"#,
            r#"{ "v": 1, "data": { "disabled": ["open-url", "no-such-action"] } }"#,
            r#"{ "v": 2, "data": {} }"#,
            r#"{ "v": 1, "data": { "bring_in_seconds": 7 } }"#,
            "{ broken",
        ];
        for t in actions_texts {
            let own = actions::decode(t);
            let ours = decode(Group::Actions, t);
            match (own, ours) {
                (Ok(a), Ok(Value::Actions(b))) => assert_eq!(a, b, "{t}"),
                (Err(actions::LoadError::Unreadable), Err(Refused::Unreadable)) => {}
                (Err(actions::LoadError::Version(a)), Err(Refused::Version(b))) => assert_eq!(a, b),
                (Err(actions::LoadError::BringIn(_) | actions::LoadError::Engine { .. }), Err(Refused::Invalid(Field::Actions))) => {}
                (a, b) => panic!("{t}: {a:?} against {b:?}"),
            }
        }
        let refused = actions::decode(actions_texts[0]).expect("03 keeps a refused custom command in its file");
        assert_eq!(refused.terminal.custom_command(), "cmd /k cd {path}");
    }

    #[test]
    fn decode_bytes_refuses_non_utf8() {
        for g in Group::ALL {
            for bytes in [&[0xFF, 0xFE][..], &[0x80, 0x81][..]] {
                assert_eq!(decode_bytes(g, bytes), Err(Refused::Unreadable), "{g:?} {bytes:?}");
            }
            assert_eq!(decode_bytes(g, Value::default_for(g).encode().as_bytes()), Ok(Value::default_for(g)), "{g:?}");
        }
    }

    /// The save boundary's domain: for values each group's decoder accepts, encoding and decoding give them back.
    #[test]
    fn round_trip_over_accepted_values() {
        use ft_actions_core::settings::BringIn;
        use ft_common::summon::SummonPosition;
        let values = [
            Value::Launcher(Settings::default()),
            Value::Launcher(Settings {
                hotkey: Hotkey { ctrl: true, alt: false, shift: true, win: true, virtual_key: 0x4B },
                summon_position: SummonPosition::Remembered,
                input_retention: InputRetention::Never,
                search_local_apps: false,
                show_recents: false,
                pinned_limit: 1,
                recents_limit: 50,
            }),
            Value::Launcher(Settings { hotkey: Hotkey { ctrl: false, alt: false, shift: false, win: false, virtual_key: 0x1FF }, ..Settings::default() }),
            Value::Clipboard(ClipSettings::default()),
            Value::Clipboard(ClipSettings { record: false, max_items: 10_000, retention_days: 1, text_limit: 4 * clip::MB, ..ClipSettings::default() }),
            Value::Actions(ActionSettings::default()),
            Value::Actions(ActionSettings { bring_in: BringIn::Off, engines: Vec::new(), ..ActionSettings::default() }),
            Value::Preferences(Prefs::default()),
            Value::Preferences(crate::prefs::tests::every_field_changed()),
        ];
        for v in values {
            assert_eq!(decode(v.group(), &v.encode()), Ok(v.clone()), "{v:?}");
        }
    }

    /// The state file's line: one line, no tab, read back equal, even when a string holds a tab and a line feed.
    #[test]
    fn compact_is_one_line() {
        let mut odd = ActionSettings::default();
        let mut json: serde_json::Value = serde_json::from_str(&actions::encode(&odd)).unwrap();
        json["data"]["engines"][0]["name"] = "a\tb\nc".into();
        odd = actions::decode(&json.to_string()).expect("03 accepts such a name");
        for v in Group::ALL.map(Value::default_for).into_iter().chain([Value::Actions(odd), Value::Preferences(crate::prefs::tests::every_field_changed())]) {
            let line = v.compact();
            assert!(!line.contains(['\n', '\r', '\t']), "{line}");
            assert_eq!(decode(v.group(), &line), Ok(v.clone()));
        }
    }
}
