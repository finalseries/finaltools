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

// ---------------------------------------------------------------------------------------------- random orders

/// Who wrote what the clipboard holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    Program,
    Nobody,
    Us,
}

/// One copy, as it really happened.
struct Truth {
    at: Tick,
    by: Writer,
    brought: bool,
    /// The tap read the copy's own update while it wanted copies: it holds a mark for it.
    marked: bool,
}

/// A clipboard that keeps the truth, and a clipboard thread that drives the tap as `clip-io` does.
struct World {
    seq: u32,
    /// `None`: a picture, or anything else the tap is never given.
    text: Option<&'static str>,
    writer: Writer,
    now: Tick,
    copies: Vec<Truth>,
    current: usize,
    queue: VecDeque<Tick>,
    handled: u32,
}

impl World {
    fn new(now: Tick) -> World {
        World {
            seq: 100,
            text: Some("before"),
            writer: Writer::Program,
            now,
            copies: vec![Truth { at: now.wrapping_sub(3_600_000), by: Writer::Program, brought: false, marked: false }],
            current: 0,
            queue: VecDeque::new(),
            handled: 100,
        }
    }

    /// A write: the number moves and an update message is queued with the time of now. A render of the same
    /// copy is not a new copy.
    fn write(&mut self, text: Option<&'static str>, writer: Writer, new_copy: bool) {
        self.seq += 1;
        if new_copy {
            self.text = text;
            self.copies.push(Truth { at: self.now, by: writer, brought: false, marked: false });
            self.current = self.copies.len() - 1;
        }
        self.writer = writer;
        self.queue.push_back(self.now);
    }

    fn owner(&self) -> Owner {
        match self.writer {
            Writer::Program => Owner::Program,
            Writer::Nobody => Owner::None,
            Writer::Us => Owner::Us,
        }
    }

    /// `handle_number`: seen, then read unless it is this program's own write or nothing the tap takes.
    fn handle(&mut self, t: &Tap) {
        let n = self.seq;
        t.seen(n, self.owner());
        if n == self.handled {
            return;
        }
        self.handled = n;
        if self.writer != Writer::Us {
            if let Some(c) = self.text {
                t.put(n, text(c), self.now);
                let truth = &mut self.copies[self.current];
                truth.marked |= t.wanted() && self.writer == truth.by;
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
/// messages handled late or lost, catch-ups, time and limit changes and summons: a copy offered from a mark an
/// owned update made is never older than the limit, never offered twice, and never this program's; and nothing
/// offered differs from what the clipboard holds.
///
/// Accepted (the lenient rule, item 2 of the design): an owned copy whose own update the tap never read (made before
/// the tap was on, with bring-in off, or its read lost) comes back as a new copy with no owner when its source
/// renders at exit, and may be brought in once, old or again. A copy the tap did read is never offered that way.
#[test]
fn over_random_orders_an_owned_copy_is_offered_once_within_the_limit_and_never_ours() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut offered = 0;
    let mut accepted = 0;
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
                7..=9 => {
                    if let Some(at) = w.queue.pop_front() {
                        t.heard(w.seq, at);
                        w.handle(&t);
                    }
                }
                10 => {
                    w.queue.pop_front();
                }
                11 => {
                    if w.seq != w.handled {
                        w.handle(&t);
                    }
                }
                12 => {
                    w.now = w.now.wrapping_add([10, 500, 2000, 4000][rng.below(4) as usize]);
                    t.expire(w.now);
                }
                13 => {
                    let limit = [0, 1000, 3000, 10_000][rng.below(4) as usize];
                    t.limit_ms.store(limit, Ordering::SeqCst);
                    if limit == 0 {
                        t.want(None);
                    }
                    t.expire(w.now);
                }
                _ => {
                    let made_by = t.lock().mark.as_ref().map(|m| m.made_by);
                    let limit = t.limit() as i64;
                    if let Some(o) = t.take_at(w.seq, w.now) {
                        offered += 1;
                        let truth = &mut w.copies[w.current];
                        let true_age = i64::from(age(w.now, truth.at));
                        assert_eq!(o.content, text(w.text.expect("only text is put")), "what the clipboard holds");
                        assert!(truth.by != Writer::Us, "this program's write");
                        let stale = true_age > limit || truth.brought;
                        truth.brought = true;
                        match made_by {
                            Some(Owner::None) if truth.by == Writer::Program && !truth.marked => {
                                accepted += usize::from(stale);
                            }
                            Some(Owner::Program | Owner::None) => {
                                assert!(!stale, "offered stale or twice");
                                assert!(i64::from(o.age_ms) >= true_age, "never younger than the copy");
                            }
                            other => panic!("offered from a mark made by {other:?}"),
                        }
                    }
                }
            }
        }
    }
    assert!(offered > 1000, "the search offered too little to prove anything: {offered}");
    assert!(accepted < offered / 10, "accepted cases: {accepted} of {offered}");
}
