//! The tap's copy rule, driven by plain calls with the clipboard's number and the message clock passed in: the
//! scenarios of the design (S1 to S8, the reviewers' traces) and a search over random orders against a clipboard
//! that keeps the truth.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use super::*;

fn tap(limit: u32) -> Tap {
    let t = Tap::default();
    t.limit_ms.store(limit, Ordering::SeqCst);
    t
}

fn text(s: &str) -> Brought {
    Brought::Text(s.into())
}

/// One update heard, seen and read in the usual order.
fn copy(t: &Tap, n: u32, at: Tick, owner: Owner, c: &str) {
    t.heard(n, at);
    t.seen(n, owner);
    t.put(n, text(c), at + 2);
}

fn take(t: &Tap, current: u32, now: Tick) -> Option<(u32, String)> {
    t.take_at(current, now).map(|o| match o.content {
        Brought::Text(s) => (o.age_ms, s),
        Brought::Files(p) => (o.age_ms, p.join("|")),
    })
}

fn attached(c: &str, age: u32) -> Option<(u32, String)> {
    Some((age, c.into()))
}

#[test]
fn k12_an_owned_copy_within_the_limit_is_taken_with_its_age() {
    let t = tap(3000);
    copy(&t, 10, 1000, Owner::Program, "hello");
    assert_eq!(take(&t, 10, 1500), attached("hello", 500));
}

#[test]
fn k12_a_deliberate_re_copy_of_the_same_text_is_a_new_copy() {
    // S1 and S2: an hour apart, with a picture, a marked copy and a take of this program between.
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "hello");
    assert_eq!(take(&t, 10, 500), attached("hello", 500));
    t.heard(11, 60_000);
    t.seen(11, Owner::Program);
    t.heard(12, 120_000);
    t.seen(12, Owner::Program);
    t.heard(13, 180_000);
    t.seen(13, Owner::Us);
    copy(&t, 14, 3_600_000, Owner::Program, "hello");
    assert_eq!(take(&t, 14, 3_600_500), attached("hello", 500));
    copy(&t, 15, 4_000_000, Owner::Program, "hello");
    assert_eq!(take(&t, 15, 4_000_300), attached("hello", 300), "never summoned between: still a new copy");
}

#[test]
fn k13_a_copy_is_brought_in_once() {
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "once");
    assert!(take(&t, 10, 500).is_some());
    assert_eq!(take(&t, 10, 600), None);
}

#[test]
fn k13_an_exit_render_continues_the_copy_and_keeps_its_time_and_once() {
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "late");
    assert!(take(&t, 10, 500).is_some());
    copy(&t, 11, 900, Owner::None, "late");
    assert_eq!(take(&t, 11, 1000), None, "brought in already");
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "late");
    copy(&t, 11, 2900, Owner::None, "late");
    assert_eq!(take(&t, 11, 2950), attached("late", 2950), "not brought before: the copy's own time");
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "late");
    copy(&t, 11, 3_600_000, Owner::None, "late");
    assert_eq!(take(&t, 11, 3_601_000), None, "an hour old");
}

#[test]
fn a_repeat_of_the_marks_own_number_does_not_supersede_it() {
    // Two update messages read the same number; then the program exits (amendment 1).
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "twice");
    t.heard(10, 5);
    t.seen(10, Owner::Program);
    assert!(take(&t, 10, 500).is_some());
    copy(&t, 11, 3_600_000, Owner::None, "twice");
    assert_eq!(take(&t, 11, 3_601_000), None);
}

#[test]
fn a_continued_copy_waiting_for_its_time_never_takes_the_renders() {
    // Read with no message (it was lost), continued by a render read before its own message (amendment 2).
    let t = tap(3000);
    t.seen(10, Owner::Program);
    t.put(10, text("old"), 1_000_000);
    t.seen(11, Owner::None);
    t.put(11, text("old"), 1_001_000);
    t.heard(11, 1_001_000);
    assert_eq!(take(&t, 11, 1_001_100), None);
}

#[test]
fn k14_a_copy_older_than_the_limit_is_not_taken_and_the_limit_is_inclusive() {
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "x");
    assert_eq!(take(&t, 10, 3000), attached("x", 3000));
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "x");
    assert_eq!(take(&t, 10, 3001), None);
}

