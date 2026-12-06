//! One test per vector of groups CN, CW and CM (4.8, 4.12) and per D vector of 01's 4.8 read for the history
//! window (4.12), named by its id, testing the part the core decides: the session's answer to each key, command
//! and change, the list and its highlight, and the placement and layout. What only the desktop shows (focus,
//! the taskbar, an input method, real monitors) is the desktop tests'.

mod common;
mod window;

use common::{row, spec_ids, FakeClip, H};
use ft_clip_core::content::Content;
use ft_clip_core::search::names::char_count;
use ft_clip_core::search::Filter;
use ft_clip_core::session::layout::{kept_thumbnail, layout, place, SURFACE};
use ft_clip_core::session::{Effect, Event, Key, Mods, Notice, Status};
use ft_clip_core::settings::TakeMode;
use ft_common::placement::{self as shared, Dpi, PlaceInput, PointPx, LAUNCHER_SURFACE};
use ft_common::summon::SummonPosition;
use ft_common::surface::{Effect as SurfaceEffect, Event as SurfaceEvent, Foreground, Hide, Input, Mode, Surface};
use window::*;

/// Window handles for the surface: two editors and a window of FinalTools.
const E1: u32 = 10;
const E2: u32 = 11;
const OURS: u32 = 1;

macro_rules! vectors {
    ($($name:ident $body:block)*) => {
        $( #[test] fn $name() $body )*
        /// The ids tested above.
        const TESTED: &[&str] = &[$(stringify!($name)),*];
    };
}

fn takes(fx: &[Effect]) -> Vec<(ft_clip_core::model::ItemId, TakeMode)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Take { id, mode } => Some((*id, *mode)),
            _ => None,
        })
        .collect()
}

fn hides(fx: &[Effect]) -> Vec<bool> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Hide { restore_origin } => Some(*restore_origin),
            _ => None,
        })
        .collect()
}

/// The placement of a moved window.
fn moved(fx: &[Effect]) -> ft_common::placement::Placement {
    fx.iter()
        .find_map(|e| match e {
            Effect::Move { placement, .. } => Some(*placement),
            _ => None,
        })
        .expect("moved")
}

