//! `actions.json` (spec 2.8): the settings as the data folder keeps them.

use std::collections::BTreeSet;
use std::time::Duration;

use ft_actions_core::registry::{Builtin, ContentKind, Named};
use ft_actions_core::search::{default_engines, Engine, EngineError, TemplateError};
use ft_actions_core::settings::{decode, encode, ActionSettings, BringIn, LoadError, TerminalSetting, FILE};
use ft_actions_core::terminal::{CommandError, Terminal};

#[test]
fn spec_2_8_the_defaults() {
    let s = ActionSettings::default();
    assert_eq!(s.bring_in.limit(), Some(Duration::from_secs(3)));
    assert_eq!(s.engines, default_engines());
    assert_eq!(s.terminal.choice(), Terminal::SystemDefault);
    assert_eq!(s.terminal.custom_command(), "");
    assert!(s.disabled.is_empty());
    assert_eq!(FILE, "actions.json");
}

#[test]
fn req_325_the_bring_in_limits() {
    let limits: Vec<Option<u64>> = BringIn::ALL.iter().map(|b| b.limit().map(|d| d.as_secs())).collect();
    assert_eq!(limits, [None, Some(1), Some(3), Some(5), Some(10)]);
}

#[test]
fn spec_2_8_every_setting_survives_the_file() {
    let s = ActionSettings {
        bring_in: BringIn::Off,
        engines: vec![
            Engine::new("DuckDuckGo", "https://duckduckgo.com/?q={q}", true).unwrap(),
            Engine::new("必应", "https://www.bing.com/search?q={q}", false).unwrap(),
        ],
        terminal: TerminalSetting::new(Terminal::Custom, r#""C:\Program Files\T\t.exe" --cwd "{path}""#).unwrap(),
        disabled: BTreeSet::from([Builtin::Named(Named::ShutDown), Builtin::Content(ContentKind::WebSearch)]),
    };
    assert_eq!(decode(&encode(&s)), Ok(s));
    assert_eq!(decode(&encode(&ActionSettings::default())), Ok(ActionSettings::default()));
    for bring_in in BringIn::ALL {
        let s = ActionSettings { bring_in, ..ActionSettings::default() };
        assert_eq!(decode(&encode(&s)), Ok(s));
    }
    let empty = ActionSettings { engines: vec![], ..ActionSettings::default() };
    assert_eq!(decode(&encode(&empty)), Ok(empty));
}

#[test]
fn spec_2_8_the_stored_shape() {
    let text = encode(&ActionSettings::default());
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["v"], 1);
    assert_eq!(value["data"]["bring_in_seconds"], 3);
    assert_eq!(value["data"]["terminal"], "system-default");
    assert_eq!(value["data"]["engines"][2]["template"], "https://www.baidu.com/s?wd={q}");
    let off = ActionSettings { disabled: BTreeSet::from([Named::Lock.into()]), ..ActionSettings::default() };
    let value: serde_json::Value = serde_json::from_str(&encode(&off)).unwrap();
    assert_eq!(value["data"]["disabled"], serde_json::json!(["lock"]));
}

