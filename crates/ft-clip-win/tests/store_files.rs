//! The store on real files in a temporary folder: a restart keeps the history (REQ-207), a write that fails
//! changes nothing (REQ-246), a damaged log loads what it can (REQ-247), damaged pixels are found (REQ-243,
//! REQ-230), thumbnails are built and rebuilt (REQ-261), compaction keeps the history, and each removal keeps
//! its cause.

mod support;

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;

use ft_clip_core::capture::Decision;
use ft_clip_core::content::{Content, PathKind};
use ft_clip_core::history::{Clear, History, Readouts, Refusal};
use ft_clip_core::model::{ItemId, SourceId, Time};
use ft_clip_core::settings::ClipSettings;
use ft_clip_core::store::blob::{thumb_size, BlobKind, BlobName};
use ft_clip_core::store::frame::{LogHead, Scanned, Scanner};
use ft_clip_core::store::record::{Cause, Record};
use ft_clip_win::store::{label as step, thumbnail, Fault, FileStore, Opened};
use support::*;

fn open(dir: &std::path::Path) -> Opened {
    FileStore::open(dir, ClipSettings::default())
}

fn readouts(h: &mut History, store: &FileStore) -> Readouts {
    let disk = store.disk_bytes();
    h.at(T0, &mut Untouched).readouts(disk)
}

/// A text longer than the 8 KiB the log keeps inline.
fn large(tag: &str) -> String {
    format!("<{tag}>").repeat(2_000)
}

fn id_of(d: Decision) -> ItemId {
    match d {
        Decision::Added(id) | Decision::Refreshed(id) => id,
        other => panic!("not kept: {other:?}"),
    }
}

// ---- REQ-207 ----------------------------------------------------------------------------------------------------

#[test]
fn req_207_a_restart_keeps_every_kind_its_order_pin_and_source() {
    let dir = TempDir::new("restart");
    let pic = picture(7, 300, 120);
    let inline = "a\r\nb\n\tc  👨‍👩‍👧 émoji 𠀀";
    let mut units: Vec<u16> = "x".encode_utf16().collect();
    units.push(0xD800);
    units.extend("y".encode_utf16());
    let lone = Content::Text(ft_clip_core::content::TextBody::new(units));
    let before;
    {
        let Opened { mut store, mut history, .. } = open(dir.path());
        store.put_source(SourceId(1), "编辑器").unwrap();
        let t = id_of(copy(&mut history, &mut store, &text(inline), T0));
        copy(&mut history, &mut store, &text(&large("big")), T0.plus(1));
        copy(&mut history, &mut store, &Content::Image(pic.clone()), T0.plus(2));
        copy(&mut history, &mut store, &files(&[("C:\\不存在\\报告 2026.txt", PathKind::Unknown), ("C:\\t", PathKind::Folder)]), T0.plus(3));
        copy(&mut history, &mut store, &lone, T0.plus(4));
        history.pin(t, T0.plus(5), &mut store).unwrap();
        before = (zones(&mut history, &store), readouts(&mut history, &store));
        assert_eq!(before.1.disk_bytes, history_bytes(dir.path(), &held_ids(&mut history)), "disk_bytes is the history's size");
        assert!(before.1.disk_bytes < bytes_on_disk(dir.path()), "the log's head and bookkeeping do not count (REQ-298)");
    }
    let Opened { mut store, mut history, report } = open(dir.path());
    assert_eq!(report.damage, Default::default());
    assert!(!report.compacted && report.set_aside.is_none());
    assert_eq!((zones(&mut history, &store), readouts(&mut history, &store)), before);
    assert_eq!(before.0 .0, vec![inline.to_string()]);
    assert_eq!(store.sources().get(&1).map(String::as_str), Some("编辑器"));
    let image = history.at(T0, &mut Untouched).normal().find(|e| e.measure().image_bytes() > 0).map(|e| e.id()).unwrap();
    let back = store.image(image).ok().unwrap();
    assert_eq!(back.pixels(), pic.pixels(), "pixels exact, alpha included (REQ-221)");
    assert!(store.check_image(image));
    let thumb = store.thumbnail(image).ok().unwrap();
    assert_eq!((thumb.width(), thumb.height()), thumb_size(300, 120));
    let lone_id = history.at(T0, &mut Untouched).normal().next().unwrap().id();
    assert_eq!(label(&store.content(lone_id).ok().unwrap()), label(&lone), "a lone surrogate is kept as read (REQ-220)");
}