vectors! {
    // ---- 4.8, summon, hide and navigation ----------------------------------------------------------------------
    cw_01 {
        let c = row("CW-01");
        assert!(c[2].contains("`abc`"));
        let mut w = W::plain(texts(&["x"]));
        let fx = w.summon();
        assert!(shown(&fx).is_some() && w.s.visible());
        assert_eq!(w.s.text(), "");
        // The characters typed right after the hotkey go to the search box.
        w.type_text("abc");
        assert_eq!(w.s.text(), "abc");
        assert!(w.log.iter().any(|e| matches!(e, Effect::Search(r) if r.query == "abc")));
    }
    cw_02 {
        let mut w = W::plain(texts(&["x"]));
        w.summon();
        w.type_text("abc");
        let fx = w.toggle();
        // Hidden, the focus given back, nothing taken.
        assert_eq!(fx, vec![Effect::Hide { restore_origin: true }]);
        assert!(!w.s.visible());
        assert!(takes(&w.log).is_empty());
    }
    cw_03 {
        let mut w = W::plain(texts(&["x"]));
        w.summon();
        w.type_text("abc");
        let first = w.key(Key::Escape);
        assert!(first.contains(&Effect::SetText(String::new())) && hides(&first).is_empty());
        assert!(w.s.visible() && w.s.text().is_empty());
        assert_eq!(hides(&w.key(Key::Escape)), vec![true]);
        assert!(!w.s.visible());
    }
    cw_04 {
        let mut w = W::plain(texts(&["x"]));
        w.summon();
        let fx = w.ev(Event::Deactivated);
        assert_eq!(fx, vec![Effect::Hide { restore_origin: false }]);
        assert!(takes(&w.log).is_empty());
    }
    cw_05 {
        let mut w = five();
        w.key(Key::Down);
        w.type_text("abc");
        w.ev(Event::FilterChosen(Filter::Image));
        w.toggle();
        w.summon();
        assert_eq!(w.s.text(), "");
        assert_eq!(w.s.view().filter, Filter::All);
        assert_eq!(w.highlighted(), Some((1, "alpha".to_string())));
        assert_eq!(w.rows().len(), 5);
        assert_eq!(w.s.view().top, 0);
    }
    cw_06 {
        let mut w = W::plain(texts(&["other", "hello"]));
        // The history hotkey while the input window is shown: the surface hands over to the history mode, which
        // is summoned like any summon.
        w.summon();
        assert_eq!(w.highlighted(), Some((1, "hello".to_string())));
        let fx = w.key(Key::Enter);
        let id = w.h.id("hello");
        assert_eq!(takes(&fx), vec![(id, TakeMode::Paste)]);
        // Written: hide with the focus back to the original window, then one paste.
        let tail: Vec<&Effect> = w.log.iter().skip_while(|e| !matches!(e, Effect::Hide { .. })).collect();
        assert_eq!(tail, vec![&Effect::Hide { restore_origin: true }, &Effect::Paste]);
        // And the other way: the input window's hotkey while the history is shown hides this mode without
        // giving the focus back, so the input window keeps the original window (REQ-255, REQ-287).
        w.summon();
        assert_eq!(w.ev(Event::Replaced), vec![Effect::Hide { restore_origin: false }]);
    }
    cw_08 {
        let mut w = W::plain(H::new());
        let fx = w.summon();
        assert!(shown(&fx).is_some());
        assert!(w.s.view().rows.is_empty());
        assert_eq!(w.s.view().status, Some(Status::Empty));
    }
    cw_09 {
        let mut w = W::plain(H::new());
        assert_eq!(w.ev(Event::HotkeyRegistered { ok: false }), vec![Effect::Notify(Notice::HotkeyUnavailable(HOTKEY))]);
        assert!(w.ev(Event::HotkeyRegistered { ok: true }).is_empty());
    }
    cw_10 {
        let c = row("CW-10");
        assert!(c[1].contains("普通区共 5 条") && c[1].contains("高亮第 3 条") && c[3].contains("现在是第 4 行"));
        let mut w = five();
        w.key(Key::Down);
        w.key(Key::Down);
        assert_eq!(w.highlighted(), Some((3, "gamma".to_string())));
        w.copy("new text");
        assert_eq!(w.rows()[0], "new text");
        assert_eq!(w.highlighted(), Some((4, "gamma".to_string())));
    }
    cw_11 {
        let c = row("CW-11");
        assert!(c[1].contains("U+20000") && c[3].contains("字符数为 7"));
        let text = "甲\u{20000}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let mut h = H::new();
        h.copy("T", &FakeClip::new().text(text));
        let id = h.id("T");
        let Content::Text(t) = &h.store.bodies[&id] else { panic!() };
        assert_eq!(char_count(t.units()), 7);
    }
    // CW-12 and CW-13 end with a take (Enter, and where the paste lands), which is 6c's; these test up to it.
    cw_12 {
        // E1 in front; the history summoned; `he` typed; the window then without the keyboard focus and E2 in
        // front (the tester's method; the session is told nothing of it).
        let mut w = W::plain(texts(&["hello", "help", "world"]));
        let mut s = Surface::new();
        assert_eq!(s.handle(SurfaceEvent::Hotkey { mode: Mode::History, focused: false, allowed: true }).len(), 1);
        w.summon();
        s.handle(SurfaceEvent::Shown { mode: Mode::History, foreground: Foreground::Other(E1) });
        s.handle(SurfaceEvent::StepEnded);
        w.type_text("he");
        w.key(Key::Down);
        let (text, view) = (w.s.text().to_string(), w.s.view().clone());
        assert_eq!(view.rows.len(), 2);
        // The hotkey again: not hidden, back to the front, not a new summon (REQ-248, REQ-250 does not apply).
        let fx = s.handle(SurfaceEvent::Hotkey { mode: Mode::History, focused: false, allowed: true });
        assert_eq!(fx, vec![SurfaceEffect::Deliver { mode: Mode::History, input: Input::Hotkey { focused: false } }]);
        assert_eq!(w.ev(Event::Hotkey { focused: false, at: AT_0 }), vec![Effect::Focus]);
        s.handle(SurfaceEvent::Shown { mode: Mode::History, foreground: Foreground::Other(E2) });
        s.handle(SurfaceEvent::StepEnded);
        assert!(w.s.visible());
        assert_eq!((w.s.text(), w.s.view()), (text.as_str(), &view));
        // `l` goes to the search box: `hel`.
        w.type_text("hel");
        assert_eq!(w.s.text(), "hel");
        // The origin is E2 now (REQ-287): a hide that gives the focus back gives it to E2.
        assert_eq!(s.origin(), Some(E2));
        assert_eq!(s.handle(SurfaceEvent::Hidden { mode: Mode::History, restore: true }), vec![SurfaceEffect::Hide(Hide::Restore(Some(E2)))]);
    }
    cw_13 {
        // E1 in front at the summon; then the window without the focus and a window of FinalTools in front, or
        // none at all.
        for fg in [Foreground::Ours(OURS), Foreground::None] {
            let mut w = W::plain(texts(&["hello"]));
            let mut s = Surface::new();
            s.handle(SurfaceEvent::Hotkey { mode: Mode::History, focused: false, allowed: true });
            w.summon();
            s.handle(SurfaceEvent::Shown { mode: Mode::History, foreground: Foreground::Other(E1) });
            s.handle(SurfaceEvent::StepEnded);
            assert_eq!(s.origin(), Some(E1));
            s.handle(SurfaceEvent::Hotkey { mode: Mode::History, focused: false, allowed: true });
            assert_eq!(w.ev(Event::Hotkey { focused: false, at: AT_0 }), vec![Effect::Focus]);
            s.handle(SurfaceEvent::Shown { mode: Mode::History, foreground: fg });
            s.handle(SurfaceEvent::StepEnded);
            assert!(w.s.visible());
            // No origin from then on: E1 is not given the focus back, and a paste has nowhere to go (REQ-282).
            assert_eq!(s.origin(), None);
            assert_eq!(s.handle(SurfaceEvent::Hidden { mode: Mode::History, restore: true }), vec![SurfaceEffect::Hide(Hide::Restore(None))]);
        }
    }
    cw_14 {
        // The input window shown and focused with `abc`; the history hotkey while the do-not-disturb gate refuses.
        let mut w = W::plain(texts(&["hello"]));
        let mut s = Surface::new();
        s.handle(SurfaceEvent::Hotkey { mode: Mode::Launcher, focused: false, allowed: true });
        s.handle(SurfaceEvent::Shown { mode: Mode::Launcher, foreground: Foreground::Other(E1) });
        s.handle(SurfaceEvent::StepEnded);
        let fx = s.handle(SurfaceEvent::Hotkey { mode: Mode::History, focused: true, allowed: false });
        // Refused: neither session is told anything, so the input window is not hidden, keeps `abc` and the focus,
        // and the history is not summoned (REQ-255, WIN-204).
        assert_eq!(fx, vec![SurfaceEffect::Refused { mode: Mode::History }]);
        assert!(s.handle(SurfaceEvent::StepEnded).is_empty());
        assert_eq!((s.shown(), s.origin()), (Some(Mode::Launcher), Some(E1)));
        assert!(!w.s.visible());
        assert!(w.log.iter().all(|e| !matches!(e, Effect::Show { .. })));
        // Without the gate's refusal the same press is the switch.
        let fx = s.handle(SurfaceEvent::Hotkey { mode: Mode::History, focused: true, allowed: true });
        assert_eq!(fx[0], SurfaceEffect::Deliver { mode: Mode::Launcher, input: Input::Replaced });
        assert!(shown(&w.summon()).is_some());
    }

    cn_01 {
        let mut w = five();
        w.key(Key::Down);
        assert_eq!(w.highlighted().unwrap().0, 2);
    }
    cn_02 {
        let mut w = five();
        for _ in 0..4 {
            w.key(Key::Down);
        }
        assert_eq!(w.highlighted().unwrap().0, 5);
        w.key(Key::Down);
        assert_eq!(w.highlighted().unwrap().0, 1);
    }
    cn_03 {
        let mut w = five();
        w.key(Key::Up);
        assert_eq!(w.highlighted().unwrap().0, 5);
    }
    cn_04 {
        let mut w = five();
        w.key(Key::Down);
        w.key(Key::Down);
        assert_eq!(w.highlighted().unwrap().0, 3);
        // `a` leaves four of the five.
        w.type_text("a");
        assert_eq!(w.rows(), vec!["alpha", "beta", "gamma", "delta"]);
        assert_eq!(w.highlighted(), Some((1, "alpha".to_string())));
    }
    cn_05 {
        let mut w = five();
        w.key(Key::Down);
        assert_eq!(w.highlighted().unwrap().0, 2);
        // The focus stays in the search box: the next character is typed there and the list follows it.
        w.type_text("x");
        assert_eq!(w.s.text(), "x");
        assert!(w.rows().is_empty());
        assert_eq!(w.s.view().status, Some(Status::NoMatch));
        w.type_text("lt");
        assert_eq!(w.rows(), vec!["delta"]);
        assert_eq!(w.highlighted().unwrap().0, 1);
    }
    cn_06 {
        let mut w = five();
        let fx = w.ev(Event::RowClicked(3));
        assert_eq!(fx, vec![Effect::Redraw]);
        assert_eq!(w.highlighted(), Some((4, "delta".to_string())));
        assert!(w.s.visible() && takes(&w.log).is_empty());
    }
    cn_07 {
        let mut a = five();
        a.ev(Event::RowDoubleClicked(3));
        let mut b = five();
        b.ev(Event::RowClicked(3));
        b.key(Key::Enter);
        let strip = |log: &[Effect]| -> Vec<Effect> { log.iter().filter(|e| !matches!(e, Effect::Redraw)).cloned().collect() };
        assert_eq!(strip(&a.log), strip(&b.log));
        assert_eq!(takes(&a.log), vec![(a.h.id("delta"), TakeMode::Paste)]);
    }
    cn_08 {
        let mut w = five();
        w.key(Key::Down);
        let fx = w.ev(Event::Key { key: Key::Enter, mods: Mods::NONE, composing: true });
        assert!(fx.is_empty());
        assert!(w.s.visible() && takes(&w.log).is_empty());
        // Arrows belong to the input method too.
        assert!(w.ev(Event::Key { key: Key::Down, mods: Mods::NONE, composing: true }).is_empty());
        assert_eq!(w.highlighted().unwrap().0, 2);
    }

    // ---- 4.12, placement and layout ----------------------------------------------------------------------------
    cm_01 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        w.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 0 };
        let m = monitors(&layout_1());
        let input = shared::place(LAUNCHER_SURFACE, SummonPosition::PointerMonitor, w.at, None, &m);
        w.ev(Event::Hotkey { focused: false, at: w.at });
        let history = *w.s.placement().unwrap();
        assert_eq!((input.monitor, history.monitor), (1, 1));
        assert_placed(&input, &m[1], true);
        assert_placed(&history, &m[1], true);
        assert_ne!(input.width, history.width);
    }
    cm_02 {
        // The input window was dragged to M2; the history window never was: it goes where 主屏幕 puts it.
        let mut w = on_layout(SummonPosition::Remembered);
        w.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 1 };
        let p = shown(&w.summon()).unwrap();
        let m = monitors(&layout_1());
        let primary = place(SummonPosition::PrimaryMonitor, w.at, None, &m);
        assert_eq!(p, primary);
        assert_eq!(p.monitor, 0);
        assert_eq!(w.s.remembered(), None);
        assert!(!w.log.iter().any(|e| matches!(e, Effect::SaveRemembered(_))));
    }
    cm_03 {
        let mut w = on_layout(SummonPosition::Remembered);
        w.summon();
        let m = monitors(&layout_1());
        let drop = PointPx { x: -1000, y: 200 };
        let fx = w.ev(Event::DragEnded { top_left: drop, monitor: 2 });
        assert!(fx.contains(&Effect::SaveRemembered(drop)));
        w.ev(Event::Deactivated);
        // The input window is summoned and hidden meanwhile: it has its own remembered position, and nothing of it
        // reaches this session. Its placement does not depend on the history window's.
        let input = shared::place(LAUNCHER_SURFACE, SummonPosition::Remembered, w.at, None, &m);
        assert_eq!(input.monitor, 0);
        let p = shown(&w.summon()).unwrap();
        assert_eq!((p.monitor, p.x, p.y), (2, drop.x, drop.y));
        assert_placed(&p, &m[2], false);
    }
    cm_04 {
        // A picture of 1920 × 1080, highlighted on M1 at 100 %, the window then dragged to M2 at 150 %.
        let mut w = on_layout(SummonPosition::PointerMonitor);
        w.summon();
        let before = w.s.layout().unwrap();
        let fx = w.ev(Event::DragEnded { top_left: PointPx { x: 2100, y: 200 }, monitor: 1 });
        let after = match fx.iter().find(|e| matches!(e, Effect::Move { .. })).unwrap() {
            Effect::Move { layout, .. } => *layout,
            _ => unreachable!(),
        };
        assert_eq!((before.dpi, after.dpi), (Dpi(96), Dpi(144)));
        let (pw, ph) = (1920, 1080);
        for l in [before, after] {
            // Preview: inside the pane, aspect kept, scaled for this monitor's pixels, never enlarged.
            let (w1, h1) = l.preview_size(pw, ph).unwrap();
            let pane = l.preview.unwrap();
            assert!(w1 as i32 <= pane.width() && h1 as i32 <= pane.height());
            assert!((w1 as f64 / h1 as f64 - pw as f64 / ph as f64).abs() < 0.02);
            // Thumbnail: inside its box, drawn from the kept thumbnail without enlarging it.
            let (tw, th) = l.thumbnail_size(pw, ph);
            let (kw, kh) = kept_thumbnail(pw, ph);
            assert!(tw <= kw && th <= kh, "{tw}x{th} from {kw}x{kh}");
        }
        // Re-laid out for the new scale: 1.5 times the pixels.
        assert!(after.preview.unwrap().width() > before.preview.unwrap().width());
        assert_eq!(after.row(0).height(), Dpi(144).px(44));
    }
    cm_05 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        w.at = PlaceInput { pointer_monitor: 2, foreground_monitor: 0 };
        let p = shown(&w.summon()).unwrap();
        let m = monitors(&layout_1());
        assert_eq!(p.monitor, 2);
        assert_placed(&p, &m[2], true);
        // The list can still be browsed, searched and taken from.
        let l = layout(&p);
        assert!(l.rows >= 1);
        w.type_text("test");
        assert_eq!(w.rows(), vec!["test"]);
        let fx = w.key(Key::Enter);
        assert_eq!(takes(&fx).len(), 1);
    }

    // ---- 01's 4.8 for the history window -----------------------------------------------------------------------
    d_01 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        let p = shown(&w.summon()).unwrap();
        let m = monitors(&layout_1());
        assert_eq!(p.monitor, 0);
        assert_placed(&p, &m[0], true);
        assert!(p.max_rect().bottom <= m[0].work.bottom);
    }
    d_02 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        w.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 0 };
        let p = shown(&w.summon()).unwrap();
        assert_eq!((p.monitor, p.width, p.dpi), (1, scaled(144), Dpi(144)));
        assert_placed(&p, &monitors(&layout_1())[1], true);
    }
    d_03 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        w.at = PlaceInput { pointer_monitor: 2, foreground_monitor: 0 };
        let p = shown(&w.summon()).unwrap();
        let m = monitors(&layout_1());
        assert_eq!(p.monitor, 2);
        assert!(p.x < 0);
        assert_eq!(p.width, scaled(120).min(m[2].work.width()));
        assert_placed(&p, &m[2], true);
    }
    d_04 {
        let mut w = on_layout(SummonPosition::PrimaryMonitor);
        w.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 1 };
        let p = shown(&w.summon()).unwrap();
        assert_eq!(p.monitor, 0);
        assert_placed(&p, &monitors(&layout_1())[0], true);
    }
    d_05 {
        let mut w = on_layout(SummonPosition::ForegroundWindowMonitor);
        w.at = PlaceInput { pointer_monitor: 0, foreground_monitor: 1 };
        let p = shown(&w.summon()).unwrap();
        assert_eq!(p.monitor, 1);
        assert_placed(&p, &monitors(&layout_1())[1], true);
    }
    d_06 {
        let mut w = on_layout(SummonPosition::Remembered);
        w.summon();
        let drop = PointPx { x: 2000, y: 100 };
        w.ev(Event::DragEnded { top_left: drop, monitor: 1 });
        w.ev(Event::Deactivated);
        let p = shown(&w.summon()).unwrap();
        assert_eq!((p.monitor, p.x, p.y), (1, drop.x, drop.y));
        assert_placed(&p, &monitors(&layout_1())[1], false);
    }
    d_07 {
        let mut w = on_layout(SummonPosition::Remembered);
        w.summon();
        w.ev(Event::DragEnded { top_left: PointPx { x: 2000, y: 100 }, monitor: 1 });
        w.ev(Event::Deactivated);
        let all = monitors(&layout_1());
        w.ev(Event::MonitorsChanged(vec![all[0], all[2]]));
        let fx = w.summon();
        let p = shown(&fx).unwrap();
        assert_eq!(p.monitor, 0);
        assert_placed(&p, &all[0], true);
        let at = PointPx { x: p.x, y: p.y };
        assert!(fx.contains(&Effect::SaveRemembered(at)));
        assert_eq!(w.s.remembered(), Some(at));
        w.ev(Event::Deactivated);
        let again = shown(&w.summon()).unwrap();
        assert_eq!((again.monitor, again.x, again.y), (0, p.x, p.y));
    }
    d_08 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        assert_eq!(shown(&w.summon()).unwrap().width, scaled(96));
        w.ev(Event::Deactivated);
        w.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 0 };
        let p = shown(&w.summon()).unwrap();
        assert_eq!((p.monitor, p.width, p.dpi), (1, scaled(144), Dpi(144)));
        // Sized for 150 %: the same rows as on M1, each 1.5 times as tall.
        let l = layout(&p);
        assert_eq!(l.rows, SURFACE.max_lines);
        assert_eq!(l.row(0).height(), Dpi(144).px(44));
    }
    d_09 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        w.summon();
        w.ev(Event::Deactivated);
        let mut l1 = layout_1();
        l1[0].scale = 1.75;
        let m = monitors(&l1);
        w.ev(Event::MonitorsChanged(m.clone()));
        let p = shown(&w.summon()).unwrap();
        assert_eq!((p.monitor, p.width), (0, scaled(168)));
        assert_placed(&p, &m[0], true);
    }
    d_10 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        let mut l1 = layout_1();
        l1[0].taskbar = "left".into();
        let m = monitors(&l1);
        w.ev(Event::MonitorsChanged(m.clone()));
        let p = shown(&w.summon()).unwrap();
        assert_eq!(p.monitor, 0);
        assert!(p.x >= m[0].work.left);
        assert_placed(&p, &m[0], true);
    }
    d_11 {
        let mut w = on_layout(SummonPosition::PointerMonitor);
        w.summon();
        let fx = w.ev(Event::DragEnded { top_left: PointPx { x: 2100, y: 300 }, monitor: 1 });
        let p = moved(&fx);
        assert_eq!((p.monitor, p.dpi, p.width), (1, Dpi(144), scaled(144)));
        assert_placed(&p, &monitors(&layout_1())[1], false);
        let l = layout(&p);
        assert_eq!(l.window.width(), scaled(144));
        assert_eq!(l.preview.unwrap().right, l.window.right);
    }
}

