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
    pub terminal: Terminal,
    /// 自定义终端命令: kept while another terminal is chosen, checked only when [`Terminal::Custom`] is.
    pub custom_command: String,
    /// The built-in actions switched off; they appear nowhere (spec 2.8).
    pub disabled: BTreeSet<Builtin>,
}

impl ActionSettings {
    pub fn enabled(&self, action: impl Into<Builtin>) -> bool {
        !self.disabled.contains(&action.into())
    }
}

impl Default for ActionSettings {
    /// The defaults of spec 2.8.
    fn default() -> ActionSettings {
        ActionSettings {
            bring_in: BringIn::ThreeSeconds,
            engines: default_engines(),
            terminal: Terminal::SystemDefault,
            custom_command: String::new(),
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
                .map(|e| RawEngine { name: e.name.clone(), template: e.template.as_str().to_owned(), enabled: e.enabled })
                .collect(),
            terminal: s.terminal,
            custom_command: s.custom_command.clone(),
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
    /// The custom command, with the custom terminal chosen, was refused (REQ-333).
    CustomCommand(CommandError),
}

/// The file's text for these settings.
pub fn encode(s: &ActionSettings) -> String {
    serde_json::to_string_pretty(&Stored { v: FORMAT_VERSION, data: Raw::from(s) }).expect("plain data serializes")
}

/// The settings in a file's text: a format this build knows, with every value valid.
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
    if raw.terminal == Terminal::Custom {
        CustomCommand::parse(&raw.custom_command).map_err(LoadError::CustomCommand)?;
    }
    Ok(ActionSettings {
        bring_in,
        engines,
        terminal: raw.terminal,
        custom_command: raw.custom_command,
        disabled: raw.disabled.iter().filter_map(|id| Builtin::from_id(id)).collect(),
    })
}
