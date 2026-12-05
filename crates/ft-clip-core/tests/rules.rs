//! Rules of chapter 2 that the vectors leave at their edges.

mod common;

use common::*;
use ft_clip_core::capture::{Decision, Skip, CAN_INCLUDE_IN_HISTORY};
use ft_clip_core::content::{Alpha, Content, FilePath, FilesBody, ImageBody, PathIdentity, PathKind, TextBody, TextShape};
use ft_clip_core::history::{file_take, Change, History, Op, Refusal, Written};
use ft_clip_core::model::{ContentHash, ItemId, Time};
use ft_clip_core::settings::{ClipSettings, Setting, MB, PIN_LIMIT};

fn text(s: &str) -> Content {
    Content::Text(TextBody::new(s.encode_utf16().collect()))
}

/// REQ-238: UTF-8 bytes, 3 for each unpaired surrogate; REQ-219: white space only is blank.
#[test]
fn text_size_and_blankness() {
    let units: Vec<u16> = "a甲".encode_utf16().chain([0xD800]).chain("😀".encode_utf16()).collect();
    assert_eq!(TextShape::of(&units), TextShape { utf8_bytes: 1 + 3 + 3 + 4, blank: false });
    assert!(TextShape::of(&[]).blank);
    assert!(TextShape::of(&" \t\r\n\u{3000}\u{00A0}".encode_utf16().collect::<Vec<_>>()).blank);
    assert!(!TextShape::of(&[0xDC00]).blank, "an unpaired surrogate is not white space");
}

/// The digests are kept on disk, so their values are fixed.
#[test]
fn digests_are_pinned() {
    let image = Content::Image(ImageBody::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8], Alpha::Declared).unwrap());
    let list = |p: &[&str]| {
        Content::Files(FilesBody::new(p.iter().map(|p| FilePath { path: p.to_string(), kind: PathKind::File }).collect()))
    };
    let got = [text("").hash(), text("hello").hash(), image.hash(), list(&[r"D:\x\1.txt", r"D:\x\2.txt"]).hash()];
    let pinned = [0x7713_8323_d8e5_05ff, 0x148c_f133_b790_0020, 0x02f2_1fc2_8492_9c89, 0x5b8a_021a_9298_eea7].map(ContentHash);
    assert_eq!(got, pinned, "{got:#x?}");
    // A file list's digest is its set of path keys.
    assert_eq!(list(&[r"d:/X/2.TXT", r"D:\x\1.txt", r"D:\x\1.txt"]).hash(), got[3]);
}

/// REQ-223: spellings that differ only in letter case are one path only when the system resolves them to one
/// target, for example not in a case-sensitive folder.
#[test]
fn case_sensitive_folders_keep_two_paths_apart() {
    struct CaseSensitive;
    impl PathIdentity for CaseSensitive {
        fn same_target(&self, _: &str, _: &str) -> bool {
            false
        }
    }
    let a = Content::Files(files(&[(r"D:\cs\A.txt", PathKind::File)]));
    let b = Content::Files(files(&[(r"D:\cs\a.txt", PathKind::File)]));
    assert_eq!(a.hash(), b.hash());
    assert!(!a.same_as(&b, &CaseSensitive));
    assert!(a.same_as(&b, &ft_clip_core::content::Lexical));
    assert!(!text(r"D:\cs\A.txt").same_as(&a, &ft_clip_core::content::Lexical), "kinds differ");
}

/// REQ-211: only a DWORD 1 lets the copy through.
#[test]
fn can_include_must_read_as_one() {
    for (data, collected) in [
        (Some(vec![1, 0, 0, 0]), true),
        (Some(vec![0, 0, 0, 0]), false),
        (Some(vec![2, 0, 0, 0]), false),
        (Some(vec![1]), false),
        (Some(vec![]), false),
        (None, false),
    ] {
        let mut h = H::new();
        let d = h.copy("t", &FakeClip::new().text("t").format(CAN_INCLUDE_IN_HISTORY, data.clone()));
        assert_eq!(matches!(d, Decision::Added(_)), collected, "{data:?}");
    }
}

