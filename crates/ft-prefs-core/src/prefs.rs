//! This module's own settings (spec 2.9), kept in `preferences.json` in the data folder ([`encode`], [`decode`]).
//!
//! Each list keeps its rule in its type: its contents are private and its constructor refuses what the rule refuses,
//! so a value that breaks a rule cannot be built, saved or loaded. 开机启动 is not stored here: the system's own
//! startup entry is the truth.

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use ft_actions_core::registry::ContentKind;
use ft_actions_core::tools::Rgb;
use ft_common::pathkey::PathKey;
use ft_common::summon::Hotkey;
use ft_launcher_core::catalog::EntryKey;
use serde::{Deserialize, Serialize};

use crate::groups::{Field, Refused};

/// The file, beside the other modules' files in the data folder.
pub const FILE: &str = "preferences.json";
pub const FORMAT_VERSION: u32 = 1;
/// The most command hotkeys (REQ-417 asks for at least 20).
pub const COMMAND_HOTKEY_CAP: usize = 100;
/// The program's own file, which the do-not-summon list cannot hold (REQ-422).
pub const OWN_EXE: &str = "finaltools.exe";
/// The longest program name, in UTF-16 units: a file name's limit on Windows.
const NAME_UNITS: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefs {
    /// 托盘图标 (REQ-411).
    pub tray: bool,
    /// 主题模式 (REQ-412).
    pub theme: ThemeMode,
    /// 主题色 (REQ-413).
    pub accent: Accent,
    /// 全屏免打扰 (REQ-420).
    pub fullscreen_dnd: bool,
    /// 不呼出名单 (REQ-422).
    pub no_summon: NoSummonList,
    /// 指令快捷键 (REQ-417).
    pub command_hotkeys: CommandHotkeys,
    /// 停用的条目 (REQ-425).
    pub disabled_entries: DisabledEntries,
    /// 详细日志 (REQ-437).
    pub verbose_log: bool,
}

impl Default for Prefs {
    /// The defaults of spec 2.9; the accent is the one drawn before this module.
    fn default() -> Prefs {
        Prefs {
            tray: true,
            theme: ThemeMode::System,
            accent: Accent::Preset(Preset::Blue),
            fullscreen_dnd: true,
            no_summon: NoSummonList::default(),
            command_hotkeys: CommandHotkeys::default(),
            disabled_entries: DisabledEntries::default(),
            verbose_log: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Preset(Preset),
    Custom(Rgb),
}

/// The preset accents. A name, once shipped, never changes: files hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// The accent drawn before this module: `#005FB8` light and `#60CDFF` dark.
    Blue,
}

impl Preset {
    pub const ALL: [Preset; 1] = [Preset::Blue];

    pub fn name(self) -> &'static str {
        match self {
            Preset::Blue => "blue",
        }
    }

    pub fn from_name(name: &str) -> Option<Preset> {
        Preset::ALL.into_iter().find(|p| p.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HexError;

/// `#RRGGBB`, the digits in either case.
pub fn parse_hex(s: &str) -> Result<Rgb, HexError> {
    let digits = s.strip_prefix('#').ok_or(HexError)?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(HexError);
    }
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|_| HexError);
    Ok(Rgb(byte(0)?, byte(2)?, byte(4)?))
}

/// A program's file name, as the do-not-summon list holds it: compared without regard to case (REQ-422).
#[derive(Clone, Debug)]
pub struct ProgramName {
    shown: Box<str>,
    key: PathKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    /// A path, a reserved name, a character a file name cannot hold, or longer than a file name may be.
    NotAFileName,
    /// The program itself, which cannot be kept from being summoned.
    Ours,
}

impl ProgramName {
    /// The name, trimmed.
    pub fn new(s: &str) -> Result<ProgramName, NameError> {
        let name = s.trim();
        if name.is_empty() {
            return Err(NameError::Empty);
        }
        let bad = |c: char| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control();
        if name.chars().any(bad) || name == "." || name == ".." || name.encode_utf16().count() > NAME_UNITS {
            return Err(NameError::NotAFileName);
        }
        let key = PathKey::from_windows_path(name);
        if key == PathKey::from_windows_path(OWN_EXE) {
            return Err(NameError::Ours);
        }
        Ok(ProgramName { shown: name.into(), key })
    }