#[test]
fn the_time_is_the_update_messages_not_the_handling() {
    // The update was queued five seconds before the thread handled it.
    let t = tap(3000);
    t.heard(10, 0);
    t.seen(10, Owner::Program);
    t.put(10, text("hello"), 5000);
    assert_eq!(take(&t, 10, 5001), None);
}

#[test]
fn a_number_read_before_its_message_takes_the_messages_time() {
    let t = tap(3000);
    t.seen(30, Owner::Program);
    t.put(30, text("fresh"), 1);
    t.heard(30, 0);
    assert_eq!(take(&t, 30, 200), attached("fresh", 200));
}

#[test]
fn a_number_whose_message_never_comes_is_never_taken() {
    let t = tap(3000);
    t.seen(40, Owner::Program);
    assert!(t.put(40, text("away"), 0).is_some(), "kept while it waits");
    assert_eq!(take(&t, 40, 100), None);
    assert_eq!(t.expire(3001), None, "gone once the limit has passed since the read");
}

#[test]
fn the_content_goes_at_the_limit_without_a_summon() {
    let t = tap(3000);
    t.heard(10, 0);
    t.seen(10, Owner::Program);
    assert_eq!(t.put(10, text("x"), 2), Some(2999));
    assert_eq!(t.expire(3000), Some(1));
    assert_eq!(t.expire(3001), None);
    assert!(t.lock().mark.as_ref().is_some_and(|m| m.content.is_none()));
}

#[test]
fn a_shorter_limit_drops_at_once() {
    let t = tap(10_000);
    copy(&t, 10, 0, Owner::Program, "hello");
    t.limit_ms.store(1000, Ordering::SeqCst);
    assert_eq!(t.expire(500), Some(501));
    assert_eq!(t.expire(1001), None);
    assert_eq!(take(&t, 10, 1001), None);
}

#[test]
fn bring_in_off_drops_the_content_and_keeps_the_once_rule() {
    // S4: copy, brought, off and on, the source exits.
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "once");
    assert!(take(&t, 10, 500).is_some());
    t.want(None);
    t.want(Some(Duration::from_secs(3)));
    copy(&t, 11, 60_000, Owner::None, "once");
    assert_eq!(take(&t, 11, 61_000), None);
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "kept");
    t.want(None);
    assert!(t.lock().mark.as_ref().is_some_and(|m| m.content.is_none()), "off drops the content");
    assert_eq!(take(&t, 10, 100), None);
}

#[test]
fn the_next_number_drops_the_content() {
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "x");
    t.heard(11, 100);
    assert!(t.lock().mark.as_ref().is_some_and(|m| m.content.is_none()));
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "x");
    t.seen(11, Owner::Us);
    assert!(t.lock().mark.as_ref().is_some_and(|m| m.content.is_none()), "a take of this program");
}

#[test]
fn only_the_current_number_is_taken() {
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "x");
    assert_eq!(take(&t, 11, 100), None);
}

#[test]
fn this_programs_writes_and_unknown_owners_are_never_taken() {
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Us, "ours");
    assert_eq!(take(&t, 10, 100), None);
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Unknown, "moved");
    assert_eq!(take(&t, 10, 100), None);
}

#[test]
fn an_unowned_copy_with_new_content_is_a_new_copy() {
    // The lenient rule (S3, S7): timed by its update message.
    let t = tap(3000);
    copy(&t, 21, 3_600_000, Owner::None, "an hour old");
    assert_eq!(take(&t, 21, 3_601_000), attached("an hour old", 1000));
    let t = tap(3000);
    copy(&t, 10, 0, Owner::None, "same");
    assert_eq!(take(&t, 10, 300), attached("same", 300));
    copy(&t, 11, 2000, Owner::None, "same");
    assert_eq!(take(&t, 11, 2300), None, "the same text with no owner continues the copy");
}