#[test]
fn new_logs_get_their_own_random_sync_mark() {
    let marks: Vec<[u8; 8]> = (0..4)
        .map(|_| {
            let dir = TempDir::new("sync");
            drop(open(dir.path()));
            let log = fs::read(dir.path().join("history.log")).unwrap();
            LogHead::decode(&log).unwrap().sync.bytes()
        })
        .collect();
    for (i, a) in marks.iter().enumerate() {
        assert!(a.iter().any(|b| *b != a[0]));
        for b in &marks[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn cd_09_and_cd_13_a_file_refresh_survives_a_restart() {
    let dir = TempDir::new("refresh");
    let first = files(&[("C:\\gone-ft\\A.txt", PathKind::Unknown), ("C:\\gone-ft\\b.txt", PathKind::Unknown)]);
    let second = files(&[("c:/GONE-FT/B.TXT", PathKind::Unknown), ("C:\\gone-ft\\a.txt", PathKind::Unknown)]);
    {
        let Opened { mut store, mut history, .. } = open(dir.path());
        let id = id_of(copy(&mut history, &mut store, &first, T0));
        copy(&mut history, &mut store, &text("mid"), T0.plus(1));
        assert_eq!(copy(&mut history, &mut store, &second, T0.plus(2)), Decision::Refreshed(id));
    }
    let Opened { store, mut history, .. } = open(dir.path());
    assert_eq!(zones(&mut history, &store).1, vec![label(&second), "mid".to_string()]);
}

// ---- REQ-246 ----------------------------------------------------------------------------------------------------

#[test]
fn req_246_a_failed_append_is_cut_back_and_changes_nothing() {
    let dir = TempDir::new("append-fails");
    let watch = Watch::default();
    let Opened { mut store, mut history, .. } = FileStore::open_with(dir.path(), ClipSettings::default(), watch.options(true));
    copy(&mut history, &mut store, &text("kept"), T0);
    let frame = 28 + 8 + 4 + 8 + 9 + 1 + 4 + 2 * "lost-text".len() + 4 + 4;
    for cut in [0, 1, 10, 27, 28, 40, frame - 1, frame] {
        let files_before = snapshot(dir.path());
        let zones_before = zones(&mut history, &store);
        watch.fail(step::APPEND, 0, Fault::Partial(cut));
        assert_eq!(copy(&mut history, &mut store, &text("lost-text"), T0.plus(1)), Decision::StoreFailed, "cut at {cut}");
        assert_eq!(snapshot(dir.path()), files_before, "files as before, cut at {cut}");
        assert_eq!(zones(&mut history, &store), zones_before);
        assert_eq!(store.disk_bytes(), history_bytes(dir.path(), &held_ids(&mut history)));
    }
    watch.clear();
    assert!(matches!(copy(&mut history, &mut store, &text("after"), T0.plus(2)), Decision::Added(_)));
    drop((store, history));
    let Opened { store, mut history, report } = open(dir.path());
    assert_eq!(report.damage, Default::default());
    assert_eq!(zones(&mut history, &store).1, vec!["after", "kept"]);
    assert!(text_found(dir.path(), "lost-text").is_empty());
}

#[test]
fn req_246_a_failure_at_any_step_of_an_image_capture_changes_nothing() {
    let pic = picture(3, 400, 300);
    let cases = [
        (step::WRITE, 0, Fault::Fail),
        (step::WRITE, 0, Fault::Partial(1_000)),
        (step::RENAME, 0, Fault::Fail),
        (step::WRITE, 1, Fault::Partial(77)),
        (step::RENAME, 1, Fault::Fail),
        (step::APPEND, 0, Fault::Fail),
        (step::APPEND, 0, Fault::Partial(30)),
    ];
    for (label, nth, fault) in cases {
        let dir = TempDir::new("image-fails");
        let watch = Watch::default();
        let Opened { mut store, mut history, .. } = FileStore::open_with(dir.path(), ClipSettings::default(), watch.options(true));
        copy(&mut history, &mut store, &text("kept"), T0);
        let files_before = snapshot(dir.path());
        watch.fail(label, nth, fault);
        let d = copy(&mut history, &mut store, &Content::Image(pic.clone()), T0.plus(1));
        assert_eq!(d, Decision::StoreFailed, "{label} {nth} {fault:?}");
        assert_eq!(snapshot(dir.path()), files_before, "files as before after {label} {nth} {fault:?}");
        assert_eq!(zones(&mut history, &store).1, vec!["kept"]);
        assert_eq!(store.disk_bytes(), history_bytes(dir.path(), &held_ids(&mut history)));
    }
}

#[test]
fn req_246_a_failed_delete_changes_nothing() {
    let dir = TempDir::new("delete-fails");
    let watch = Watch::default();
    let Opened { mut store, mut history, .. } = FileStore::open_with(dir.path(), ClipSettings::default(), watch.options(true));
    let id = id_of(copy(&mut history, &mut store, &Content::Image(picture(1, 20, 20)), T0));
    let before = snapshot(dir.path());
    watch.fail(step::APPEND, 0, Fault::Partial(12));
    assert_eq!(history.delete(id, T0, &mut store), Err(Refusal::StoreFailed));
    assert_eq!(snapshot(dir.path()), before);
    assert_eq!(history.at(T0, &mut Untouched).normal().count(), 1);
}

/// REQ-246 with a real folder the user cannot write to: a deny entry on `blobs\` for the current user.
#[test]
fn req_246_an_unwritable_data_folder_refuses_new_files_and_changes_nothing() {
    let dir = TempDir::new("unwritable");
    let Opened { mut store, mut history, .. } = open(dir.path());
    copy(&mut history, &mut store, &text("kept"), T0);
    let blobs = dir.path().join("blobs");
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let deny = std::process::Command::new("icacls").arg(&blobs).arg("/deny").arg(format!("{user}:(WD,AD)")).output().unwrap();
    assert!(deny.status.success(), "icacls deny");
    struct Restore(std::path::PathBuf, String);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::process::Command::new("icacls").arg(&self.0).arg("/remove:d").arg(&self.1).output();
        }
    }
    let restore = Restore(blobs.clone(), user);
    let before = snapshot(dir.path());
    assert_eq!(copy(&mut history, &mut store, &Content::Image(picture(9, 50, 40)), T0.plus(1)), Decision::StoreFailed);
    assert_eq!(copy(&mut history, &mut store, &text(&large("unwritable")), T0.plus(2)), Decision::StoreFailed);
    assert_eq!(snapshot(dir.path()), before);
    assert_eq!(zones(&mut history, &store).1, vec!["kept"]);
    drop(restore);
    assert!(matches!(copy(&mut history, &mut store, &Content::Image(picture(9, 50, 40)), T0.plus(3)), Decision::Added(_)));
}

// ---- REQ-247 ----------------------------------------------------------------------------------------------------

/// The spans of the live records of a log, with the record each holds.
fn records(log: &[u8]) -> Vec<(u64, u32, Record)> {
    let head = LogHead::decode(log).unwrap();
    Scanner::new(log, head)
        .filter_map(|s| match s {
            Scanned::Live { at, header, payload } => Some((at, header.len, Record::decode(header.kind, header.id, payload).ok()?)),
            _ => None,
        })
        .collect()
}

fn find(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).position(|w| w == needle).expect("present")
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn req_247_flipped_and_cut_bytes_cost_only_the_damaged_records() {
    let dir = TempDir::new("damage");
    let pic = picture(5, 30, 20);
    {
        let Opened { mut store, mut history, .. } = open(dir.path());
        // Live content enough that the damage does not make a compaction due, which would rewrite the log.
        for i in 0..3 {
            copy(&mut history, &mut store, &text(&format!("<ballast-{i}>").repeat(300)), T0.plus(i - 10));
        }
        for (i, t) in ["rec-A", "rec-B", "rec-C"].iter().enumerate() {
            copy(&mut history, &mut store, &text(t), T0.plus(i as i64));
        }
        copy(&mut history, &mut store, &Content::Image(pic.clone()), T0.plus(3));
        copy(&mut history, &mut store, &text(&large("rec-L")), T0.plus(4));
        copy(&mut history, &mut store, &text("rec-D"), T0.plus(5));
        copy(&mut history, &mut store, &text("rec-E"), T0.plus(6));
    }
    let path = dir.path().join("history.log");
    let mut log = fs::read(&path).unwrap();
    let spans = records(&log)[3..].to_vec();
    assert_eq!(spans.len(), 7);
    // The first copy of the file head: the second one is used.
    log[3] ^= 0x40;
    // rec-B's header: its kind byte, so the header fails its checksum.
    log[spans[1].0 as usize + 8] ^= 0x01;
    // rec-C's payload: one byte of its text.
    let c = find(&log, &utf16("rec-C"));
    log[c + 2] ^= 0x10;
    // rec-E: cut inside its payload, after its whole text: only the cut back at start removes the text.
    let e = find(&log, &utf16("rec-E"));
    log.truncate(e + utf16("rec-E").len() + 2);
    fs::write(&path, &log).unwrap();

    let Opened { mut store, mut history, report } = open(dir.path());
    assert!(!report.compacted, "the start's own compaction would hide a missing cut");
    assert!(report.damage.skipped_bytes > 0 && report.damage.torn >= 2 && report.damage.dropped >= 2, "{:?}", report.damage);
    let big = large("rec-L");
    let normal = zones(&mut history, &store).1;
    assert_eq!(normal[..4], ["rec-D".to_string(), big.clone(), label(&Content::Image(pic.clone())), "rec-A".to_string()]);
    assert_eq!(normal.len(), 7);
    assert!(text_found(dir.path(), "rec-E").is_empty(), "the torn tail is cut away");
    // The damaged records stay in the log, uncounted (REQ-247, REQ-298).
    assert_eq!(store.disk_bytes(), history_bytes(dir.path(), &held_ids(&mut history)));
    assert!(store.writable());
    assert!(matches!(copy(&mut history, &mut store, &text("rec-F"), T0.plus(7)), Decision::Added(_)));
    drop((store, history));
    let Opened { store, mut history, .. } = open(dir.path());
    let normal = zones(&mut history, &store).1;
    assert_eq!(normal[..5], ["rec-F".to_string(), "rec-D".to_string(), big, label(&Content::Image(pic)), "rec-A".to_string()]);
    assert_eq!(normal.len(), 8);
}

#[test]
fn req_247_a_log_without_a_readable_head_is_set_aside_and_a_new_one_started() {
    let dir = TempDir::new("set-aside");
    {
        let Opened { mut store, mut history, .. } = open(dir.path());
        copy(&mut history, &mut store, &text("old-item"), T0);
    }
    let path = dir.path().join("history.log");
    let mut log = fs::read(&path).unwrap();
    log[0] ^= 0xFF;
    log[24] ^= 0xFF;
    fs::write(&path, &log).unwrap();
    let Opened { mut store, mut history, report } = open(dir.path());
    let aside = report.set_aside.expect("set aside");
    assert_eq!(fs::read(&aside).unwrap(), log, "kept as it was, under another name");
    assert!(aside.file_name().unwrap().to_string_lossy().starts_with("history.log.unreadable-"));
    assert_eq!(history.at(T0, &mut Untouched).normal().count(), 0);
    assert!(matches!(copy(&mut history, &mut store, &text("new-item"), T0.plus(1)), Decision::Added(_)));
    drop((store, history));
    let Opened { store, mut history, .. } = open(dir.path());
    assert_eq!(zones(&mut history, &store).1, vec!["new-item"]);
}

#[test]
fn req_247_a_log_that_cannot_be_opened_is_set_aside_by_the_first_write() {
    let dir = TempDir::new("locked");
    {
        let Opened { mut store, mut history, .. } = open(dir.path());
        copy(&mut history, &mut store, &Content::Image(picture(2, 10, 10)), T0);
        copy(&mut history, &mut store, &text("locked-item"), T0.plus(1));
    }
    let path = dir.path().join("history.log");
    let old = fs::read(&path).unwrap();
    let lock = OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let Opened { mut store, mut history, report } = open(dir.path());
    assert!(report.log_unusable && !store.writable());
    assert_eq!(copy(&mut history, &mut store, &text("first"), T0.plus(2)), Decision::StoreFailed, "the locked log cannot be set aside");
    drop(lock);
    let id = id_of(copy(&mut history, &mut store, &Content::Image(picture(4, 10, 10)), T0.plus(3)));
    assert!(id.0 > 1, "new ids stay clear of the blob files present (1.px, 1.th)");
    let aside: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("history.log.unreadable-")).collect();
    assert_eq!(aside.len(), 1);
    assert_eq!(fs::read(aside[0].path()).unwrap(), old);
    drop((store, history));
    let Opened { store, mut history, .. } = open(dir.path());
    assert_eq!(zones(&mut history, &store).1, vec![label(&Content::Image(picture(4, 10, 10)))]);
    assert_eq!(store.disk_bytes(), history_bytes(dir.path(), &held_ids(&mut history)), "the set-aside log does not count");
}

