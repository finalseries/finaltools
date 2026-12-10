//! The tap: what 03 may bring in from the last copy (03's REQ-325 to REQ-327, SAFE-303).
//!
//! The clipboard thread fills it right after a read that passed stages ② to ④ (REQ-214), after `CloseClipboard`
//! and before the engine sees the copy, with recording on or off. The launcher empties it at a summon with
//! [`Tap::take`]. Nothing here is written anywhere, and nothing here is logged.
//!
//! **One copy.** An update made while a program owns the clipboard is a new copy, whatever its content. An update
//! with no owner whose content equals the last copy's is that copy continuing (a late-rendering program's exit,
//! design.md S3): it keeps the copy's time and "brought in already". An update with no owner and new content is
//! decided by [`unowned_new_copy_time`]. A continuation can only keep an older time or a set flag, so a wrong
//! match gives "nothing attached", never a stale copy.
//!
//! **Time.** The message clock: the tick count of the update message that announced the number
//! (`GetMessageTime`), compared with the summon message's, wrapping. A number handled before its update message
//! takes the time when the message comes; a number whose message never comes has no time and is never brought in.
//!
//! **The mark.** What is kept of the last copy once its content is gone: its number, time, flags and a 64-bit
//! hash of the content under keys random to this process. It survives bring-in switched off and on, so the
//! once-rule never resets. The content itself lives until it is taken, until its age passes the limit, until the
//! next number is seen or heard, or until bring-in is switched off.
//!
//! **The end.** A mark that is not over always has its end scheduled: the clipboard thread's expiry timer is armed
//! for its time plus the limit, whether or not it still holds content, and when that passes the mark is over for
//! good. Any change of the limit, bring-in switched off included, makes it over at once, as does a timer that could
//! not be armed ([`Tap::unscheduled`]). So no mark can wait unseen for the tick count to come round again, and no
//! limit can make a copy eligible again.

use std::fmt;
use std::hash::{BuildHasher, Hash, RandomState};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use ft_clip_core::content::Content;
use ft_clip_core::settings::ClipSettings;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::io::{attempt_at, capture_for_tap, READ_DEADLINE_MS};

/// A moment on the message clock: milliseconds of the system tick count, wrapping.
pub type Tick = u32;

/// Posted to the clipboard thread's window when the limit changed: it drops what is now too old and re-arms
/// its expiry timer.
pub(crate) const WM_TAP: u32 = WM_APP + 2;

/// `CF_HDROP`.
const HDROP: u32 = 15;

/// What may be attached: text, or the paths of a file list. Never a picture.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Brought {
    Text(String),
    Files(Vec<String>),
}

impl Brought {
    /// Text and files; `None` for a picture.
    pub(crate) fn of(content: &Content) -> Option<Brought> {
        match content {
            Content::Text(t) => Some(Brought::Text(String::from_utf16_lossy(t.units()))),
            Content::Files(f) => Some(Brought::Files(f.paths().iter().map(|p| p.path.clone()).collect())),
            Content::Image(_) => None,
        }
    }
}

impl fmt::Debug for Brought {
    /// The kind and a count, never the content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Brought::Text(t) => write!(f, "Text({} chars)", t.chars().count()),
            Brought::Files(p) => write!(f, "Files({})", p.len()),
        }
    }
}

/// What a summon takes: the copy and its age at the summon.
#[derive(Debug)]
pub struct Offered {
    pub age_ms: u32,
    pub content: Brought,
}

/// Who owned the clipboard when its number was read (`GetClipboardOwner`, then the number read again).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Owner {
    /// Another program's window.
    Program,
    /// No window owns the clipboard.
    None,
    /// The clipboard thread's own window: this program's write.
    Us,
    /// The number moved while the owner was read: that number is no longer current.
    Unknown,
}

/// When a copy was made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum When {
    /// The time of its update message.
    At(Tick),
    /// Read before its update message came, at the given moment: the message gives the time.
    Awaits(Tick),
    /// Not known: never brought in.
    Never,
}

/// The one rule item 2 of the design decided: an update with no clipboard owner and content that is not the last
/// copy's is a new copy, timed by its update message ("lenient"). The other answer ("strict") returns
/// [`When::Never`]: such a copy would never be brought in.
fn unowned_new_copy_time(timed: When) -> When {
    timed
}

/// The last copy the tap saw.
struct Mark {
    seq: u32,
    when: When,
    digest: u64,
    /// Brought in, older than the limit, never timed, the limit changed since, or its end could not be scheduled:
    /// never offered again.
    over: bool,
    /// An owned update of another number came since: no later update continues this copy.
    superseded: bool,
    content: Option<Brought>,
}

#[derive(Default)]
struct State {
    /// Moves at every change of the limit: a read that began before a change keeps no content after it.
    generation: u64,
    heard: Option<(u32, Tick)>,
    seen: Option<(u32, Owner)>,
    mark: Option<Mark>,
}