#[test]
fn an_owned_re_announcement_is_a_new_copy() {
    // S6, accepted: it looks like a deliberate re-copy.
    let t = tap(3000);
    copy(&t, 10, 0, Owner::Program, "synced");
    assert!(take(&t, 10, 500).is_some());
    copy(&t, 11, 3_600_000, Owner::Program, "synced");
    assert_eq!(take(&t, 11, 3_601_000), attached("synced", 1000));
}

#[test]
fn ages_wrap_with_the_tick_count_and_a_later_copy_is_not_taken() {
    let t = tap(3000);
    copy(&t, 50, u32::MAX - 100, Owner::Program, "wrap");
    assert_eq!(take(&t, 50, 499), attached("wrap", 600));
    let t = tap(3000);
    copy(&t, 60, 1000, Owner::Program, "late");
    assert_eq!(take(&t, 60, 900), None, "made after the summon key");
    assert_eq!(take(&t, 60, 1100), attached("late", 100), "still there for the next summon");
}

#[test]
fn files_keep_their_paths_and_order() {
    let t = tap(3000);
    t.heard(10, 0);
    t.seen(10, Owner::Program);
    t.put(10, Brought::Files(vec![r"D:\a".into(), r"D:\b c".into()]), 2);
    assert_eq!(take(&t, 10, 10), attached(r"D:\a|D:\b c", 10));
}

#[test]
fn the_debug_output_names_no_content() {
    assert_eq!(format!("{:?}", text("s3cret")), "Text(6 chars)");
    assert_eq!(format!("{:?}", Brought::Files(vec![r"D:\s3cret".into()])), "Files(1)");
}

#[test]
fn a_limit_change_while_a_read_is_installed_keeps_no_content() {
    // The reviewer's trace: the read hashes, bring-in goes off and on, then the read installs.
    let t = tap(3000);
    t.heard(1, 100);
    t.seen(1, Owner::Program);
    t.put_between(1, text("before off"), 102, || {
        t.want(None);
        t.want(Some(Duration::from_secs(3)));
    });
    assert_eq!(take(&t, 1, 200), None, "a read that began before off keeps nothing after it");
    // A shorter limit in between: the same.
    let t = tap(3000);
    t.heard(1, 100);
    t.seen(1, Owner::Program);
    t.put_between(1, text("before shorter"), 102, || t.want(Some(Duration::from_secs(1))));
    assert_eq!(take(&t, 1, 200), None, "a read that began before a shorter limit keeps nothing after it");
    // A want of the limit already in force changes nothing.
    let t = tap(3000);
    t.heard(1, 100);
    t.seen(1, Owner::Program);
    t.put_between(1, text("same limit"), 102, || t.want(Some(Duration::from_secs(3))));
    assert_eq!(take(&t, 1, 200), attached("same limit", 100));
}

#[test]
fn an_expired_or_taken_mark_stays_so_at_any_distance_and_nothing_overflows() {
    const HALF: u32 = 1 << 31;
    for t0 in [1000u32, u32::MAX - 500] {
        let later = |d: u32| t0.wrapping_add(d);
        // At, expired by the timer; At, taken; Awaits, expired with no time.
        let expired = tap(3000);
        copy(&expired, 1, t0, Owner::Program, "expired");
        assert_eq!(expired.expire(later(4000)), None);
        let taken = tap(3000);
        copy(&taken, 1, t0, Owner::Program, "taken");
        assert!(take(&taken, 1, later(500)).is_some());
        let awaited = tap(3000);
        awaited.seen(1, Owner::Program);
        awaited.put(1, text("awaited"), t0);
        assert_eq!(awaited.expire(later(4000)), None);
        // Half a cycle either side, and just past a whole cycle (the tick count wrapped once).
        for d in [HALF - 1, HALF, HALF + 1, 100, 2999, 3000] {
            for (what, t) in [("expired", &expired), ("taken", &taken), ("awaited", &awaited)] {
                assert_eq!(t.expire(later(d)), None, "{what} at +{d}");
                assert_eq!(take(t, 1, later(d)), None, "{what} at +{d}");
                t.heard(1, later(d));
                assert_eq!(take(t, 1, later(d)), None, "{what} after a late message at +{d}");
            }
        }
        // A kept copy whose expiry never ran, half a cycle on: no overflow, and the summon refuses it.
        let kept = tap(3000);
        copy(&kept, 1, t0, Owner::Program, "kept");
        let _ = kept.expire(later(HALF));
        assert_eq!(take(&kept, 1, later(HALF)), None);
    }
}