// ---- REQ-243, REQ-230, thumbnails --------------------------------------------------------------------------------

#[test]
fn req_243_damaged_pixels_are_unavailable_and_never_confirm_a_copy() {
    let dir = TempDir::new("pixels");
    let pic = picture(11, 64, 48);
    let id;
    {
        let Opened { mut store, mut history, .. } = open(dir.path());
        id = id_of(copy(&mut history, &mut store, &Content::Image(pic.clone()), T0));
    }
    let px = dir.path().join("blobs").join(BlobName::new(id, BlobKind::Pixels).file_name());
    let mut bytes = fs::read(&px).unwrap();
    let n = bytes.len();
    bytes[n - 5] ^= 0x01;
    fs::write(&px, &bytes).unwrap();
    let Opened { mut store, mut history, .. } = open(dir.path());
    assert!(!store.is_unavailable(id), "the length is right: found when read");
    assert!(store.image(id).is_err());
    assert!(!store.check_image(id));
    assert!(store.is_unavailable(id));
    // REQ-230: the same picture again is a new item; the damaged one stays.
    let again = copy(&mut history, &mut store, &Content::Image(pic.clone()), T0.plus(1));
    assert!(matches!(again, Decision::Added(new) if new != id));
    assert_eq!(history.at(T0, &mut Untouched).normal().count(), 2);
    // A missing pixel file is found at start.
    fs::remove_file(&px).unwrap();
    drop((store, history));
    let Opened { store, .. } = open(dir.path());
    assert!(store.is_unavailable(id));
}