/// REQ-214: an earlier stage wins.
#[test]
fn stages_run_in_order() {
    let mut h = H::set_up(|s| s.record = false);
    assert_eq!(h.copy("x", &FakeClip::new().named("Clipboard Viewer Ignore")), Decision::Skipped(Skip::Off));
    let mut h = H::set_up(|s| s.text_limit = 1);
    let clip = FakeClip::new().text("too long").named("Clipboard Viewer Ignore");
    assert_eq!(h.copy("x", &clip), Decision::Skipped(Skip::Sensitive));
    // An oversized copy never refreshes the same content already kept (④ before ⑤).
    let mut h = H::new();
    h.copy_text("same");
    let before = h.entry("same").unwrap();
    h.now = h.now.plus(1_000);
    h.settings(|s| s.text_limit = 2).unwrap();
    assert_eq!(h.copy_text("same"), Decision::Skipped(Skip::TooLarge));
    assert_eq!(h.entry("same").unwrap(), before);
}

/// REQ-246: when the store cannot keep a copy, the history is unchanged.
#[test]
fn a_failed_store_changes_nothing() {
    let mut h = H::new();
    h.copy_text("a");
    h.store.fail = true;
    assert_eq!(h.copy_text("b"), Decision::StoreFailed);
    assert_eq!(h.pin("a"), Err(Refusal::StoreFailed));
    h.store.fail = false;
    assert_eq!(h.zones(), (vec![], strings(&["a"])));
}

/// REQ-230, REQ-243: an image whose kept pixels are damaged is not refreshed by its picture; the copy becomes a
/// new item and the damaged one stays, still counted in the image total.
#[test]
fn a_damaged_image_does_not_dedupe() {
    let mut h = H::new();
    h.copy_image("G", picture(3, 10, 10));
    h.store.damaged.insert(h.id("G"));
    h.now = h.now.plus(1_000);
    assert!(matches!(h.copy_image("G new", picture(3, 10, 10)), Decision::Added(_)));
    assert_eq!(h.normal(), strings(&["G new", "G"]));
    assert_eq!(h.readouts().image_bytes, 2 * 400);
}

/// REQ-236.
#[test]
fn the_pinned_zone_has_a_limit_of_at_least_three() {
    const { assert!(PIN_LIMIT >= 3) };
    let mut h = H::set_up(|s| s.max_items = 10_000);
    for i in 0..=PIN_LIMIT {
        h.copy_text(&format!("p{i}"));
    }
    for i in 0..PIN_LIMIT {
        h.pin(&format!("p{i}")).unwrap();
    }
    assert_eq!(h.pin(&format!("p{PIN_LIMIT}")), Err(Refusal::PinnedFull));
    assert_eq!(h.readouts().pinned as usize, PIN_LIMIT);
}

/// REQ-247: applying an add for an id the history already holds changes nothing, not even the order clock;
/// an add for a new id still puts it at the front.
#[test]
fn an_add_of_a_held_id_changes_nothing() {
    let mut h = H::new();
    h.copy_text("a");
    h.now = h.now.plus(1_000);
    h.copy_text("b");
    let Op::Add { source, hash, measure, .. } = h.store.log[0].op.clone() else { panic!("the first change adds") };
    let b = h.id("b");
    let c = ItemId(b.0 + 1);
    let add_c = Change { op: Op::Add { id: c, at: h.now, source, hash, measure }, removed: vec![] };
    let expected = History::replay(*h.h.settings(), h.store.log.iter().chain([&add_c]));
    let before = (h.entry("a"), h.entry("b"));

    h.h.apply(&Change { op: Op::Add { id: b, at: h.now.plus(5_000), source, hash, measure }, removed: vec![] });
    assert_eq!((h.entry("a"), h.entry("b")), before);
    assert_eq!(h.normal(), strings(&["b", "a"]));

    h.h.apply(&add_c);
    h.labels.insert(c, "c".to_string());
    assert_eq!(h.normal(), strings(&["c", "b", "a"]));
    let mut expected = H { h: expected, store: h.store.clone(), now: h.now, labels: h.labels.clone() };
    assert_eq!(h.entry("c"), expected.entry("c"), "the held id did not tick the order clock");
}