#[test]
fn the_window_the_limit_changes_go_to_is_forgotten_when_it_is_destroyed() {
    let t = tap(3000);
    t.listen(42);
    t.unlisten(7);
    assert!(t.listening(), "another window's destruction changes nothing");
    t.unlisten(42);
    assert!(!t.listening());
}

/// Whether the tap holds a mark that is not over: one whose end the expiry timer must have scheduled.
fn alive(t: &Tap) -> bool {
    t.lock().mark.as_ref().is_some_and(|m| !m.over)
}

/// A whole tick cycle on from `at`, plus `d`.
fn cycle_on(at: Tick, d: u32) -> Tick {
    at.wrapping_add(d)
}

#[test]
fn a_copy_whose_content_a_limit_change_left_out_is_over_and_no_echo_brings_it_back() {
    // The re-review's trace: an ordinary owner copies B at 100; the limit goes from 3 s to 1 s while the read is
    // handed over. A whole tick cycle and 100 ms on, the owner exits and the clipboard announces the same B with no
    // owner.
    let t = tap(3000);
    t.heard(1, 100);
    t.seen(1, Owner::Program);
    let armed = t.put_between(1, text("B"), 102, || t.want(Some(Duration::from_secs(1))));
    assert!(!alive(&t) && armed.is_none(), "the copy is lost at once: no mark waits without an end");
    t.heard(2, cycle_on(100, 100));
    t.seen(2, Owner::None);
    t.put(2, text("B"), cycle_on(100, 102));
    assert_eq!(take(&t, 2, cycle_on(100, 202)), None, "a copy a cycle old is never offered");
}

#[test]
fn a_copy_dropped_by_off_and_on_is_over_and_no_echo_brings_it_back() {
    // Bring-in off and on again before the clipboard thread handles either change, then the same echo a cycle on.
    let t = tap(3000);
    copy(&t, 1, 100, Owner::Program, "B");
    t.want(None);
    t.want(Some(Duration::from_secs(3)));
    assert_eq!(t.expire(150), None, "the change handled late: the mark is over, nothing to schedule");
    assert!(!alive(&t));
    t.heard(2, cycle_on(100, 100));
    t.seen(2, Owner::None);
    t.put(2, text("B"), cycle_on(100, 102));
    assert_eq!(take(&t, 2, cycle_on(100, 202)), None);
}

#[test]
fn a_mark_whose_content_the_next_number_dropped_keeps_its_end() {
    // B is copied at 100; a picture (never handed to the tap) follows and drops B's content. The timer still ends
    // B's mark at its time plus the limit, so an echo of B a cycle on is not B continuing.
    let t = tap(3000);
    copy(&t, 1, 100, Owner::Program, "B");
    t.heard(2, 500);
    let due = t.expire(500).expect("B's mark is not over yet: its end stays scheduled");
    assert_eq!(due, 2601, "just past B's time (100) plus the limit");
    assert_eq!(t.expire(500 + due), None);
    assert!(!alive(&t), "over at its end, for good");
    t.heard(3, cycle_on(100, 100));
    t.seen(3, Owner::None);
    t.put(3, text("B"), cycle_on(100, 102));
    assert_eq!(take(&t, 3, cycle_on(100, 202)), None);
}

#[test]
fn a_delayed_copy_whose_source_exits_inside_the_limit_is_still_offered() {
    // The deliberate case: the owner renders at its exit, before any summon; the next number dropped the content
    // and the continuation puts it back. The timer kept the mark's end all along.
    let t = tap(3000);
    copy(&t, 1, 100, Owner::Program, "B");
    t.heard(2, 900);
    assert!(t.expire(900).is_some());
    t.seen(2, Owner::None);
    assert!(t.put(2, text("B"), 902).is_some());
    assert_eq!(take(&t, 2, 1500), attached("B", 1400));
}