/// REQ-243: a large text whose blob is damaged after start reads as unavailable and never confirms a copy. Found so,
/// the history removes it from either zone, which kills its records and its blob; the readout no longer counts it
/// and a restart does not bring it back. The other items are untouched.
#[test]
fn req_243_a_damaged_large_text_is_unavailable_and_its_removal_deletes_it() {
    for pinned in [false, true] {
        let dir = TempDir::new("text-blob");
        let big = large(if pinned { "damaged-pinned" } else { "damaged-normal" });
        let Opened { mut store, mut history, .. } = open(dir.path());
        let id = id_of(copy(&mut history, &mut store, &text(&big), T0));
        copy(&mut history, &mut store, &text("c"), T0.plus(1));
        if pinned {
            history.pin(id, T0.plus(2), &mut store).unwrap();
        }
        let blob = dir.path().join("blobs").join(BlobName::new(id, BlobKind::Text).file_name());
        let mut bytes = fs::read(&blob).unwrap();
        let n = bytes.len();
        bytes[n / 2] ^= 0x01;
        fs::write(&blob, &bytes).unwrap();
        // Not checked in advance: still held and listed; found when read.
        assert_eq!(held_ids(&mut history).len(), 2);
        assert!(store.text(id).is_err() && store.content(id).is_err());
        let again = copy(&mut history, &mut store, &text(&big), T0.plus(3));
        assert!(matches!(again, Decision::Added(new) if new != id), "a damaged body never confirms a copy");
        let with_copy = held_ids(&mut history);
        let readout = |h: &mut History, s: &FileStore| readouts(h, s);
        let before = readout(&mut history, &store);
        assert_eq!(history.text_damaged(id, T0.plus(4), &mut store), Ok(()));
        let after = readout(&mut history, &store);
        assert_eq!(after.total, before.total - 1);
        assert_eq!(held_ids(&mut history).len(), with_copy.len() - 1);
        assert_eq!(after.disk_bytes, history_bytes(dir.path(), &held_ids(&mut history)));
        assert!(!blob.exists(), "its blob is deleted as for a delete");
        drop((store, history));
        let Opened { store, mut history, report } = open(dir.path());
        assert_eq!(report.damage, Default::default());
        assert_eq!(zones(&mut history, &store), (vec![], vec![big.clone(), "c".to_string()]), "pinned: {pinned}");
    }
}

