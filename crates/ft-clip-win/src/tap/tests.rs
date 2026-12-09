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
    /// An update message of an earlier write was handled while this copy was the clipboard's: the tap may hold an
    /// older time for it than its own (the first time heard wins, older being the safe side for the limit).
    told_older: bool,
    /// A copy with no owner of the text the tap last read, after a copy the tap never read: to the tap it is the
    /// copy it read, continuing.
    echo: bool,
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
    /// The text of the last read the tap was given.
    last_read: Option<&'static str>,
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
                told_older: false,
                echo: false,
            }],
            last_read: None,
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
            let echo = writer == Writer::Nobody && text.is_some() && !same && text == self.last_read;
            let before = &self.copies[self.current];
            let held_since = if same { before.held_since } else { self.clock };
            let told_older = same && writer == Writer::Nobody && before.told_older;
            self.text = text;
            self.copies.push(Truth { at: self.clock, held_since, by: writer, brought: false, marked: false, told_older, echo });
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
            truth.told_older |= at < truth.at;
            self.steps.push(format!("message at {at} for seq {}", self.seq));
            t.heard(self.seq, self.tick(at));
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
                t.put(n, text(c), self.now());
                self.last_read = Some(c);
                let truth = &mut self.copies[self.current];
                truth.marked |= self.limit > 0 && self.writer == truth.by;
            }
        }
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
/// - (the first time heard wins) a copy handed an earlier write's message time may look older than it is, so a
///   summon made between that write and this copy can bring it in.
/// - (a continuation) a copy with no owner of the text the tap last read, after a copy the tap never read, is to the
///   tap that read copy continuing: a summon made while the unread copy was the clipboard's can bring it in.
#[test]
fn over_random_orders_an_owned_copy_is_offered_once_within_the_limit_and_never_ours() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut offered = 0;
    let mut accepted = 0;
    let mut refused_early = 0;
    for _ in 0..300_000 {
        let mut w = World::new(rng.below(u32::MAX));
        let t = tap(3000);
        let texts = ["a", "b"];
        for _ in 0..(3 + rng.below(12)) {
            match rng.below(16) {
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
                    w.clock += [10u64, 500, 2000, 4000][rng.below(4) as usize];
                    w.steps.push(format!("clock {}", w.clock));
                    t.expire(w.now());
                }
                13 => {
                    w.limit = [0, 1000, 3000, 10_000][rng.below(4) as usize];
                    t.want((w.limit > 0).then(|| Duration::from_millis(w.limit as u64)));
                    w.steps.push(format!("limit {}", w.limit));
                    t.expire(w.now());
                }
                _ => {
                    // The summon's message time: now, or a moment before (the key pressed before the copy landed).
                    let summon = w.clock - [0u64, 0, 0, 1, 40, 700][rng.below(6) as usize];
                    let truth = &mut w.copies[w.current];
                    let true_age = summon as i64 - truth.at as i64;
                    let made_after = summon < truth.held_since && !truth.told_older;
                    let got = t.take_at(w.seq, w.base.wrapping_add(summon as u32));
                    w.steps.push(format!("take at {summon}: {:?}", got.as_ref().map(|o| o.age_ms)));
                    let truth = &mut w.copies[w.current];
                    match got {
                        Some(o) => {
                            offered += 1;
                            assert_eq!(o.content, text(w.text.expect("only text is put")), "what the clipboard holds");
                            assert!(truth.by != Writer::Us, "this program's write");
                            let old_or_twice = true_age > w.limit || truth.brought;
                            let stale = old_or_twice || made_after;
                            truth.brought = true;
                            if truth.by == Writer::Program && !truth.marked && w.writer == Writer::Nobody {
                                accepted += usize::from(stale);
                            } else {
                                if truth.echo && made_after {
                                    accepted += 1;
                                } else {
                                    assert!(!made_after, "a copy made after the summon: {} ms, summon {summon}
{}", true_age, w.steps.join("
"));
                                }
                                assert!(!old_or_twice, "offered stale or twice
{}", w.steps.join("
"));
                                assert!(i64::from(o.age_ms) >= true_age, "never younger than the copy");
                            }
                        }
                        None => refused_early += usize::from(made_after),
                    }
                }
            }
        }
    }
    assert!(offered > 1000, "the search offered too little to prove anything: {offered}");
    assert!(refused_early > 1000, "too few summons made before the copy to prove anything: {refused_early}");
    assert!(accepted < offered / 10, "accepted cases: {accepted} of {offered}");
}