#[test]
fn a_shorter_then_longer_limit_before_the_messages_are_handled_ends_the_copy() {
    // The second re-review's first trace: B at 100 under ten seconds; at 2100 the limit goes to one second (B is
    // already too old for it), at 2200 back to ten, before the clipboard thread handles either change.
    let t = tap(10_000);
    copy(&t, 1, 100, Owner::Program, "B");
    t.want(Some(Duration::from_secs(1)));
    t.want(Some(Duration::from_secs(10)));
    assert_eq!(t.expire(2250), None, "both changes handled: nothing left to schedule");
    assert_eq!(take(&t, 1, 2300), None, "no limit makes the copy eligible again");
}

#[test]
fn a_longer_limit_just_after_the_old_deadline_ends_the_copy() {
    // The second trace: under one second B's end is due at 1101; the limit rises at 1102, before the timer comes.
    let t = tap(1000);
    t.heard(1, 100);
    t.seen(1, Owner::Program);
    assert_eq!(t.put(1, text("B"), 102), Some(999), "due at 1101");
    t.want(Some(Duration::from_secs(10)));
    assert_eq!(t.expire(1103), None, "the late timer finds the copy over");
    assert_eq!(take(&t, 1, 1110), None);
}

#[test]
fn a_longer_limit_well_inside_the_old_one_ends_the_copy() {
    let t = tap(3000);
    copy(&t, 1, 100, Owner::Program, "B");
    t.want(Some(Duration::from_secs(10)));
    assert!(!alive(&t), "over at the call");
    assert_eq!(take(&t, 1, 600), None, "the copy made just before the change is not brought in");
    // A later copy is brought in under the new limit as usual.
    copy(&t, 2, 700, Owner::Program, "C");
    assert_eq!(take(&t, 2, 5700), attached("C", 5000));
}

#[test]
fn a_want_of_the_limit_in_force_keeps_the_copy() {
    let t = tap(3000);
    copy(&t, 1, 100, Owner::Program, "B");
    t.want(Some(Duration::from_secs(3)));
    assert!(alive(&t));
    assert!(t.expire(150).is_some(), "its end is still scheduled");
    assert_eq!(take(&t, 1, 600), attached("B", 500));
}

#[test]
fn a_timer_that_cannot_be_armed_ends_the_copy() {
    let t = tap(3000);
    t.heard(1, 100);
    t.seen(1, Owner::Program);
    assert!(t.put(1, text("B"), 102).is_some(), "an end to schedule");
    // `SetTimer` returned zero.
    t.unscheduled();
    assert!(!alive(&t), "over at once, its content gone");
    assert!(t.lock().mark.as_ref().is_some_and(|m| m.content.is_none()));
    assert_eq!(take(&t, 1, 200), None);
    // Its source rendering at exit, inside the limit, does not bring it back.
    t.heard(2, 300);
    t.seen(2, Owner::None);
    assert_eq!(t.put(2, text("B"), 302), None);
    assert_eq!(take(&t, 2, 400), None);
}

// ---------------------------------------------------------------------------------------------- random orders

/// Who wrote what the clipboard holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Writer {
    Program,
    Nobody,
    Us,
}

/// One copy, as it really happened, on the oracle's own clock: plain milliseconds that never wrap.
struct Truth {
    at: u64,
    /// Since when the clipboard has held this text without a break: the copy's own moment, or, for a copy of the
    /// text the clipboard already held, that earlier moment. A copy "made after the summon" is one whose text the
    /// clipboard did not hold at the summon.
    held_since: u64,
    by: Writer,
    brought: bool,
    /// The tap read the copy's own update while it wanted copies: it holds a mark for it.
    marked: bool,
    /// The post time of the oldest update message still unhandled when this copy's number was first heard, when
    /// that message was an earlier write's: the tap holds that older time for this copy (the first time heard
    /// wins, older being the safe side for the limit), owned copies included.
    told_from: Option<u64>,
    /// A copy with no owner of the text the tap last read, after a copy the tap never read: to the tap it is the
    /// copy it read, continuing. Holds the moment that read copy was first on the clipboard (or the older time the
    /// tap may hold for it): no summon before it can be forgiven.
    echo_from: Option<u64>,
    /// The count of limit changes when the tap first accepted a read of this copy.
    read_gen: Option<u32>,
}

