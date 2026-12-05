//! The capture decision for one copy, in the order of REQ-214. [`crate::history::History::collect`] runs the
//! stages; each stage reads from the [`Clipboard`] only what it needs, so content the sensitive-format check
//! excludes is never read, sized or attributed to a source (REQ-210).

use crate::content::{Content, TextShape};
use crate::model::{metered, ItemId, Kind, SourceId};
use crate::settings::ClipSettings;

/// REQ-210 (公开文档 P4).
pub const EXCLUDE_FROM_MONITOR: &str = "ExcludeClipboardContentFromMonitorProcessing";
/// REQ-210 (黑盒观察 P18).
pub const VIEWER_IGNORE: &str = "Clipboard Viewer Ignore";
/// REQ-211 (公开文档 P4).
pub const CAN_INCLUDE_IN_HISTORY: &str = "CanIncludeInClipboardHistory";

/// The system clipboard during one copy, as the adapter reads it.
pub trait Clipboard {
    /// Whether a format registered under this name is present.
    fn has(&self, name: &str) -> bool;
    /// The data of a present format, or `None` when it cannot be read. Asked only for
    /// [`CAN_INCLUDE_IN_HISTORY`].
    fn data(&self, name: &str) -> Option<Vec<u8>>;
    /// What the classification and the single-item limits look at, read without copying any content out.
    fn shape(&self) -> Shape;
    /// The content of the kind the classification chose; `None` when it could not be read (REQ-204).
    fn read(&self, kind: Kind) -> Option<Content>;
    /// The application in the foreground at the copy (REQ-202).
    fn source(&self) -> SourceId;
}

/// The standard content present on the clipboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// Disk paths in the file list; 0 when there is none (REQ-215, REQ-216).
    pub file_paths: u32,
    /// A standard bitmap format (`CF_BITMAP`, `CF_DIB` or `CF_DIBV5`) and its size in pixels (REQ-217). One
    /// with a width or height of 0 is not a valid picture and does not count as a bitmap.
    pub bitmap: Option<(u32, u32)>,
    /// Plain text (REQ-218).
    pub text: Option<TextShape>,
}

/// Why a copy is not collected. The history is unchanged (REQ-214).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// ① 记录剪贴板历史 is off (REQ-208).
    Off,
    /// ② An exclusion format is present (REQ-210, REQ-211).
    Sensitive,
    /// ③ No file list with a disk path, no standard bitmap, no text (REQ-206, REQ-215).
    Unsupported,
    /// ③ Only text, and it is empty or all white space (REQ-219).
    Blank,
    /// ④ Over the single-item limit of its kind (REQ-239, REQ-240, REQ-242).
    TooLarge,
    /// The content could not be read (REQ-204).
    Unreadable,
}

/// The outcome of one copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Skipped(Skip),
    /// ⑤ The same content was in the history; that item was refreshed (REQ-225, REQ-226).
    Refreshed(ItemId),
    /// ⑥ A new item, at the front of the normal zone (REQ-201).
    Added(ItemId),
    /// ⑥ The pinned images and this one exceed 图片总量上限 (REQ-241).
    ImageQuota,
    /// ⑥ The store could not keep it (REQ-246).
    StoreFailed,
}

/// ② REQ-210, REQ-211. `CanIncludeInClipboardHistory` holds a DWORD; only the value 1 lets the copy through.
/// `CanUploadToCloudClipboard` is never looked at (REQ-212).
pub fn sensitive(clip: &impl Clipboard) -> bool {
    clip.has(EXCLUDE_FROM_MONITOR)
        || clip.has(VIEWER_IGNORE)
        || (clip.has(CAN_INCLUDE_IN_HISTORY) && clip.data(CAN_INCLUDE_IN_HISTORY).as_deref() != Some(&[1, 0, 0, 0]))
}

/// ③ REQ-216 to REQ-219, first match wins. A bitmap with a side of 0 is no bitmap: the rest of the content
/// decides, as if it were absent (REQ-217).
pub fn classify(shape: &Shape) -> Result<Kind, Skip> {
    let text_blank = shape.text.is_none_or(|t| t.blank);
    let bitmap = shape.bitmap.is_some_and(|(w, h)| w > 0 && h > 0);
    if shape.file_paths > 0 {
        Ok(Kind::Files)
    } else if bitmap && text_blank {
        Ok(Kind::Image)
    } else if !text_blank {
        Ok(Kind::Text)
    } else if shape.text.is_some() {
        Err(Skip::Blank)
    } else {
        Err(Skip::Unsupported)
    }
}

/// ④ The amount of the chosen kind the shape shows.
pub fn shape_amount(shape: &Shape, kind: Kind) -> u64 {
    match kind {
        Kind::Text => shape.text.map_or(0, |t| t.utf8_bytes),
        Kind::Image => shape.bitmap.map_or(0, |(w, h)| metered(w, h)),
        Kind::Files => u64::from(shape.file_paths),
    }
}

/// ④ REQ-239, REQ-240, REQ-242: a size equal to the limit is collected.
pub fn within_limit(kind: Kind, amount: u64, s: &ClipSettings) -> bool {
    let limit = match kind {
        Kind::Text => s.text_limit,
        Kind::Image => s.image_limit,
        Kind::Files => u64::from(s.file_list_limit),
    };
    amount <= limit
}

/// ① to ④, and the read of the content. The content is checked again after the read, so an oversized or
/// mismatched content never reaches the history even if the clipboard changed between the two reads.
pub(crate) fn screen(clip: &impl Clipboard, s: &ClipSettings) -> Result<Content, Skip> {
    if !s.record {
        return Err(Skip::Off);
    }
    if sensitive(clip) {
        return Err(Skip::Sensitive);
    }
    let shape = clip.shape();
    let kind = classify(&shape)?;
    if !within_limit(kind, shape_amount(&shape, kind), s) {
        return Err(Skip::TooLarge);
    }
    let content = clip.read(kind).filter(|c| c.kind() == kind).ok_or(Skip::Unreadable)?;
    if !within_limit(kind, content.measure().amount(), s) {
        return Err(Skip::TooLarge);
    }
    Ok(content)
}
