//! The rules of the session, the row text and the layout that no single vector pins down: search names
//! (REQ-262, REQ-267), the summary and the fragment (REQ-260, REQ-270), fitting pictures (REQ-261, REQ-263),
//! the narrow window (WIN-203), stale answers, the summon gate, the filter keys and the highlight after a delete.

mod common;
mod window;

use ft_clip_core::content::{FilePath, PathKind};
use ft_clip_core::search::names::{files_row, path_name, text_name, text_row, SUMMARY_UNITS};
use ft_clip_core::search::Filter;
use ft_clip_core::session::layout::{fit, kept_thumbnail, layout, place, SURFACE};
use ft_clip_core::history::Refusal;
use ft_clip_core::session::{Effect, Event, Key, MenuItem, Mods, Notice, Session};
use ft_common::placement::Dpi;
use ft_common::summon::SummonPosition;
use window::*;

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn a_path_is_named_by_its_last_segment_or_its_root() {
    assert_eq!(path_name(r"C:\Users\a\report.final.docx"), "report.final.docx");
    assert_eq!(path_name(r"C:\Users\a\folder\"), "folder");
    assert_eq!(path_name("C:/x/y.txt"), "y.txt");
    assert_eq!(path_name(r"D:\"), r"D:\");
    assert_eq!(path_name("d:"), r"d:\");
    assert_eq!(path_name(r"\\server\share"), r"\\server\share");
    assert_eq!(path_name(r"\\server\share\"), r"\\server\share");
    assert_eq!(path_name(r"\\server\share\dir\f.bin"), "f.bin");
    assert_eq!(path_name(r"\\?\D:\"), r"D:\");
    assert_eq!(path_name(r"\\?\UNC\server\share"), r"\\server\share");
    assert_eq!(path_name(r"\\?\C:\long\name.txt"), "name.txt");
}

#[test]
fn a_text_is_searched_trimmed_with_each_break_run_one_space() {
    assert_eq!(text_name(&u("  a\r\n\r\nb\tc \n")), "a b c");
    assert_eq!(text_name(&u("a  b")), "a  b");
    assert_eq!(text_name(&u("\t\r\n")), "");
    // An unpaired surrogate is one U+FFFD.
    assert_eq!(text_name(&[0x61, 0xD800, 0x62]), "a\u{FFFD}b");
}

#[test]
fn the_summary_starts_at_the_first_visible_character_and_keeps_96_units() {
    let r = text_row(&u("\n\n  ab\r\ncd\te"), &[]);
    assert_eq!(r.text, "ab cd e");
    assert!(!r.cut_before && !r.cut_after);
    let long: String = "x".repeat(200);
    let r = text_row(&u(&long), &[]);
    assert_eq!(r.text.encode_utf16().count(), SUMMARY_UNITS);
    assert!(r.cut_after && !r.cut_before);
    // A character outside the basic plane is never split.
    let astral = format!("{}{}", "x".repeat(SUMMARY_UNITS - 1), "\u{20000}");
    let r = text_row(&u(&astral), &[]);
    assert_eq!(r.text, "x".repeat(SUMMARY_UNITS - 1));
    assert!(r.cut_after);
}

#[test]
fn marks_follow_the_search_name_onto_the_row() {
    // Search name "ab cd": the 'c' is index 3; on the row a CR LF is one space, so it is index 3 there too.
    let r = text_row(&u("ab\r\n\r\ncd"), &[3, 4]);
    assert_eq!(r.text, "ab  cd");
    assert_eq!(spans(&r.marks), [(4, 6)]);
}

#[test]
fn a_mark_beyond_the_summary_shows_a_fragment_from_eight_characters_before_it() {
    let text = format!("{}needle", "y".repeat(150));
    let at = 150u32;
    let r = text_row(&u(&text), &(at..at + 6).collect::<Vec<_>>());
    assert!(r.cut_before);
    assert!(r.text.starts_with("yyyyyyyyneedle"));
    assert_eq!(spans(&r.marks), [(8, 14)]);
}

#[test]
fn a_file_row_names_the_path_that_hit() {
    let p = |s: &str| FilePath { path: s.to_string(), kind: PathKind::File };
    let paths = [p(r"C:\a\first.txt"), p(r"C:\b\second.txt")];
    assert_eq!(files_row(&paths, None).text, "first.txt");
    let r = files_row(&paths, Some((1, &[0, 1, 2])));
    assert_eq!(r.text, "second.txt");
    assert_eq!(spans(&r.marks), [(0, 3)]);
}

#[test]
fn pictures_fit_their_box_and_are_never_enlarged() {
    assert_eq!(fit(1920, 1080, 64, 36), (64, 36));
    assert_eq!(fit(1000, 10, 64, 36), (64, 1));
    assert_eq!(fit(10, 1000, 64, 36), (1, 36));
    assert_eq!(fit(20, 10, 64, 36), (20, 10));
    assert_eq!(kept_thumbnail(4000, 3000), (256, 192));
    assert_eq!(kept_thumbnail(100, 50), (100, 50));
    for dpi in [96, 120, 144, 168, 192, 240] {
        let m = one_monitor_at(dpi);
        let l = layout(&place(SummonPosition::PrimaryMonitor, AT_0, None, &m));
        for (w, h) in [(1, 1), (40, 20), (300, 300), (5000, 100), (100, 5000)] {
            let (tw, th) = l.thumbnail_size(w, h);
            assert!(tw <= w.max(1) && th <= h.max(1), "{dpi}: {w}x{h} -> {tw}x{th}");
            assert!(tw as i32 <= Dpi(dpi).px(64) && th as i32 <= Dpi(dpi).px(36));
            let (pw, ph) = l.preview_size(w, h).unwrap();
            assert!(pw <= w && ph <= h);
        }
    }
}

fn one_monitor_at(dpi: u32) -> Vec<ft_common::placement::MonitorInfo> {
    let mut m = one_monitor();
    m[0].dpi = Dpi(dpi);
    m
}

#[test]
fn a_narrow_work_area_drops_the_preview_and_a_short_one_shows_fewer_rows() {
    let mut m = one_monitor();
    let full = layout(&place(SummonPosition::PrimaryMonitor, AT_0, None, &m));
    assert!(full.preview.is_some() && full.rows == SURFACE.max_lines);
    m[0].work.right = m[0].work.left + 600;
    m[0].work.bottom = m[0].work.top + 300;
    let small = layout(&place(SummonPosition::PrimaryMonitor, AT_0, None, &m));
    assert!(small.preview.is_none());
    assert_eq!(small.list.right, small.window.right);
    assert!(small.rows >= 1 && small.rows < SURFACE.max_lines);
    assert!(small.window.bottom <= 300);
    assert!(small.row(small.rows - 1).bottom <= small.status.top);
}

#[test]
fn the_parts_of_the_window_do_not_overlap() {
    let l = layout(&place(SummonPosition::PrimaryMonitor, AT_0, None, &one_monitor()));
    assert!(l.search_box.right <= l.chips[0].left);
    assert!(l.chips.windows(2).all(|c| c[0].right == c[1].left));
    assert_eq!(l.chips[3].right, l.window.right);
    assert_eq!(l.row_at(1, l.list.top), Some(0));
    assert_eq!(l.chip_at(l.chips[2].left, 0), Some(2));
    assert_eq!(l.row_at(1, l.status.top), None);
}

#[test]
fn the_summon_gate_can_refuse() {
    let mut w = W::plain(texts(&["x"]));
    w.s = Session::new(settings(SummonPosition::PointerMonitor), one_monitor(), None, Box::new(Allow(false)));
    w.publish();
    let fx = w.summon();
    assert!(shown(&fx).is_none());
    assert!(!w.s.visible());
}

#[test]
fn a_stale_answer_is_ignored() {
    let mut w = five();
    w.answer = false;
    w.type_text("e");
    w.type_text("ep");
    assert_eq!(w.requests.len(), 2);
    let before = w.s.view().clone();
    assert!(w.answer_request(0).is_empty());
    assert_eq!(w.s.view(), &before);
    w.answer_request(1);
    assert_eq!(w.rows(), vec!["epsilon"]);
}

#[test]
fn the_session_says_while_its_rows_wait_for_the_current_answer() {
    let mut w = five();
    assert!(!w.s.searching());
    w.answer = false;
    w.type_text("e");
    w.type_text("ep");
    assert!(w.s.searching());
    // The earlier query's answer does not end the wait.
    w.answer_request(0);
    assert!(w.s.searching());
    w.answer_request(1);
    assert!(!w.s.searching());
    assert_eq!(w.rows(), vec!["epsilon"]);
}

#[test]
fn tab_steps_through_the_filters_both_ways() {
    let mut w = five();
    let mut seen = Vec::new();
    for _ in 0..4 {
        w.key(Key::Tab);
        seen.push(w.s.view().filter);
    }
    assert_eq!(seen, vec![Filter::Text, Filter::Image, Filter::Files, Filter::All]);
    w.chord(Key::Tab, Mods::SHIFT);
    assert_eq!(w.s.view().filter, Filter::Files);
    assert!(w.rows().is_empty());
    w.chord(Key::Tab, Mods::SHIFT);
    w.chord(Key::Tab, Mods::SHIFT);
    assert_eq!(w.s.view().filter, Filter::Text);
    assert_eq!(w.rows().len(), 5);
    assert_eq!(w.highlighted().unwrap().0, 1);
}

#[test]
fn after_a_delete_the_next_item_is_highlighted() {
    let mut w = five();
    w.key(Key::Down);
    w.key(Key::Down);
    w.chord(Key::D, Mods::CTRL);
    assert_eq!(w.rows(), vec!["alpha", "beta", "delta", "epsilon"]);
    assert_eq!(w.highlighted(), Some((3, "delta".to_string())));
    // The last row deleted: the one before it.
    w.key(Key::Up);
    w.key(Key::Up);
    w.key(Key::Up);
    assert_eq!(w.highlighted().unwrap().1, "epsilon");
    w.chord(Key::D, Mods::CTRL);
    assert_eq!(w.highlighted(), Some((3, "delta".to_string())));
}

#[test]
fn no_menu_key_is_a_single_editing_key() {
    for item in [MenuItem::Paste, MenuItem::CopyOnly, MenuItem::Pin, MenuItem::Unpin, MenuItem::Delete] {
        let (_, mods) = item.key();
        assert!(mods.ctrl || mods.shift || mods.alt, "{item:?}");
        assert!(item.key_label().contains('+'));
    }
}

#[test]
fn losing_activation_under_a_menu_keeps_the_window() {
    let mut w = five();
    w.summon();
    let fx = w.key(Key::Apps);
    assert!(fx.iter().any(|e| matches!(e, Effect::ShowItemMenu { .. })));
    assert!(w.ev(Event::Deactivated).is_empty());
    assert!(w.s.visible());
    w.ev(Event::MenuClosed);
    assert_eq!(w.ev(Event::Deactivated), vec![Effect::Hide { restore_origin: false }]);
}

#[test]
fn a_menu_choice_for_a_gone_item_does_nothing() {
    let mut w = five();
    let id = w.h.id("gamma");
    w.key(Key::Down);
    w.key(Key::Down);
    w.chord(Key::D, Mods::CTRL);
    assert!(w.ev(Event::MenuChosen { id, item: MenuItem::Paste }).is_empty());
}

/// Mark ranges as (start, end) pairs.
fn spans(marks: &[std::ops::Range<u32>]) -> Vec<(u32, u32)> {
    marks.iter().map(|r| (r.start, r.end)).collect()
}

/// REQ-260, REQ-267: the summary shows all seven line breaks and the tab as spaces; the search name joins only
/// runs of CR, LF and tab, so U+000B, U+000C, U+0085, U+2028 and U+2029 stay in it, and the marks still land
/// on the characters shown.
#[test]
fn the_summary_shows_seven_line_breaks_as_spaces_and_the_name_keeps_five_of_them() {
    let t = u("x\u{0B}\u{0C}y\u{85}\u{2028}\u{2029}z\r\n\tw");
    assert_eq!(text_row(&t, &[]).text, "x  y   z  w");
    assert_eq!(text_name(&t), "x\u{0B}\u{0C}y\u{85}\u{2028}\u{2029}z w");
    // At either end they are white space, trimmed as REQ-267 trims, and the summary starts after them.
    assert_eq!(text_name(&u("\u{2028}a\u{85}")), "a");
    assert_eq!(text_row(&u("\u{2029}\u{0B}a"), &[]).text, "a");
    // The name's `w` is index 9; on the row it is index 10 (the CR LF is one space, the tab another).
    let r = text_row(&t, &[9]);
    assert_eq!(spans(&r.marks), [(10, 11)]);
    // The name's `z` is index 7, the same on the row.
    assert_eq!(spans(&text_row(&t, &[7]).marks), [(7, 8)]);
}

/// REQ-243, CI-10: a take refused because the text is damaged keeps the window with a notice; the engine's next
/// publication no longer has the item, and the highlight moves as after a delete.
#[test]
fn a_take_of_a_damaged_text_keeps_the_window_and_the_item_leaves_the_list() {
    let mut w = five();
    w.key(Key::Down);
    assert_eq!(w.highlighted(), Some((2, "beta".to_string())));
    w.write = Err(Refusal::TextDamaged);
    let from = w.log.len();
    w.key(Key::Enter);
    let fx = w.log[from..].to_vec();
    assert!(fx.contains(&Effect::Notify(Notice::Refused(Refusal::TextDamaged))), "{fx:?}");
    assert!(!fx.iter().any(|e| matches!(e, Effect::Hide { .. } | Effect::Paste)));
    assert!(w.s.visible());
    w.publish();
    assert_eq!(w.rows(), vec!["alpha", "gamma", "delta", "epsilon"]);
    assert_eq!(w.highlighted(), Some((2, "gamma".to_string())));
}

/// REQ-279, REQ-284: a copy-only take written hides the window with the focus going back, sends no paste, and asks
/// the window crate to settle the modifiers still held.
#[test]
fn a_copy_only_take_hides_and_settles_without_a_paste() {
    let mut w = five();
    let from = w.log.len();
    w.chord(Key::Enter, Mods::SHIFT);
    let fx = w.log[from..].to_vec();
    let tail: Vec<&Effect> = fx.iter().skip_while(|e| !matches!(e, Effect::Hide { .. })).collect();
    assert_eq!(tail, vec![&Effect::Hide { restore_origin: true }, &Effect::Settle]);
    assert!(!fx.contains(&Effect::Paste));
}

/// REQ-282: the paste could not be sent, so the user is told to paste by hand; a paste sent says nothing (REQ-283).
#[test]
fn a_paste_that_could_not_be_sent_asks_for_a_paste_by_hand() {
    let mut w = five();
    w.key(Key::Enter);
    assert_eq!(w.ev(Event::Pasted { sent: false }), vec![Effect::Notify(Notice::PasteByHand)]);
    assert!(w.ev(Event::Pasted { sent: true }).is_empty());
}

/// A take answered after the window was hidden (Esc during the write): nothing is pasted into whatever is in
/// front now and nothing is hidden again; a refusal is still told.
#[test]
fn a_take_answered_after_the_window_was_hidden_pastes_nothing() {
    let mut w = five();
    let mut s = Session::new(settings(SummonPosition::PointerMonitor), one_monitor(), None, Box::new(Allow(true)));
    s.handle(Event::HistoryChanged(w.infos()));
    s.handle(Event::Hotkey { focused: false, at: AT_0 });
    let fx = s.handle(Event::Key { key: Key::Enter, mods: Mods::NONE, composing: false });
    assert!(fx.iter().any(|e| matches!(e, Effect::Take { .. })), "{fx:?}");
    s.handle(Event::Key { key: Key::Escape, mods: Mods::NONE, composing: false });
    assert!(!s.visible());
    assert!(s.handle(Event::TakeDone(Ok(ft_clip_core::history::Written { skipped_paths: 0 }))).is_empty());
    // A second take, refused after the hide: told, nothing else.
    s.handle(Event::Hotkey { focused: false, at: AT_0 });
    s.handle(Event::Key { key: Key::Enter, mods: Mods::NONE, composing: false });
    s.handle(Event::Replaced);
    assert_eq!(s.handle(Event::TakeDone(Err(Refusal::ClipboardBusy))), vec![Effect::Notify(Notice::Refused(Refusal::ClipboardBusy))]);
}