/// A clipboard that keeps the truth, and a clipboard thread that drives the tap as `clip-io` does. The tap is given
/// the message clock (`base` plus the plain clock, wrapping); the oracle never asks the tap for a time, an age, a
/// limit or who made a copy.
struct World {
    base: Tick,
    clock: u64,
    limit: i64,
    seq: u32,
    /// `None`: a picture, or anything else the tap is never given.
    text: Option<&'static str>,
    writer: Writer,
    copies: Vec<Truth>,
    current: usize,
    /// Update messages not handled yet, by the plain time they were posted.
    queue: VecDeque<u64>,
    handled: u32,
    /// The text of the last read the tap accepted, and the earliest moment the tap may hold for that copy.
    last_read: Option<(&'static str, u64)>,
    /// How many times the limit changed to another value.
    changes: u32,
    /// When the clipboard thread's expiry timer is due, on the plain clock, as the tap last asked.
    timer: Option<u64>,
    /// A limit change posted to the clipboard thread and not handled yet (`WM_TAP`).
    tap_posted: bool,
    steps: Vec<String>,
}

impl World {
    fn new(base: Tick) -> World {
        let clock = 4_000_000;
        World {
            base,
            clock,
            limit: 3000,
            seq: 100,
            text: Some("before"),
            writer: Writer::Program,
            copies: vec![Truth {
                at: clock - 3_600_000,
                held_since: clock - 3_600_000,
                by: Writer::Program,
                brought: false,
                marked: false,
                told_from: None,
                echo_from: None,
                read_gen: None,
            }],
            last_read: None,
            changes: 0,
            timer: None,
            tap_posted: false,
            current: 0,
            queue: VecDeque::new(),
            handled: 100,
            steps: Vec::new(),
        }
    }

    fn tick(&self, at: u64) -> Tick {
        self.base.wrapping_add(at as u32)
    }

    fn now(&self) -> Tick {
        self.tick(self.clock)
    }

    /// A write: the number moves and an update message is queued with the time of now. A render of the same
    /// copy is not a new copy.
    fn write(&mut self, text: Option<&'static str>, writer: Writer, new_copy: bool) {
        self.seq += 1;
        if new_copy {
            // The clipboard keeps holding the same text, whoever wrote it again.
            let same = text.is_some() && text == self.text;
            let before = &self.copies[self.current];
            // An echo, and one continuing (the same text again with no owner).
            let echo_from = match self.last_read {
                _ if writer != Writer::Nobody || text.is_none() => None,
                _ if same => before.echo_from,
                Some((read, from)) if text == Some(read) => Some(from),
                _ => None,
            };
            let held_since = if same { before.held_since } else { self.clock };
            let told_from = if same && writer == Writer::Nobody { before.told_from } else { None };
            self.text = text;
            let truth = Truth { at: self.clock, held_since, by: writer, brought: false, marked: false, told_from, echo_from, read_gen: None };
            self.copies.push(truth);
            self.current = self.copies.len() - 1;
        }
        self.writer = writer;
        self.queue.push_back(self.clock);
        self.steps.push(format!("write {:?} {:?} new {} seq {} at {}", text, writer, new_copy, self.seq, self.clock));
    }

    fn owner(&self) -> Owner {
        match self.writer {
            Writer::Program => Owner::Program,
            Writer::Nobody => Owner::None,
            Writer::Us => Owner::Us,
        }
    }

    /// The next update message, handled now for the number current now.
    fn message(&mut self, t: &Tap) {
        if let Some(at) = self.queue.pop_front() {
            let truth = &mut self.copies[self.current];
            if at < truth.at && truth.told_from.is_none() {
                truth.told_from = Some(at);
            }
            self.steps.push(format!("message at {at} for seq {}", self.seq));
            t.heard(self.seq, self.tick(at));
            let due = t.expire(self.now());
            self.arm(due);
            self.handle(t);
        }
    }

