//! The settings of spec 2.8, kept in `actions.json` in the data folder ([`encode`], [`decode`]).

use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::registry::Builtin;
use crate::search::{default_engines, Engine, EngineError};
use crate::terminal::{CommandError, CustomCommand, Terminal};

/// 带入时限 (REQ-325).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BringIn {
    Off,
    OneSecond,
    ThreeSeconds,
    FiveSeconds,
    TenSeconds,
}

impl BringIn {
    pub const ALL: [BringIn; 5] =
        [BringIn::Off, BringIn::OneSecond, BringIn::ThreeSeconds, BringIn::FiveSeconds, BringIn::TenSeconds];

    /// 0 when off.
    pub fn seconds(self) -> u32 {
        match self {
            BringIn::Off => 0,
            BringIn::OneSecond => 1,
            BringIn::ThreeSeconds => 3,
            BringIn::FiveSeconds => 5,
            BringIn::TenSeconds => 10,
        }
    }

    pub fn from_seconds(seconds: u32) -> Option<BringIn> {
        BringIn::ALL.into_iter().find(|b| b.seconds() == seconds)
    }

    /// How soon after a copy a summon brings it in; `None` when off.
    pub fn limit(self) -> Option<Duration> {
        Some(Duration::from_secs(self.seconds().into())).filter(|d| !d.is_zero())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionSettings {
    pub bring_in: BringIn,
    /// 搜索引擎列表, in display order (REQ-321).
    pub engines: Vec<Engine>,
    pub terminal: TerminalSetting,
    /// The built-in actions switched off; they appear nowhere (spec 2.8).
    pub disabled: BTreeSet<Builtin>,
}

impl ActionSettings {
    pub fn enabled(&self, action: impl Into<Builtin>) -> bool {
        !self.disabled.contains(&action.into())
    }
}

/// 终端 with 自定义终端命令 (spec 2.8, REQ-333). The custom command is kept while another terminal is chosen.
/// [`TerminalSetting::new`] refuses a command [`CustomCommand::parse`] refuses while [`Terminal::Custom`] is chosen;
/// [`decode`] keeps the text as written, whatever it is, and the command is checked each time it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalSetting {
    choice: Terminal,
    custom_command: String,
}

impl TerminalSetting {
    /// Refused only when `choice` is [`Terminal::Custom`] and `custom_command` is not a valid command.
    pub fn new(choice: Terminal, custom_command: &str) -> Result<TerminalSetting, CommandError> {
        if choice == Terminal::Custom {
            CustomCommand::parse(custom_command)?;
        }
        Ok(TerminalSetting { choice, custom_command: custom_command.to_owned() })
    }

    pub fn choice(&self) -> Terminal {
        self.choice
    }

    pub fn custom_command(&self) -> &str {
        &self.custom_command
    }
}

impl Default for ActionSettings {
    /// The defaults of spec 2.8.
    fn default() -> ActionSettings {
        ActionSettings {
            bring_in: BringIn::ThreeSeconds,
            engines: default_engines(),
            terminal: TerminalSetting::default(),
            disabled: BTreeSet::new(),
        }
    }
}

/// The settings file, beside the other modules' files in the data folder.
pub const FILE: &str = "actions.json";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Stored<T> {
    v: u32,
    data: T,
}

/// The settings as the file writes them; a setting the file leaves out has its default.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Raw {
    /// 0 is off.
    bring_in_seconds: u32,
    engines: Vec<RawEngine>,
    terminal: Terminal,
    custom_command: String,
    /// Action ids. An id this build does not know is skipped, so a file from a newer build still loads.
    disabled: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct RawEngine {
    name: String,
    template: String,
    enabled: bool,
}

impl From<&ActionSettings> for Raw {
    fn from(s: &ActionSettings) -> Raw {
        Raw {
            bring_in_seconds: s.bring_in.seconds(),
            engines: s
                .engines
                .iter()
                .map(|e| RawEngine {
                    name: e.name().to_owned(),
                    template: e.template.as_str().to_owned(),
                    enabled: e.enabled,
                })
                .collect(),
            terminal: s.terminal.choice(),
            custom_command: s.terminal.custom_command().to_owned(),
            disabled: s.disabled.iter().map(|b| b.id().to_owned()).collect(),
        }
    }
}

impl Default for Raw {
    fn default() -> Raw {
        Raw::from(&ActionSettings::default())
    }
}

/// Why `actions.json` could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// Not JSON, or not the expected shape.
    Unreadable,
    /// Written by a newer format this build does not know.
    Version(u32),
    /// A 带入时限 other than 0, 1, 3, 5 or 10 seconds.
    BringIn(u32),
    /// The engine at `index` of the list was refused (REQ-321).
    Engine { index: usize, error: EngineError },
}

/// The file's text for these settings. [`decode`] reads it back: an engine is checked when it is built.
pub fn encode(s: &ActionSettings) -> String {
    serde_json::to_string_pretty(&Stored { v: FORMAT_VERSION, data: Raw::from(s) }).expect("plain data serializes")
}

/// The settings in a file's text: a format this build knows, with every value valid. The custom command is kept
/// as written, even one [`CustomCommand::parse`] refuses: it is checked when it runs, so it never costs the other
/// settings.
pub fn decode(text: &str) -> Result<ActionSettings, LoadError> {
    #[derive(Deserialize)]
    struct Head {
        v: u32,
    }
    let head: Head = serde_json::from_str(text).map_err(|_| LoadError::Unreadable)?;
    if head.v != FORMAT_VERSION {
        return Err(LoadError::Version(head.v));
    }
    let raw = serde_json::from_str::<Stored<Raw>>(text).map_err(|_| LoadError::Unreadable)?.data;
    let bring_in = BringIn::from_seconds(raw.bring_in_seconds).ok_or(LoadError::BringIn(raw.bring_in_seconds))?;
    let engines = raw
        .engines
        .iter()
        .enumerate()
        .map(|(index, e)| Engine::new(&e.name, &e.template, e.enabled).map_err(|error| LoadError::Engine { index, error }))
        .collect::<Result<Vec<_>, _>>()?;
    let terminal = TerminalSetting { choice: raw.terminal, custom_command: raw.custom_command };
    Ok(ActionSettings {
        bring_in,
        engines,
        terminal,
        disabled: raw.disabled.iter().filter_map(|id| Builtin::from_id(id)).collect(),
    })
}
