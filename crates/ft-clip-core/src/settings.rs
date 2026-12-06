//! The settings of REQ-297 with their defaults and their declared ranges.
//!
//! Every limit is kept in its own unit (bytes, items, days, paths), so each value chapter 4 uses can be set.

use std::ops::RangeInclusive;

use ft_common::summon::Hotkey;
use serde::{Deserialize, Serialize};

pub const MB: u64 = 1_048_576;

/// The most items the pinned zone holds (REQ-236 asks for at least 3).
pub const PIN_LIMIT: usize = 100;

/// REQ-278.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TakeMode {
    Paste,
    CopyOnly,
}

/// Kept in `clipboard.json` in the data folder ([`encode`], [`decode`]); a setting the file leaves out has its
/// default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipSettings {
    /// 记录剪贴板历史 (REQ-208).
    pub record: bool,
    /// 历史快捷键 (REQ-249).
    pub hotkey: Hotkey,
    /// 最大条数: items in the normal zone (REQ-231).
    pub max_items: u32,
    /// 保留天数 (REQ-233).
    pub retention_days: u32,
    /// 单条文本上限 in bytes (REQ-239).
    pub text_limit: u64,
    /// 单张图片上限 in metered bytes (REQ-240).
    pub image_limit: u64,
    /// 图片总量上限 in metered bytes (REQ-241).
    pub image_total: u64,
    /// 文件列表项数上限 in paths (REQ-242).
    pub file_list_limit: u32,
    /// 默认取用动作 (REQ-278).
    pub default_take: TakeMode,
}

/// The settings a range applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    MaxItems,
    RetentionDays,
    TextLimit,
    ImageLimit,
    ImageTotal,
    FileListLimit,
}

impl ClipSettings {
    /// Alt+Shift+V; it differs from the launcher's Alt+Space (REQ-249).
    pub const HOTKEY: Hotkey = Hotkey { ctrl: false, alt: true, shift: true, win: false, virtual_key: 0x56 };

    pub const MAX_ITEMS: RangeInclusive<u32> = 1..=10_000;
    pub const RETENTION_DAYS: RangeInclusive<u32> = 1..=3_650;
    pub const TEXT_LIMIT: RangeInclusive<u64> = 1..=4 * MB;
    pub const IMAGE_LIMIT: RangeInclusive<u64> = 1..=256 * MB;
    pub const IMAGE_TOTAL: RangeInclusive<u64> = 1..=8_192 * MB;
    pub const FILE_LIST_LIMIT: RangeInclusive<u32> = 1..=1_000;

    /// The first setting outside its range.
    pub fn check(&self) -> Result<(), Setting> {
        let checks = [
            (Self::MAX_ITEMS.contains(&self.max_items), Setting::MaxItems),
            (Self::RETENTION_DAYS.contains(&self.retention_days), Setting::RetentionDays),
            (Self::TEXT_LIMIT.contains(&self.text_limit), Setting::TextLimit),
            (Self::IMAGE_LIMIT.contains(&self.image_limit), Setting::ImageLimit),
            (Self::IMAGE_TOTAL.contains(&self.image_total), Setting::ImageTotal),
            (Self::FILE_LIST_LIMIT.contains(&self.file_list_limit), Setting::FileListLimit),
        ];
        match checks.into_iter().find(|(ok, _)| !ok) {
            Some((_, setting)) => Err(setting),
            None => Ok(()),
        }
    }
}

impl Default for ClipSettings {
    /// The defaults REQ-231 to REQ-242, REQ-278 and REQ-297 give; the file-list limit's is declared here.
    fn default() -> ClipSettings {
        ClipSettings {
            record: true,
            hotkey: ClipSettings::HOTKEY,
            max_items: 2_000,
            retention_days: 90,
            text_limit: MB,
            image_limit: 64 * MB,
            image_total: 1_024 * MB,
            file_list_limit: 100,
            default_take: TakeMode::Paste,
        }
    }
}

/// The settings file, beside the launcher's files in the data folder (REQ-297).
pub const FILE: &str = "clipboard.json";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Stored<T> {
    v: u32,
    data: T,
}

/// Why `clipboard.json` could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// Not JSON, or not the expected shape.
    Unreadable,
    /// Written by a newer format this build does not know.
    Version(u32),
    /// A value outside its declared range (REQ-297).
    OutOfRange(Setting),
}

/// The file's text for these settings.
pub fn encode(s: &ClipSettings) -> String {
    serde_json::to_string_pretty(&Stored { v: FORMAT_VERSION, data: s }).expect("plain data serializes")
}

/// The settings in a file's text: a format this build knows, every value within its range.
pub fn decode(text: &str) -> Result<ClipSettings, LoadError> {
    #[derive(Deserialize)]
    struct Head {
        v: u32,
    }
    let head: Head = serde_json::from_str(text).map_err(|_| LoadError::Unreadable)?;
    if head.v != FORMAT_VERSION {
        return Err(LoadError::Version(head.v));
    }
    let stored: Stored<ClipSettings> = serde_json::from_str(text).map_err(|_| LoadError::Unreadable)?;
    stored.data.check().map_err(LoadError::OutOfRange)?;
    Ok(stored.data)
}