    /// `handle_number`: seen, then read unless it is this program's own write or nothing the tap takes.
    fn handle(&mut self, t: &Tap) {
        let n = self.seq;
        self.steps.push(format!("handle seq {n} handled {}", self.handled));
        t.seen(n, self.owner());
        if n == self.handled {
            return;
        }
        self.handled = n;
        if self.writer != Writer::Us {
            if let Some(c) = self.text {
                let due = t.put(n, text(c), self.now());
                self.arm(due);
                if self.limit > 0 {
                    // The tap accepted it (with bring-in off it takes nothing).
                    let truth = &mut self.copies[self.current];
                    truth.marked |= self.writer == truth.by;
                    truth.read_gen.get_or_insert(self.changes);
                    self.last_read = Some((c, truth.told_from.unwrap_or(truth.held_since).min(truth.held_since)));
                }
            }
        }
    }
}

impl World {
    /// `arm_tap`: the expiry timer due in `ms` from now, or stopped.
    fn arm(&mut self, ms: Option<u32>) {
        self.timer = ms.map(|ms| self.clock + u64::from(ms.max(1)));
    }

    /// `WM_TAP`, when a limit change was posted.
    fn limit_changed(&mut self, t: &Tap) {
        if std::mem::take(&mut self.tap_posted) {
            self.steps.push(format!("WM_TAP at {}", self.clock));
            let due = t.expire(self.now());
            self.arm(due);
        }
    }

    /// `ms` of plain time pass, the expiry timer firing `late` after it is due when that is still inside them.
    fn pass(&mut self, t: &Tap, ms: u64, late: u64) {
        let until = self.clock + ms;
        while let Some(due) = self.timer.filter(|due| due + late <= until) {
            self.clock = due + late;
            self.steps.push(format!("timer at {}", self.clock));
            self.timer = None;
            let due = t.expire(self.now());
            self.arm(due);
        }
        self.clock = until;
        self.steps.push(format!("clock {}", self.clock));
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % u64::from(n)) as u32
    }
}