/// CR-08 on files (REQ-247, REQ-298): data that cannot be read at start and stays in the folder does not count,
/// so the readout is the same once it is taken away. Two ways to make it unreadable: the log's head (the log is
/// set aside) and the records themselves (the log stays in place).
#[test]
fn cr_08_unreadable_data_left_in_the_folder_does_not_count() {
    for head in [true, false] {
        let dir = TempDir::new("cr-08");
        {
            let Opened { mut store, mut history, .. } = open(dir.path());
            store.put_source(SourceId(1), "app").unwrap();
            for (i, k) in ["k1", "k2", "k3"].iter().enumerate() {
                copy(&mut history, &mut store, &text(k), T0.plus(i as i64));
            }
        }
        let path = dir.path().join("history.log");
        let mut log = fs::read(&path).unwrap();
        if head {
            log[0] ^= 0xFF;
            log[24] ^= 0xFF;
        } else {
            for k in ["k1", "k2", "k3"] {
                let at = find(&log, &utf16(k));
                log[at] ^= 0x20;
            }
        }
        fs::write(&path, &log).unwrap();
        let r1 = {
            let Opened { store, mut history, report } = open(dir.path());
            assert_eq!(report.set_aside.is_some(), head);
            assert_eq!(report.compacted, !head, "damage inside the log: dropped by the start's compaction");
            assert_eq!(held_ids(&mut history), vec![], "the history is empty");
            readouts(&mut history, &store).disk_bytes
        };
        // Taken away where the start left it beside the log: the set-aside file. Damage inside the log is not
        // separable from it; the start's compaction already dropped it there.
        let aside: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("history.log.unreadable-")).collect();
        assert_eq!(aside.len(), usize::from(head));
        for a in &aside {
            fs::remove_file(a.path()).unwrap();
        }
        let Opened { mut store, mut history, .. } = open(dir.path());
        assert_eq!(held_ids(&mut history), vec![]);
        let r2 = readouts(&mut history, &store).disk_bytes;
        assert_eq!(r1, r2, "R1 = R2, head: {head}");
        assert_eq!(r1, 0, "an empty history occupies nothing");
        assert!(matches!(copy(&mut history, &mut store, &text("k4"), T0.plus(5)), Decision::Added(_)), "collecting goes on");
    }
}