/// REQ-243, REQ-245, REQ-286: a take that fails leaves the item where it was, with its time.
#[test]
fn failed_takes_change_nothing() {
    for failure in [Refusal::ImageUnavailable, Refusal::AllPathsGone, Refusal::ClipboardBusy, Refusal::ClipboardEmptied] {
        let mut h = H::new();
        h.copy_text("X");
        h.now = h.now.plus(1_000);
        h.copy_text("c");
        h.now = h.now.plus(1_000);
        let before = h.entry("X").unwrap();
        assert_eq!(h.take_with("X", Err(failure)), Err(failure));
        assert_eq!(h.normal(), strings(&["c", "X"]), "{failure:?}");
        assert_eq!(h.entry("X").unwrap(), before, "{failure:?}");
        assert_eq!(h.readouts().total, 2, "{failure:?}");
    }
}

/// REQ-245: the gone paths are skipped; with none left the take is refused.
#[test]
fn file_takes_skip_gone_paths() {
    assert_eq!(file_take(&[true, false]), Ok(1));
    assert_eq!(file_take(&[true, true]), Ok(0));
    assert_eq!(file_take(&[false, false]), Err(Refusal::AllPathsGone));
    let mut h = H::new();
    h.copy_files("F", &[(r"D:\t\a.txt", PathKind::File), (r"D:\t\b.txt", PathKind::File)]);
    h.copy_text("c");
    h.now = h.now.plus(1_000);
    assert_eq!(h.take_with("F", file_take(&[true, false]).map(|skipped_paths| Written { skipped_paths })), Ok(Written { skipped_paths: 1 }));
    assert_eq!(h.normal(), strings(&["F", "c"]));
}

/// REQ-297: defaults, and ranges that hold the defaults and every value chapter 4 sets.
#[test]
fn settings_ranges_hold_defaults_and_vector_values() {
    let d = ClipSettings::default();
    assert_eq!((d.record, d.max_items, d.retention_days), (true, 2_000, 90));
    assert_eq!((d.text_limit, d.image_limit, d.image_total), (MB, 64 * MB, 1_024 * MB));
    assert!(d.file_list_limit >= 5);
    assert_eq!(d.check(), Ok(()));
    assert_ne!(d.hotkey, ft_common::summon::Hotkey::DEFAULT, "REQ-249: not the launcher's hotkey");
    for n in [1, 2, 3] {
        assert!(ClipSettings::MAX_ITEMS.contains(&n));
    }
    assert!(ClipSettings::FILE_LIST_LIMIT.contains(&3));
    assert!(ClipSettings::RETENTION_DAYS.contains(&1));
    for n in [4_000_000, 12_000_000] {
        assert!(ClipSettings::IMAGE_TOTAL.contains(&n));
    }
    let mut h = H::new();
    assert_eq!(h.settings(|s| s.retention_days = 0), Err(Refusal::OutOfRange(Setting::RetentionDays)));
    assert_eq!(h.settings(|s| s.max_items = 0), Err(Refusal::OutOfRange(Setting::MaxItems)));
}

/// REQ-237: raising a limit restores nothing; a lowered single-item limit removes nothing already kept.
#[test]
fn raised_limits_restore_nothing() {
    let mut h = H::new();
    for t in ["a", "b", "c"] {
        h.copy_text(t);
    }
    h.settings(|s| s.max_items = 1).unwrap();
    h.settings(|s| s.max_items = 2_000).unwrap();
    assert_eq!(h.normal(), strings(&["c"]));
    h.settings(|s| s.text_limit = 1).unwrap();
    h.copy_text("long");
    assert_eq!(h.normal(), strings(&["c"]));
}

/// REQ-232: items of the normal zone past 最大条数 go from the back; pinned ones never count.
#[test]
fn pinned_items_do_not_count_toward_the_item_limit() {
    let mut h = H::set_up(|s| s.max_items = 2);
    for t in ["a", "b", "c"] {
        h.copy_text(t);
        h.now = h.now.plus(1_000);
    }
    h.pin("c").unwrap();
    h.copy_text("d");
    h.copy_text("e");
    assert_eq!(h.zones(), (strings(&["c"]), strings(&["e", "d"])));
}