/// See the module documentation. Shared by the launcher's window thread and the clipboard thread.
pub struct Tap {
    /// 0: bring-in is off.
    limit_ms: AtomicU32,
    /// The clipboard thread's window, once it listens; 0 before.
    io_window: AtomicIsize,
    keys: RandomState,
    state: Mutex<State>,
}

impl Default for Tap {
    fn default() -> Tap {
        Tap { limit_ms: AtomicU32::new(0), io_window: AtomicIsize::new(0), keys: RandomState::new(), state: Mutex::new(State::default()) }
    }
}

impl fmt::Debug for Tap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tap").field("limit_ms", &self.limit_ms.load(Ordering::SeqCst)).finish_non_exhaustive()
    }
}

/// How old something at `at` is at `now`, on the wrapping message clock; negative when `at` is later.
fn age(now: Tick, at: Tick) -> i32 {
    now.wrapping_sub(at) as i32
}

impl Tap {
    /// Sets the bring-in limit; `None` is off. Any change of the limit, off included, makes the mark over and drops
    /// its content, and keeps the mark, so a copy brought in before is not brought in again; the copy made just
    /// before the change is never brought in. A want of the limit already in force changes nothing.
    pub fn want(&self, limit: Option<Duration>) {
        let ms = limit.map_or(0, |d| d.as_millis().clamp(1, i32::MAX as u128) as u32);
        {
            // Under the lock, so a read handed over meanwhile sees the change when it installs (see `put`).
            let mut s = self.lock();
            if self.limit_ms.swap(ms, Ordering::SeqCst) != ms {
                s.generation = s.generation.wrapping_add(1);
                // No limit decides for a copy read under another: neither a longer one, which could make a copy
                // the old one ended eligible again, nor a shorter one.
                if let Some(m) = s.mark.as_mut() {
                    m.over = true;
                    m.content = None;
                }
            }
        }
        let hwnd = self.io_window.load(Ordering::SeqCst);
        if hwnd != 0 {
            // SAFETY: posting to the clipboard thread's window; a window that is gone only makes this fail.
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_TAP, WPARAM(0), LPARAM(0)) };
        }
    }

    /// The copy kept for a summon made at `summon`, given up to the caller: only when it is still on the
    /// clipboard, has a known time, is not older than the limit, and was not brought in before.
    pub fn take(&self, summon: Tick) -> Option<Offered> {
        self.take_at(clipboard_number(), summon)
    }

    pub(crate) fn listen(&self, hwnd: isize) {
        self.io_window.store(hwnd, Ordering::SeqCst);
    }

    /// The clipboard thread's window `hwnd` is being destroyed: limit changes are no longer posted to it.
    pub(crate) fn unlisten(&self, hwnd: isize) {
        let _ = self.io_window.compare_exchange(hwnd, 0, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// Whether a clipboard thread's window takes the limit changes. For tests.
    #[doc(hidden)]
    pub fn listening(&self) -> bool {
        self.io_window.load(Ordering::SeqCst) != 0
    }

    pub(crate) fn wanted(&self) -> bool {
        self.limit() > 0
    }

    fn limit(&self) -> i32 {
        self.limit_ms.load(Ordering::SeqCst) as i32
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The update message for number `n`, posted at `at`. The first time heard for a number is kept: a message
    /// handled after the number moved on gives the newer number an older time, never a newer one.
    pub(crate) fn heard(&self, n: u32, at: Tick) {
        let mut s = self.lock();
        let first = match s.heard {
            Some((seq, t)) if seq == n => t,
            _ => at,
        };
        s.heard = Some((n, first));
        if let Some(m) = s.mark.as_mut() {
            if m.seq != n {
                m.content = None;
            } else if let When::Awaits(_) = m.when {
                m.when = When::At(first);
            }
        }
    }

    /// Number `n` is being handled and its clipboard owner was read. An owned update of another number than the
    /// mark's supersedes the mark: its owner lost the clipboard and cannot render it again.
    pub(crate) fn seen(&self, n: u32, owner: Owner) {
        let mut s = self.lock();
        s.seen = Some((n, owner));
        if let Some(m) = s.mark.as_mut() {
            if m.seq != n {
                m.content = None;
                if matches!(owner, Owner::Program | Owner::Us) {
                    m.superseded = true;
                }
            }
        }
    }

    /// A read of number `n` that passed ② to ④, at `now`. Returns the milliseconds until the mark is due to go
    /// over, for the expiry timer; `None` when it is over.
    pub(crate) fn put(&self, n: u32, brought: Brought, now: Tick) -> Option<u32> {
        self.put_between(n, brought, now, || {})
    }

    /// [`Tap::put`], with `between` run after the limit is read and the content hashed, before the content is
    /// installed: where a test puts the limit changes a race can bring. A change of the limit in between loses this
    /// copy: the mark is still made, so the once-rule holds, but over and without content, as bring-in switched off
    /// makes it.
    fn put_between(&self, n: u32, brought: Brought, now: Tick, between: impl FnOnce()) -> Option<u32> {
        let generation = {
            let s = self.lock();
            if self.limit() == 0 {
                return None;
            }
            s.generation
        };
        let digest = self.keys.hash_one(&brought);
        between();
        let mut s = self.lock();
        let limit = self.limit();
        let unchanged = s.generation == generation;
        let owner = s.seen.filter(|(seq, _)| *seq == n).map_or(Owner::Unknown, |(_, o)| o);
        let heard = s.heard.filter(|(seq, _)| *seq == n).map(|(_, t)| t);
        let timed = heard.map_or(When::Awaits(now), When::At);
        let continuing = owner == Owner::None && s.mark.as_ref().is_some_and(|m| !m.superseded && m.digest == digest);
        if continuing {
            let m = s.mark.as_mut()?;
            m.seq = n;
            // A continued copy keeps its own time; one still waiting for it never takes the render's.
            if let When::Awaits(_) = m.when {
                m.when = When::Never;
            }
        } else {
            let when = match owner {
                Owner::Program => timed,
                Owner::None => unowned_new_copy_time(timed),
                Owner::Us | Owner::Unknown => When::Never,
            };
            s.mark = Some(Mark { seq: n, when, digest, over: false, superseded: false, content: None });
        }
        let m = s.mark.as_mut()?;
        m.content = Some(brought);
        m.over |= !unchanged;
        keep_or_drop(m, now, limit)
    }

    /// The expiry timer could not be armed for the end [`Tap::put`] or [`Tap::expire`] asked for: the mark is over
    /// at once and its content gone, since nothing would end it.
    pub(crate) fn unscheduled(&self) {
        if let Some(m) = self.lock().mark.as_mut() {
            m.over = true;
            m.content = None;
        }
    }

    /// Makes the mark over once its time plus the limit has passed; returns the milliseconds until that is due,
    /// while it is not over.
    pub(crate) fn expire(&self, now: Tick) -> Option<u32> {
        let limit = self.limit();
        let mut s = self.lock();
        let m = s.mark.as_mut()?;
        keep_or_drop(m, now, limit)
    }

    /// [`Tap::take`] with the clipboard's number passed in.
    pub(crate) fn take_at(&self, current: u32, summon: Tick) -> Option<Offered> {
        let mut s = self.lock();
        let limit = self.limit();
        if limit == 0 {
            return None;
        }
        let m = s.mark.as_mut()?;
        keep_or_drop(m, summon, limit);
        let When::At(t) = m.when else { return None };
        let a = age(summon, t);
        if m.seq != current || m.over || a < 0 || a > limit {
            return None;
        }
        let content = m.content.take()?;
        m.over = true;
        Some(Offered { age_ms: a as u32, content })
    }
}

/// Applies the limit to the mark at `now` and returns the milliseconds until the mark is due to go over, for the
/// expiry timer: `Some` exactly while it is not over, whether or not it holds content. A mark is over once taken,
/// once its time plus the limit has passed, when it has no time, or when bring-in is off; it never comes back, and
/// an over mark holds no content. A time that looks later than `now` counts as age 0 here (a summon made before the
/// copy refuses it in [`Tap::take_at`]); no arithmetic here can overflow.
fn keep_or_drop(m: &mut Mark, now: Tick, limit: i32) -> Option<u32> {
    let left = match m.when {
        _ if m.over || limit <= 0 => -1,
        When::At(t) | When::Awaits(t) => i64::from(limit) - i64::from(age(now, t).max(0)),
        When::Never => -1,
    };
    if left < 0 {
        m.over = true;
        m.content = None;
        return None;
    }
    // 0 ≤ left ≤ limit ≤ i32::MAX here.
    Some(left as u32 + 1)
}

/// The clipboard's sequence number. A plain query: the clipboard is not opened.
pub fn clipboard_number() -> u32 {
    // SAFETY: a plain query.
    unsafe { GetClipboardSequenceNumber() }
}

/// Whether the clipboard holds a file list. A plain query: the clipboard is not opened.
pub fn offers_files() -> bool {
    // SAFETY: a plain query.
    unsafe { IsClipboardFormatAvailable(HDROP) }.is_ok()
}

/// The paths of the file list a paste key asked for (03's REQ-328), read on the calling thread through 02's
/// stages ② to ④. `None` when the clipboard's number is no longer `number`, the one seen at the key, when the
/// list carries 02's marks or is over its limit, or when the clipboard stayed busy past the read deadline.
pub fn read_files_for_paste(settings: &ClipSettings, number: u32) -> Option<Vec<String>> {
    let start = std::time::Instant::now();
    let mut n = 0;
    loop {
        // SAFETY: opened with no window on this thread; closed below on every path.
        if unsafe { OpenClipboard(None) }.is_ok() {
            break;
        }
        n += 1;
        let at = attempt_at(n, READ_DEADLINE_MS)?;
        std::thread::sleep(Duration::from_millis(at).saturating_sub(start.elapsed()));
    }
    let files = (clipboard_number() == number)
        .then(|| capture_for_tap(settings))
        .flatten()
        .and_then(|c| match Brought::of(&c) {
            Some(Brought::Files(p)) => Some(p),
            _ => None,
        });
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    files
}

#[cfg(test)]
mod tests;