#[test]
fn req_261_thumbnails_keep_the_aspect_and_are_rebuilt_when_missing() {
    let dir = TempDir::new("thumbs");
    // Uniform halves: left opaque red, right fully transparent.
    let (w, h) = (600u32, 300u32);
    let mut px = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            px.extend_from_slice(if x < w / 2 { &[0, 0, 255, 255] } else { &[9, 9, 9, 0] });
        }
    }
    let pic = ft_clip_core::content::ImageBody::new(w, h, px, ft_clip_core::content::Alpha::Declared).unwrap();
    let t = thumbnail(&pic);
    assert_eq!((t.width(), t.height()), (256, 128));
    assert_eq!(&t.pixels()[..4], &[0, 0, 255, 255]);
    let last = t.pixels().len() - 4;
    assert_eq!(&t.pixels()[last..], &[0, 0, 0, 0], "a transparent pixel lends no colour");
    let small = picture(1, 40, 30);
    assert_eq!(thumbnail(&small).pixels(), small.pixels(), "a small picture is its own thumbnail");

    let id;
    {
        let Opened { mut store, mut history, .. } = open(dir.path());
        id = id_of(copy(&mut history, &mut store, &Content::Image(pic.clone()), T0));
    }
    let th = dir.path().join("blobs").join(BlobName::new(id, BlobKind::Thumb).file_name());
    let built = fs::read(&th).unwrap();
    fs::remove_file(&th).unwrap();
    let Opened { mut store, mut history, report } = open(dir.path());
    assert_eq!(report.thumbs_rebuilt, 1);
    assert_eq!(fs::read(&th).unwrap(), built);
    fs::write(&th, b"broken").unwrap();
    assert_eq!(store.thumbnail(id).ok().unwrap().pixels(), t.pixels(), "rebuilt on demand");
    assert_eq!(fs::read(&th).unwrap(), built);
    assert_eq!(store.disk_bytes(), history_bytes(dir.path(), &held_ids(&mut history)));
}