#[test]
fn spec_2_8_a_setting_the_file_leaves_out_has_its_default() {
    assert_eq!(decode(r#"{ "v": 1, "data": {} }"#), Ok(ActionSettings::default()));
    let s = decode(r#"{ "v": 1, "data": { "bring_in_seconds": 10, "terminal": "powershell" } }"#).unwrap();
    assert_eq!(
        s,
        ActionSettings {
            bring_in: BringIn::TenSeconds,
            terminal: TerminalSetting::new(Terminal::PowerShell, "").unwrap(),
            ..ActionSettings::default()
        }
    );
}

#[test]
fn spec_2_8_an_unknown_action_id_is_skipped() {
    let s = decode(r#"{ "v": 1, "data": { "disabled": ["shut-down", "teleport", "copy-path"] } }"#).unwrap();
    assert_eq!(s.disabled, BTreeSet::from([Named::ShutDown.into(), ContentKind::CopyPath.into()]));
}

#[test]
fn req_321_a_value_that_is_refused_makes_the_file_unusable() {
    let engines = |second: &str| {
        format!(
            r#"{{ "v": 1, "data": {{ "engines": [
                {{ "name": "A", "template": "https://a.example/?q={{q}}", "enabled": true }},
                {second} ] }} }}"#
        )
    };
    let cases = [
        (r#"{ "v": 1, "data": { "bring_in_seconds": 2 } }"#.to_owned(), LoadError::BringIn(2)),
        (
            engines(r#"{ "name": "B", "template": "b.example/?q={q}", "enabled": true }"#),
            LoadError::Engine { index: 1, error: EngineError::Template(TemplateError::Scheme) },
        ),
        (
            engines(r#"{ "name": "B", "template": "https://b.example/", "enabled": false }"#),
            LoadError::Engine { index: 1, error: EngineError::Template(TemplateError::NoPlaceholder) },
        ),
        (
            engines(r#"{ "name": "B", "template": "https://b.example/{q}?q={q}", "enabled": true }"#),
            LoadError::Engine { index: 1, error: EngineError::Template(TemplateError::ManyPlaceholders) },
        ),
        (
            engines(r#"{ "name": " ", "template": "https://b.example/?q={q}", "enabled": true }"#),
            LoadError::Engine { index: 1, error: EngineError::EmptyName },
        ),
    ];
    for (text, error) in cases {
        assert_eq!(decode(&text), Err(error), "{text}");
    }
}

/// REQ-333 and the operator's decision 3: a custom command the check refuses is kept as written with the custom
/// terminal chosen, and costs none of the other settings; it is refused when it runs.
#[test]
fn req_333_a_refused_custom_command_is_kept_with_the_other_settings() {
    for (json, line) in [
        (r#""""#, ""),
        (r#""term.exe""#, "term.exe"),
        (r#""term.exe\n{path}""#, "term.exe\n{path}"),
        (r#""{path}\\t.exe""#, r"{path}\t.exe"),
        (r#""cmd /k cd {path}""#, "cmd /k cd {path}"),
    ] {
        let text = format!(
            r#"{{ "v": 1, "data": {{ "bring_in_seconds": 10, "terminal": "custom", "custom_command": {json}, "disabled": ["shut-down"] }} }}"#
        );
        let s = decode(&text).unwrap_or_else(|e| panic!("{line:?}: {e:?}"));
        assert_eq!((s.terminal.choice(), s.terminal.custom_command()), (Terminal::Custom, line), "{line:?}");
        assert_eq!(s.bring_in, BringIn::TenSeconds, "{line:?}");
        assert_eq!(s.disabled, BTreeSet::from([Named::ShutDown.into()]), "{line:?}");
        assert_eq!(s.engines, default_engines(), "{line:?}");
        assert_eq!(decode(&encode(&s)), Ok(s), "{line:?}");
    }
    let none = decode(r#"{ "v": 1, "data": { "terminal": "custom" } }"#).unwrap();
    assert_eq!((none.terminal.choice(), none.terminal.custom_command()), (Terminal::Custom, ""));
}

#[test]
fn req_333_the_custom_command_is_checked_only_when_chosen() {
    let s = decode(r#"{ "v": 1, "data": { "terminal": "command-prompt", "custom_command": "wt.exe" } }"#).unwrap();
    assert_eq!((s.terminal.choice(), s.terminal.custom_command()), (Terminal::CommandPrompt, "wt.exe"));
}

/// Spec 2.8: what `encode` writes, `decode` reads back. The custom terminal cannot be chosen with a command
/// that would be refused, and a draft command is kept while another terminal is chosen.
#[test]
fn spec_2_8_settings_that_could_not_be_read_back_cannot_be_built() {
    for (line, error) in [
        ("", CommandError::Empty),
        ("term.exe", CommandError::NoPlaceholder),
        ("term.exe\n{path}", CommandError::LineBreak),
        ("cmd /k cd {path}", CommandError::PathGivenToShell { preset: Terminal::CommandPrompt }),
    ] {
        assert_eq!(TerminalSetting::new(Terminal::Custom, line), Err(error), "{line:?}");
    }
    for choice in [Terminal::SystemDefault, Terminal::WindowsTerminal, Terminal::PowerShell, Terminal::CommandPrompt] {
        for draft in ["", "term.exe", "cmd /k cd {path}"] {
            let terminal = TerminalSetting::new(choice, draft).unwrap();
            assert_eq!((terminal.choice(), terminal.custom_command()), (choice, draft));
            let s = ActionSettings { terminal, ..ActionSettings::default() };
            assert_eq!(decode(&encode(&s)), Ok(s));
        }
    }
}

#[test]
fn spec_2_8_a_file_of_another_format_or_not_json_is_not_used() {
    assert_eq!(decode(r#"{ "v": 2, "data": {} }"#), Err(LoadError::Version(2)));
    assert_eq!(decode(r#"{ "v": 2, "data": { "terminal": "teleport" } }"#), Err(LoadError::Version(2)));
    assert_eq!(decode("not json"), Err(LoadError::Unreadable));
    assert_eq!(decode(r#"{ "data": {} }"#), Err(LoadError::Unreadable));
    assert_eq!(decode(r#"{ "v": 1 }"#), Err(LoadError::Unreadable));
    assert_eq!(decode(r#"{ "v": 1, "data": { "terminal": "teleport" } }"#), Err(LoadError::Unreadable));
    assert_eq!(decode(r#"{ "v": 1, "data": { "engines": [{ "name": "A" }] } }"#), Err(LoadError::Unreadable));
    assert_eq!(decode(r#"{ "v": 1, "data": { "bring_in_seconds": -1 } }"#), Err(LoadError::Unreadable));
}