/// Over random orders of owned and unowned copies, pictures, exit renders, takes of this program, update
/// messages handled late or lost, catch-ups, time and limit changes and summons (some of them made before the
/// latest copy): a copy is never offered older than the limit, made after the summon, twice, or as this program's;
/// and nothing offered differs from what the clipboard holds.
///
/// Accepted, named here:
/// - (the lenient rule, item 2 of the design) an owned copy whose own update the tap never read (made before the
///   tap was on, with bring-in off, or its read lost) comes back as a new copy with no owner when its source renders
///   at exit, and may be brought in once, old or again. A copy the tap did read is never offered that way.
/// - (the first time heard wins, owned copies included) when the clipboard thread is behind, a copy's number can
///   first be heard with an earlier write's update message, and the copy keeps that older time: a summon keyed
///   moments before the copy can bring it in. Accepted only as narrow as the rule allows: what is offered is the
///   clipboard's current text, and the summon is no earlier than the oldest update message still unhandled when
///   the copy's number was first heard (the time the tap holds; no copy is ever given a later one).
///
/// And the end of every copy is scheduled: after every step, a mark that is not over has the expiry timer armed,
/// and once the limit has passed with the timer delivered no mark is left not over.
/// No copy read before a change of the limit is offered after it.
/// - (a continuation) a copy with no owner of the text the tap last read, after a copy the tap never read, is to the
///   tap that read copy continuing: a summon made while the unread copy was the clipboard's can bring it in, but
///   never one made before the read copy was on the clipboard.
#[test]
fn over_random_orders_an_owned_copy_is_offered_once_within_the_limit_and_never_ours() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut offered = 0;
    let mut accepted = 0;
    let mut refused_early = 0;
    let mut told_early = 0;
    let mut echoed = 0;
    let mut quiet = 0;
    for _ in 0..300_000 {
        let mut w = World::new(rng.below(u32::MAX));
        let t = tap(3000);
        let texts = ["a", "b"];
        for _ in 0..(3 + rng.below(12)) {
            match rng.below(18) {
                0..=2 => w.write(Some(texts[rng.below(2) as usize]), Writer::Program, true),
                3 => w.write(Some(texts[rng.below(2) as usize]), Writer::Nobody, true),
                4 => w.write(None, Writer::Program, true),
                5 => {
                    if w.writer == Writer::Program {
                        w.write(w.text, Writer::Nobody, false);
                    }
                }
                6 => w.write(Some("taken"), Writer::Us, true),
                7..=9 => w.message(&t),
                10 => {
                    w.steps.push("lose a message".into());
                    w.queue.pop_front();
                }
                11 => {
                    if w.seq != w.handled {
                        w.handle(&t);
                    }
                }
                12 => {
                    let ms = [10u64, 500, 2000, 4000][rng.below(4) as usize];
                    let late = [0u64, 0, 15, 300][rng.below(4) as usize];
                    w.pass(&t, ms, late);
                }
                13 => {
                    let limit = [0, 1000, 3000, 10_000][rng.below(4) as usize];
                    w.changes += u32::from(limit != w.limit);
                    w.limit = limit;
                    t.want((w.limit > 0).then(|| Duration::from_millis(w.limit as u64)));
                    w.steps.push(format!("limit {}", w.limit));
                    w.tap_posted = true;
                    if rng.below(2) == 0 {
                        w.limit_changed(&t);
                    }
                }
                14 => w.limit_changed(&t),
                15 => {
                    // Quiet: the limit passes with nothing but the clipboard thread's own messages.
                    w.limit_changed(&t);
                    let ms = w.limit as u64 + 1;
                    w.pass(&t, ms, 0);
                    quiet += 1;
                    assert!(!alive(&t), "a mark left not over after the limit passed\n{}", w.steps.join("\n"));
                }
                _ => {
                    // The summon's message time: now, or a moment before (the key pressed before the copy landed).
                    let summon = w.clock - [0u64, 0, 0, 1, 40, 700][rng.below(6) as usize];
                    let truth = &mut w.copies[w.current];
                    let true_age = summon as i64 - truth.at as i64;
                    let made_after = summon < truth.held_since;
                    // The first time heard wins: the summon is no earlier than the time the tap holds for the copy.
                    let told = truth.told_from.is_some_and(|from| from <= summon);
                    let got = t.take_at(w.seq, w.base.wrapping_add(summon as u32));
                    w.steps.push(format!("take at {summon}: {:?}", got.as_ref().map(|o| o.age_ms)));
                    let truth = &mut w.copies[w.current];
                    match got {
                        Some(o) => {
                            offered += 1;
                            assert_eq!(o.content, text(w.text.expect("only text is put")), "what the clipboard holds now");
                            assert!(truth.by != Writer::Us, "this program's write");
                            assert_eq!(truth.read_gen, Some(w.changes), "a copy read before a change of the limit\n{}", w.steps.join("\n"));
                            let old_or_twice = true_age > w.limit || truth.brought;
                            let stale = old_or_twice || made_after;
                            truth.brought = true;
                            if truth.by == Writer::Program && !truth.marked && w.writer == Writer::Nobody {
                                accepted += usize::from(stale);
                            } else {
                                if made_after && truth.echo_from.is_some_and(|from| from <= summon) {
                                    accepted += 1;
                                    echoed += 1;
                                } else if made_after && told {
                                    told_early += 1;
                                } else {
                                    assert!(!made_after, "a copy made after the summon: {true_age} ms, summon {summon}\n{}", w.steps.join("\n"));
                                }
                                assert!(!old_or_twice, "offered stale or twice\n{}", w.steps.join("\n"));
                                assert!(i64::from(o.age_ms) >= true_age, "never younger than the copy");
                            }
                        }
                        None => refused_early += usize::from(made_after),
                    }
                }
            }
            assert!(!alive(&t) || w.timer.is_some(), "a mark not over with no end scheduled\n{}", w.steps.join("\n"));
        }
    }
    assert!(quiet > 1000, "too few quiet stretches to prove anything: {quiet}");
    assert!(echoed < offered / 100, "echoes forgiven: {echoed} of {offered}");
    assert!(told_early < offered / 10, "copies offered to a summon keyed before them: {told_early} of {offered}");
    assert!(offered > 1000, "the search offered too little to prove anything: {offered}");
    assert!(refused_early > 1000, "too few summons made before the copy to prove anything: {refused_early}");
    assert!(accepted < offered / 10, "accepted cases: {accepted} of {offered}");
}