// ---- compaction, cause ------------------------------------------------------------------------------------------

#[test]
fn compaction_goes_through_a_temporary_file_and_keeps_the_history() {
    let dir = TempDir::new("compact");
    let watch = Watch::default();
    let Opened { mut store, mut history, .. } = FileStore::open_with(dir.path(), ClipSettings::default(), watch.options(true));
    let mut ids = Vec::new();
    for i in 0..40 {
        ids.push(id_of(copy(&mut history, &mut store, &text(&format!("compact-{i:02}")), T0.plus(i))));
    }
    let keep = id_of(copy(&mut history, &mut store, &Content::Image(picture(8, 30, 30)), T0.plus(50)));
    history.pin(keep, T0.plus(51), &mut store).unwrap();
    let full = store.log_len();
    watch.clear();
    for id in &ids[..30] {
        history.delete(*id, T0.plus(60), &mut store).unwrap();
    }
    let trace = watch.trace();
    assert!(trace.windows(2).any(|w| w == [step::LOG_WRITE, step::LOG_RENAME]), "{trace:?}");
    assert!(store.log_len() < full / 2);
    assert!(!dir.path().join("history.log.tmp").exists());
    assert_eq!(store.disk_bytes(), history_bytes(dir.path(), &held_ids(&mut history)));
    let before = zones(&mut history, &store);
    for i in 0..30 {
        assert!(text_found(dir.path(), &format!("compact-{i:02}")).is_empty());
    }
    // The store keeps working on the new log, and a restart reads it.
    copy(&mut history, &mut store, &text("after-compaction"), T0.plus(70));
    let mut expected = before.clone();
    expected.1.insert(0, "after-compaction".to_string());
    drop((store, history));
    let Opened { store, mut history, report } = open(dir.path());
    assert_eq!(report.damage, Default::default());
    assert_eq!(zones(&mut history, &store), expected);
}