/// REQ-233: a time in the future is never expired; REQ-227: the order ignores the clock.
#[test]
fn order_ignores_the_clock() {
    let mut h = H::set_up(|s| s.retention_days = 1);
    h.copy_text("late");
    h.now = Time(h.now.0 - 5 * Time::DAY);
    h.copy_text("early");
    assert_eq!(h.normal(), strings(&["early", "late"]));
}

/// REQ-243 (CI-09, CI-10 as pure logic): a text whose kept content turns out damaged stays listed until the
/// program finds it. Found by a take, the take is refused and the item removed as a delete removes it, from
/// either zone (REQ-235); the readouts no longer count it; the other items are untouched; its content is gone.
#[test]
fn a_damaged_text_found_by_a_take_is_removed_from_either_zone() {
    for pinned in [false, true] {
        let mut h = H::new();
        h.copy_text("L");
        h.now = h.now.plus(1_000);
        h.copy_text("c");
        if pinned {
            h.pin("L").unwrap();
        }
        let l = h.id("L");
        let before = h.zones();
        // Not looked at yet: still listed, as before.
        h.store.damaged.insert(l);
        assert_eq!(h.zones(), before);
        assert_eq!(h.take_with("L", Err(Refusal::TextDamaged)), Err(Refusal::TextDamaged));
        assert_eq!(h.zones(), (vec![], strings(&["c"])), "pinned: {pinned}");
        assert_eq!(h.readouts().total, 1);
        assert!(!h.store.bodies.contains_key(&l), "its content is deleted as for a delete (REQ-290)");
        assert_eq!(h.take("c"), Ok(Written { skipped_paths: 0 }));
        // A restart does not bring it back.
        assert_eq!(h.restart().zones(), (vec![], strings(&["c"])));
    }
}

/// REQ-243: found by the preview, the same removal; only a text item is removed this way. An image whose pixels
/// are damaged stays and is refused, and a refusal of another kind removes nothing.
#[test]
fn a_damaged_text_found_by_the_preview_is_removed_and_nothing_else_is() {
    let mut h = H::new();
    h.copy_text("L");
    h.copy_image("I", picture(1, 4, 4));
    h.pin("I").unwrap();
    let (l, i) = (h.id("L"), h.id("I"));
    let now = h.now;
    assert_eq!(h.h.text_damaged(l, now, &mut h.store), Ok(()));
    assert_eq!(h.zones(), (strings(&["I"]), vec![]));
    assert_eq!(h.h.text_damaged(l, now, &mut h.store), Err(Refusal::Gone));
    assert_eq!(h.h.text_damaged(i, now, &mut h.store), Err(Refusal::Gone), "an image is not removed");
    assert_eq!(h.take_with("I", Err(Refusal::TextDamaged)), Err(Refusal::TextDamaged));
    assert_eq!(h.take_with("I", Err(Refusal::ImageUnavailable)), Err(Refusal::ImageUnavailable));
    assert_eq!(h.zones(), (strings(&["I"]), vec![]));
    // A store that cannot record the removal does not keep the damaged item listed.
    h.copy_text("M");
    h.store.fail = true;
    let m = h.id("M");
    assert_eq!(h.h.text_damaged(m, now, &mut h.store), Ok(()));
    assert_eq!(h.zones(), (strings(&["I"]), vec![]));
}

/// REQ-217: a bitmap with a side of 0 is no bitmap, whatever else is on the clipboard; the size the shape gives
/// is what decides, before anything is read.
#[test]
fn a_bitmap_with_a_side_of_zero_is_no_bitmap() {
    for (w, hh) in [(0, 480), (640, 0), (0, 0)] {
        let mut h = H::new();
        let clip = FakeClip::new().bitmap(w, hh);
        assert_eq!(h.copy("b", &clip), Decision::Skipped(Skip::Unsupported));
        assert_eq!(clip.reads.get(), 1, "the shape only");
        assert!(matches!(h.copy("t", &clip.clone().text("text")), Decision::Added(_)));
        assert_eq!(h.readouts().text, 1);
        let files = clip.clone().files(&[(r"D:\t\a.txt", PathKind::File)]);
        assert!(matches!(h.copy("f", &files), Decision::Added(_)));
    }
    assert!(ImageBody::new(0, 4, Vec::new(), Alpha::Declared).is_none());
    assert!(ImageBody::new(4, 0, Vec::new(), Alpha::Padding).is_none());
}