    /// The name as it was first written.
    pub fn as_str(&self) -> &str {
        &self.shown
    }
}

impl PartialEq for ProgramName {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for ProgramName {}

impl PartialOrd for ProgramName {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ProgramName {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key.cmp(&other.key)
    }
}

impl Hash for ProgramName {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

impl Borrow<PathKey> for ProgramName {
    fn borrow(&self) -> &PathKey {
        &self.key
    }
}

/// 不呼出名单: program names, one entry per name whatever its case; the first spelling is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoSummonList(BTreeSet<ProgramName>);

impl NoSummonList {
    pub fn new(names: impl IntoIterator<Item = ProgramName>) -> NoSummonList {
        let mut set = BTreeSet::new();
        for n in names {
            // An equal name already in the set stays, with its spelling.
            set.insert(n);
        }
        NoSummonList(set)
    }

    /// Whether a program's file name is on the list, without regard to case.
    pub fn contains(&self, file_name: &str) -> bool {
        self.0.contains(&PathKey::from_windows_path(file_name.trim()))
    }

    pub fn iter(&self) -> impl Iterator<Item = &ProgramName> {
        self.0.iter()
    }
}

/// What a command hotkey runs: an entry or a named action, never a content action (REQ-417). A named action this
/// build does not know is kept, so a file from a newer build still loads; its hotkey's target is then lost (REQ-419).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandTarget(EntryKey);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetError {
    Empty,
    ContentAction,
}

const ACTION_PREFIX: &str = "action|";

impl CommandTarget {
    pub fn new(key: EntryKey) -> Result<CommandTarget, TargetError> {
        if key.as_str().is_empty() {
            return Err(TargetError::Empty);
        }
        if key.as_str().strip_prefix(ACTION_PREFIX).is_some_and(|id| ContentKind::from_id(id).is_some()) {
            return Err(TargetError::ContentAction);
        }
        Ok(CommandTarget(key))
    }

    pub fn key(&self) -> &EntryKey {
        &self.0
    }
}

/// One command hotkey. Its hotkey is stored as written: a bad form, or one equal to an earlier entry's, loads and is
/// not registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandHotkey {
    pub hotkey: Hotkey,
    pub target: CommandTarget,
}

/// 指令快捷键, in their order; at most [`COMMAND_HOTKEY_CAP`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandHotkeys(Vec<CommandHotkey>);

/// More command hotkeys than the cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

impl CommandHotkeys {
    pub fn new(list: Vec<CommandHotkey>) -> Result<CommandHotkeys, Full> {
        if list.len() > COMMAND_HOTKEY_CAP {
            return Err(Full);
        }
        Ok(CommandHotkeys(list))
    }

    pub fn iter(&self) -> impl Iterator<Item = &CommandHotkey> {
        self.0.iter()
    }
}

/// 停用的条目: entries only. Actions are switched off in 03's own `actions.json`, so 设置 can never be here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DisabledEntries(BTreeSet<EntryKey>);

/// The key at `index` names an action, not an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotAnEntry {
    pub index: usize,
}

impl DisabledEntries {
    pub fn new(keys: impl IntoIterator<Item = EntryKey>) -> Result<DisabledEntries, NotAnEntry> {
        let mut set = BTreeSet::new();
        for (index, key) in keys.into_iter().enumerate() {
            if key.as_str().starts_with(ACTION_PREFIX) {
                return Err(NotAnEntry { index });
            }
            set.insert(key);
        }
        Ok(DisabledEntries(set))
    }