/// Every id of CN, CW and CM, and D-01 to D-11, has a test above, except CW-07: whether the window has a taskbar
/// button or an `Alt+Tab` entry is a property of the one top-level window, which the core does not make; the
/// desktop test checks it.
#[test]
fn every_vector_of_the_window_groups_has_a_test() {
    let tested: Vec<String> = TESTED.iter().map(|t| t.to_uppercase().replace('_', "-")).collect();
    for group in ["CN", "CW", "CM"] {
        let mut spec = spec_ids(group);
        if group == "CW" {
            spec.retain(|id| id != "CW-07");
        }
        let mut ours: Vec<String> = tested.iter().filter(|t| t.starts_with(&format!("{group}-"))).cloned().collect();
        ours.sort();
        assert_eq!(ours, spec, "{group}");
    }
    let d: Vec<&String> = tested.iter().filter(|t| t.starts_with("D-")).collect();
    let want: Vec<String> = (1..=11).map(|i| format!("D-{i:02}")).collect();
    assert_eq!(d, want.iter().collect::<Vec<_>>());
    // 02's 4.12 reads 01's D-01 to D-11 for the history window.
    assert!(common::SPEC.contains("把 01 的 D-01 ～ D-11 中的「输入窗」换成「历史窗」"));
    assert_eq!(tested.len(), 11 + 10 + 5 + 11);
}