#[test]
fn each_removal_keeps_its_cause() {
    let dir = TempDir::new("cause");
    let Opened { mut store, mut history, .. } = open(dir.path());
    // Enough live content that no compaction drops the removal records.
    for i in 0..12 {
        copy(&mut history, &mut store, &text(&large(&format!("live-{i}"))), T0.plus(i));
    }
    // Used 89 days before T0: alive through every copy below, expired at the look two days later. (An item
    // that has expired by the time of a copy leaves in that copy's own record.)
    let old = id_of(copy(&mut history, &mut store, &text("expires"), Time(T0.0 - 89 * Time::DAY)));
    let a = id_of(copy(&mut history, &mut store, &text("deleted"), T0.plus(20)));
    let images: Vec<ItemId> = (0..3).map(|i| id_of(copy(&mut history, &mut store, &Content::Image(picture(20 + i, 8, 8)), T0.plus(21 + i64::from(i))))).collect();
    let later = T0.plus(2 * Time::DAY);
    history.at(later, &mut store);
    history.delete(a, later.plus(1), &mut store).unwrap();
    history.clear(Clear { kind: Some(ft_clip_core::model::Kind::Image), pinned_too: false }, later.plus(2), &mut store).unwrap();
    let lowered = ClipSettings { max_items: 10, ..ClipSettings::default() };
    history.set_settings(lowered, later.plus(3), &mut store).unwrap();
    let log = fs::read(dir.path().join("history.log")).unwrap();
    let causes: Vec<(Cause, Vec<ItemId>)> = records(&log)
        .into_iter()
        .filter_map(|(_, _, r)| match r {
            Record::Remove { cause, ids } => Some((cause, ids)),
            _ => None,
        })
        .collect();
    assert_eq!(causes.len(), 4, "{causes:?}");
    assert_eq!(causes[0], (Cause::Expiry, vec![old]));
    assert_eq!(causes[1], (Cause::Delete, vec![a]));
    assert_eq!(causes[2].0, Cause::Clear);
    let mut cleared = causes[2].1.clone();
    cleared.sort();
    assert_eq!(cleared, images);
    assert_eq!(causes[3].0, Cause::Limit);
    assert_eq!(causes[3].1.len(), 2);
}

#[test]
fn cd_09_and_cd_12_existing_paths_are_confirmed_by_the_file_system_and_kinds_survive_a_restart() {
    let dir = TempDir::new("identity");
    let tree = dir.path().join("Tree");
    fs::create_dir_all(&tree).unwrap();
    fs::write(tree.join("One.txt"), b"1").unwrap();
    fs::write(tree.join("n"), b"file").unwrap();
    let spell = |s: &str| tree.join(s).to_string_lossy().to_string();
    let store_dir = dir.path().join("store");
    let first = files(&[(&spell("One.txt"), PathKind::File), (&spell("n"), PathKind::File)]);
    let upper = tree.to_string_lossy().to_uppercase();
    let second_paths = [format!("{upper}/N"), format!(r"{upper}\ONE.TXT")];
    let second = files(&[(&second_paths[0], PathKind::Folder), (&second_paths[1], PathKind::File)]);
    {
        let Opened { mut store, mut history, .. } = open(&store_dir);
        let id = id_of(copy(&mut history, &mut store, &first, T0));
        copy(&mut history, &mut store, &text("mid"), T0.plus(1));
        // `n` is now a folder (CD-12); both spellings name the same targets on this file system.
        fs::remove_file(tree.join("n")).unwrap();
        fs::create_dir(tree.join("n")).unwrap();
        assert_eq!(copy(&mut history, &mut store, &second, T0.plus(2)), Decision::Refreshed(id));
    }
    let Opened { store, mut history, .. } = open(&store_dir);
    assert_eq!(zones(&mut history, &store).1, vec![label(&second), "mid".to_string()]);
}