    pub fn contains(&self, key: &EntryKey) -> bool {
        self.0.contains(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = &EntryKey> {
        self.0.iter()
    }
}

#[derive(Serialize, Deserialize)]
struct Stored<T> {
    v: u32,
    data: T,
}

/// The settings as the file writes them; a setting the file leaves out has its default, and a field this build does
/// not know is ignored.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Raw {
    tray: bool,
    theme: ThemeMode,
    accent: RawAccent,
    fullscreen_dnd: bool,
    no_summon: Vec<String>,
    command_hotkeys: Vec<RawCommandHotkey>,
    disabled_entries: Vec<String>,
    verbose_log: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RawAccent {
    Preset(String),
    Custom(String),
}

#[derive(Serialize, Deserialize)]
struct RawCommandHotkey {
    hotkey: Hotkey,
    target: String,
}

impl From<&Prefs> for Raw {
    fn from(p: &Prefs) -> Raw {
        Raw {
            tray: p.tray,
            theme: p.theme,
            accent: match p.accent {
                Accent::Preset(preset) => RawAccent::Preset(preset.name().to_owned()),
                Accent::Custom(rgb) => RawAccent::Custom(rgb.hex()),
            },
            fullscreen_dnd: p.fullscreen_dnd,
            no_summon: p.no_summon.iter().map(|n| n.as_str().to_owned()).collect(),
            command_hotkeys: p.command_hotkeys.iter().map(|c| RawCommandHotkey { hotkey: c.hotkey, target: c.target.key().as_str().to_owned() }).collect(),
            disabled_entries: p.disabled_entries.iter().map(|k| k.as_str().to_owned()).collect(),
            verbose_log: p.verbose_log,
        }
    }
}

impl Default for Raw {
    fn default() -> Raw {
        Raw::from(&Prefs::default())
    }
}

/// The file's text for these settings.
pub fn encode(p: &Prefs) -> String {
    serde_json::to_string_pretty(&Stored { v: FORMAT_VERSION, data: Raw::from(p) }).expect("plain data serializes")
}

/// The settings in a file's text: a format this build knows, every value within its rules. Two spellings of one
/// program name are one entry, not an error.
/// Whether every place of the file that holds named fields is a JSON object: the file, `data`, and each command
/// hotkey with its hotkey. serde reads a struct from a JSON array too, field by field in declaration order, which
/// would give `{"v":1,"data":[false,"dark"]}` meaning; the format names its fields, so such a file is unreadable.
fn objects_where_expected(doc: &serde_json::Value) -> bool {
    let Some(data) = doc.get("data") else { return true };
    let Some(data) = data.as_object() else { return false };
    match data.get("command_hotkeys") {
        Some(serde_json::Value::Array(entries)) => {
            entries.iter().all(|e| e.as_object().is_some_and(|o| o.get("hotkey").is_none_or(serde_json::Value::is_object)))
        }
        _ => true,
    }
}

pub fn decode(text: &str) -> Result<Prefs, Refused> {
    #[derive(Deserialize)]
    struct Head {
        v: u32,
    }
    let doc: serde_json::Value = serde_json::from_str(text).map_err(|_| Refused::Unreadable)?;
    if !doc.is_object() {
        return Err(Refused::Unreadable);
    }
    let head = Head::deserialize(&doc).map_err(|_| Refused::Unreadable)?;
    if head.v != FORMAT_VERSION {
        return Err(Refused::Version(head.v));
    }
    if !objects_where_expected(&doc) {
        return Err(Refused::Unreadable);
    }
    let raw = Stored::<Raw>::deserialize(&doc).map_err(|_| Refused::Unreadable)?.data;
    let accent = match &raw.accent {
        RawAccent::Preset(name) => Accent::Preset(Preset::from_name(name).ok_or(Refused::Invalid(Field::Accent))?),
        RawAccent::Custom(hex) => Accent::Custom(parse_hex(hex).map_err(|_| Refused::Invalid(Field::Accent))?),
    };
    let names = raw
        .no_summon
        .iter()
        .enumerate()
        .map(|(index, n)| ProgramName::new(n).map_err(|_| Refused::Invalid(Field::NoSummon { index })))
        .collect::<Result<Vec<_>, _>>()?;
    if raw.command_hotkeys.len() > COMMAND_HOTKEY_CAP {
        return Err(Refused::Invalid(Field::CommandHotkeysFull));
    }
    let commands = raw
        .command_hotkeys
        .iter()
        .enumerate()
        .map(|(index, c)| {
            let target = CommandTarget::new(EntryKey::new(c.target.as_str())).map_err(|_| Refused::Invalid(Field::CommandTarget { index }))?;
            Ok(CommandHotkey { hotkey: c.hotkey, target })
        })
        .collect::<Result<Vec<_>, Refused>>()?;
    let disabled = DisabledEntries::new(raw.disabled_entries.iter().map(|k| EntryKey::new(k.as_str())))
        .map_err(|e| Refused::Invalid(Field::DisabledEntry { index: e.index }))?;
    Ok(Prefs {
        tray: raw.tray,
        theme: raw.theme,
        accent,
        fullscreen_dnd: raw.fullscreen_dnd,
        no_summon: NoSummonList::new(names),
        command_hotkeys: CommandHotkeys::new(commands).map_err(|_| Refused::Invalid(Field::CommandHotkeysFull))?,
        disabled_entries: disabled,
        verbose_log: raw.verbose_log,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const CTRL_ALT_L: Hotkey = Hotkey { ctrl: true, alt: true, shift: false, win: false, virtual_key: 0x4C };

    fn command(hotkey: Hotkey, target: &str) -> CommandHotkey {
        CommandHotkey { hotkey, target: CommandTarget::new(EntryKey::new(target)).unwrap() }
    }

    /// A value with every field away from its default.
    pub(crate) fn every_field_changed() -> Prefs {
        let bare_k = Hotkey { ctrl: false, alt: false, shift: false, win: false, virtual_key: 0x4B };
        Prefs {
            tray: false,
            theme: ThemeMode::Dark,
            accent: Accent::Custom(Rgb(0x3A, 0x7B, 0xD5)),
            fullscreen_dnd: false,
            no_summon: NoSummonList::new(["Game.exe", "obs64.exe"].map(|n| ProgramName::new(n).unwrap())),
            command_hotkeys: CommandHotkeys::new(vec![command(CTRL_ALT_L, "action|lock"), command(bare_k, "item|C:\\TOOLS\\A.EXE")]).unwrap(),
            disabled_entries: DisabledEntries::new([EntryKey::new("lnk|C:\\MENU\\X.LNK")]).unwrap(),
            verbose_log: true,
        }
    }

    fn with_data(data: &str) -> String {
        format!(r#"{{ "v": 1, "data": {data} }}"#)
    }

    #[test]
    fn prefs_round_trip_and_rules() {
        let p = every_field_changed();
        assert_eq!(decode(&encode(&p)), Ok(p.clone()));
        assert_eq!(decode(&with_data("{}")), Ok(Prefs::default()));
        assert_eq!(decode(r#"{ "v": 1, "data": { "tray": false, "mystery": [1, 2] } }"#).map(|p| p.tray), Ok(false), "an unknown field is ignored");
        assert_eq!(decode(r#"{ "v": 2, "data": {} }"#), Err(Refused::Version(2)));
        assert_eq!(decode(r#"{ "v": 1 }"#), Err(Refused::Unreadable), "no data");
        assert_eq!(decode("{ broken"), Err(Refused::Unreadable));
        assert_eq!(decode(&with_data(r#"{ "theme": "sepia" }"#)), Err(Refused::Unreadable), "an unknown mode");
        // The accent.
        assert_eq!(parse_hex("#3a7bd5"), parse_hex("#3A7BD5"));
        assert_eq!(parse_hex("#3a7bd5").map(Rgb::hex), Ok("#3A7BD5".to_string()));
        for bad in ["3A7BD5", "#3A7BD", "#3A7BD5F", "#GGGGGG", "#+1+2+3"] {
            assert_eq!(parse_hex(bad), Err(HexError), "{bad}");
        }
        let lower = decode(&with_data(r##"{ "accent": { "custom": "#3a7bd5" } }"##)).unwrap();
        assert_eq!(lower.accent, Accent::Custom(Rgb(0x3A, 0x7B, 0xD5)));
        assert!(encode(&lower).contains("#3A7BD5"), "written upper case");
        assert!(encode(&Prefs::default()).contains(r#""preset": "blue""#));
        assert_eq!(decode(&with_data(r#"{ "accent": { "preset": "mauve" } }"#)), Err(Refused::Invalid(Field::Accent)));
        assert_eq!(decode(&with_data(r#"{ "accent": { "custom": "blue" } }"#)), Err(Refused::Invalid(Field::Accent)));
        // Command hotkeys: bad forms and duplicates load; more than the cap, or a content action, do not.
        let bare = r#"{ "ctrl": false, "alt": false, "shift": false, "win": false, "virtual_key": 75 }"#;
        let two = with_data(&format!(r#"{{ "command_hotkeys": [ {{ "hotkey": {bare}, "target": "action|lock" }}, {{ "hotkey": {bare}, "target": "action|sleep" }} ] }}"#));
        assert_eq!(decode(&two).map(|p| p.command_hotkeys.iter().count()), Ok(2));
        let many: Vec<String> = (0..=COMMAND_HOTKEY_CAP).map(|i| format!(r#"{{ "hotkey": {bare}, "target": "item|{i}" }}"#)).collect();
        assert_eq!(decode(&with_data(&format!(r#"{{ "command_hotkeys": [{}] }}"#, many.join(",")))), Err(Refused::Invalid(Field::CommandHotkeysFull)));
        assert_eq!(CommandHotkeys::new(vec![command(CTRL_ALT_L, "action|lock"); COMMAND_HOTKEY_CAP]).map(|c| c.iter().count()), Ok(COMMAND_HOTKEY_CAP));
        let content = with_data(&format!(r#"{{ "command_hotkeys": [ {{ "hotkey": {bare}, "target": "item|a" }}, {{ "hotkey": {bare}, "target": "action|web-search" }} ] }}"#));
        assert_eq!(decode(&content), Err(Refused::Invalid(Field::CommandTarget { index: 1 })));
        assert_eq!(CommandTarget::new(EntryKey::new("")), Err(TargetError::Empty));
        assert!(CommandTarget::new(EntryKey::new("action|from-a-newer-build")).is_ok(), "kept; REQ-419 marks it lost");
        // The do-not-summon list.
        for (bad, why) in [("FinalTools.EXE", NameError::Ours), ("a\\b.exe", NameError::NotAFileName), ("  ", NameError::Empty), ("..", NameError::NotAFileName), ("a\tb.exe", NameError::NotAFileName)] {
            assert_eq!(ProgramName::new(bad).err(), Some(why), "{bad:?}");
        }
        assert_eq!(ProgramName::new(&"a".repeat(256)).err(), Some(NameError::NotAFileName));
        assert!(ProgramName::new(&"a".repeat(255)).is_ok());
        assert_eq!(decode(&with_data(r#"{ "no_summon": ["Game.exe", "finaltools.exe"] }"#)), Err(Refused::Invalid(Field::NoSummon { index: 1 })));
        let merged = decode(&with_data(r#"{ "no_summon": [" Game.exe ", "game.EXE"] }"#)).unwrap();
        assert_eq!(merged.no_summon.iter().map(ProgramName::as_str).collect::<Vec<_>>(), vec!["Game.exe"], "one entry, the first spelling");
        assert!(merged.no_summon.contains("GAME.exe"));
        assert!(!merged.no_summon.contains("Games.exe"));
        // Disabled entries.
        assert_eq!(decode(&with_data(r#"{ "disabled_entries": ["lnk|a", "action|lock"] }"#)), Err(Refused::Invalid(Field::DisabledEntry { index: 1 })));
        assert_eq!(DisabledEntries::new([EntryKey::new("action|settings")]), Err(NotAnEntry { index: 0 }));
    }

    /// The format of spec 2.9's file as this build writes it: the wrapper, the names, and a hotkey in 01's form.
    #[test]
    fn the_file_reads_from_outside() {
        let text = r##"{ "v": 1, "data": {
            "tray": true, "theme": "system", "accent": { "custom": "#3A7BD5" }, "fullscreen_dnd": true,
            "no_summon": ["Game.exe", "obs64.exe"],
            "command_hotkeys": [
              { "hotkey": { "ctrl": true, "alt": true, "shift": false, "win": false, "virtual_key": 76 }, "target": "action|lock" } ],
            "disabled_entries": ["lnk|x"], "verbose_log": false } }"##;
        let p = decode(text).unwrap();
        assert_eq!(p.command_hotkeys.iter().next().map(|c| c.hotkey), Some(CTRL_ALT_L));
        assert_eq!(p.no_summon.iter().count(), 2);
        assert!(p.disabled_entries.contains(&EntryKey::new("lnk|x")));
        assert_eq!(decode(&encode(&p)), Ok(p));
    }

    /// Codex 4: `data`, and each place of the file that holds named fields, must be a JSON object. An array would be
    /// read field by field in declaration order (tray off, dark theme); every other type is refused as well.
    #[test]
    fn a_file_whose_fields_are_not_named_is_unreadable() {
        for data in [r#"[false,"dark"]"#, "[]", "null", "true", "0", r#""dark""#] {
            assert_eq!(decode(&with_data(data)), Err(Refused::Unreadable), "data: {data}");
        }
        assert_eq!(decode(r#"[1,{"tray":false}]"#), Err(Refused::Unreadable), "the file itself as an array");
        assert_eq!(decode(r#"{"v":2,"data":[false]}"#), Err(Refused::Version(2)), "a newer file is named as newer");
        let hotkey = r#"{"ctrl":true,"alt":true,"shift":false,"win":false,"virtual_key":76}"#;
        let entry = |e: &str| with_data(&format!(r#"{{"command_hotkeys":[{e}]}}"#));
        assert!(decode(&entry(&format!(r#"{{"hotkey":{hotkey},"target":"item|1"}}"#))).is_ok(), "the named form loads");
        assert_eq!(decode(&entry(&format!(r#"[{hotkey},"item|1"]"#))), Err(Refused::Unreadable), "an entry as an array");
        assert_eq!(decode(&entry(r#"{"hotkey":[true,true,false,false,76],"target":"item|1"}"#)), Err(Refused::Unreadable), "a hotkey as an array");
        assert_eq!(decode(&with_data("{}")), Ok(Prefs::default()));
    }
}
