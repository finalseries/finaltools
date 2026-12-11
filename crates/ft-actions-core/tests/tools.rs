//! The small tools' pure rules (REQ-334, REQ-336, REQ-337): window info's seven lines, screenshot's reading of the
//! system's answers, and the colour picker's pixels, lens and input.

use ft_actions_core::action::Failure;
use ft_actions_core::tools::{
    lens_at, lens_source, may_pick, on_input, pixel_at, snip_failure, snip_policy_off, Area, In, Rgb, Step, WindowFacts, PLACEHOLDER,
};

fn read() -> WindowFacts {
    WindowFacts {
        title: Some("报告.txt - 记事本".into()),
        frame: Some(Area { left: -1920, top: -200, right: -1120, bottom: 400 }),
        pid: Some(4242),
        program: Some(r"C:\Windows\System32\notepad.exe".into()),
    }
}

/// REQ-334's order and values: position as the frame's top-left, size from the frame, physical pixels, a negative
/// origin as it is; the program's name and its full path.
#[test]
fn the_seven_lines_follow_req_334() {
    let lines = read().lines();
    let labels: Vec<&str> = lines.iter().map(|(l, _)| *l).collect();
    assert_eq!(labels, ["标题", "左上角坐标（物理像素）", "宽（物理像素）", "高（物理像素）", "进程编号", "程序名称", "程序所在位置"]);
    let values: Vec<&str> = lines.iter().map(|(_, v)| v.as_str()).collect();
    assert_eq!(values, ["报告.txt - 记事本", "-1920, -200", "800", "600", "4242", "notepad.exe", r"C:\Windows\System32\notepad.exe"]);
}

/// Whatever could not be read shows the one placeholder: nothing read, an empty title, a minimised window's frame.
#[test]
fn what_was_not_read_shows_one_placeholder() {
    for (_, v) in WindowFacts::default().lines() {
        assert_eq!(v, PLACEHOLDER);
    }
    let partial = WindowFacts { title: Some(String::new()), frame: None, program: None, ..read() };
    let values: Vec<String> = partial.lines().into_iter().map(|(_, v)| v).collect();
    assert_eq!(values, [PLACEHOLDER, PLACEHOLDER, PLACEHOLDER, PLACEHOLDER, "4242", PLACEHOLDER, PLACEHOLDER]);
}

/// A title, a path or a screen pixel is the user's: the facts' `Debug` says only which were read, and a colour's
/// says nothing.
#[test]
fn debug_shows_no_colour_and_no_window_value() {
    assert_eq!(format!("{:?}", Rgb(0x1E, 0x90, 0xFF)), "Rgb(..)");
    let shown = format!("{:?}", read());
    for secret in ["报告", "notepad", "4242", "1920"] {
        assert!(!shown.contains(secret), "{shown}");
    }
    assert!(shown.contains("title: true"), "{shown}");
}

/// No handler for the address, from either the system's error or the shell's own code, is "not installed";
/// anything else is a refusal.
#[test]
fn no_association_is_not_installed_from_either_field() {
    assert_eq!(snip_failure(Some(1155), None), Failure::NotInstalled);
    assert_eq!(snip_failure(None, Some(31)), Failure::NotInstalled);
    assert_eq!(snip_failure(Some(5), Some(31)), Failure::NotInstalled);
    assert_eq!(snip_failure(Some(5), Some(5)), Failure::Refused);
    assert_eq!(snip_failure(None, None), Failure::Refused);
}

/// Either policy value of 1 switches the tool off; a missing or other value does not.
#[test]
fn either_policy_value_turns_it_off() {
    assert!(snip_policy_off(Some(1), None));
    assert!(snip_policy_off(None, Some(1)));
    assert!(snip_policy_off(Some(0), Some(1)));
    assert!(!snip_policy_off(None, None));
    assert!(!snip_policy_off(Some(0), Some(2)));
}

/// REQ-337: `#RRGGBB`, upper case, two digits each.
#[test]
fn hex_is_upper_case_rrggbb() {
    assert_eq!(Rgb(0x1E, 0x90, 0xFF).hex(), "#1E90FF");
    assert_eq!(Rgb(0, 0x0A, 0xB).hex(), "#000A0B");
}

/// A top-down BGRX capture of a virtual screen whose left monitor starts at (-1920, -200): the pixel under a
/// physical point is read where it is, and nothing outside the capture is read.
#[test]
fn a_pixel_is_read_where_it_is_with_negative_origins() {
    let area = Area { left: -1920, top: -200, right: 1920, bottom: 1080 };
    let (w, h) = (area.width() as usize, area.height() as usize);
    let mut bits = vec![0u8; w * h * 4];
    let mut put = |x: i32, y: i32, c: Rgb| {
        let at = (((y - area.top) as usize) * w + (x - area.left) as usize) * 4;
        bits[at..at + 4].copy_from_slice(&[c.2, c.1, c.0, 0]);
    };
    put(-1920, -200, Rgb(1, 2, 3));
    put(-1, -200, Rgb(0x1E, 0x90, 0xFF));
    put(0, 0, Rgb(9, 8, 7));
    put(1919, 1079, Rgb(4, 5, 6));
    assert_eq!(pixel_at(&bits, area, -1920, -200), Some(Rgb(1, 2, 3)));
    assert_eq!(pixel_at(&bits, area, -1, -200), Some(Rgb(0x1E, 0x90, 0xFF)));
    assert_eq!(pixel_at(&bits, area, 0, 0), Some(Rgb(9, 8, 7)));
    assert_eq!(pixel_at(&bits, area, 1919, 1079), Some(Rgb(4, 5, 6)));
    for (x, y) in [(-1921, 0), (1920, 0), (0, -201), (0, 1080)] {
        assert_eq!(pixel_at(&bits, area, x, y), None, "({x}, {y})");
    }
    assert_eq!(pixel_at(&bits[..8], area, 0, 0), None, "bits shorter than the area read nothing");
}

/// The lens goes below and right of the pointer, flips at the monitor's right and bottom edges, and stays on the
/// pointer's monitor at every edge and corner, at 100 % and 150 %, on a monitor left of the primary one, and on a
/// monitor smaller than the lens.
#[test]
fn the_lens_stays_on_the_pointers_monitor_at_every_edge() {
    let left = Area { left: -2880, top: -300, right: 0, bottom: 1320 };
    for (w, h, gap) in [(150, 178, 16), (225, 267, 24)] {
        let inside = |a: Area, m: Area| a.left >= m.left && a.top >= m.top && a.right <= m.right && a.bottom <= m.bottom;
        let mid = lens_at(-1500, 500, left, w, h, gap);
        assert_eq!((mid.left, mid.top), (-1500 + gap, 500 + gap), "below and right");
        assert_eq!((mid.width(), mid.height()), (w, h));
        let corner = lens_at(-1, 1319, left, w, h, gap);
        assert_eq!((corner.right, corner.bottom), (-1 - gap, 1319 - gap), "flipped left and up");
        for (x, y) in [(-2880, -300), (-1, -300), (-2880, 1319), (-1, 1319), (-1440, -300), (-1440, 1319), (-2880, 500), (-1, 500)] {
            let lens = lens_at(x, y, left, w, h, gap);
            assert!(inside(lens, left), "({x}, {y}): {lens:?}");
            assert_eq!((lens.width(), lens.height()), (w, h));
        }
        let tiny = Area { left: 0, top: 0, right: 100, bottom: 100 };
        let lens = lens_at(50, 50, tiny, w, h, gap);
        assert_eq!((lens.left, lens.top), (0, 0), "a monitor smaller than the lens keeps its top-left edge");
    }
}

/// The source block is centred on the pointer and cut to its monitor; the cut part lands where it belongs in the
/// lens, and a block wholly off the monitor gives nothing.
#[test]
fn the_lens_source_is_cut_to_the_monitor() {
    let m = Area { left: -1920, top: -200, right: 0, bottom: 880 };
    let (src, dest) = lens_source(-1000, 300, m, 15, 10).unwrap();
    assert_eq!(src, Area { left: -1007, top: 293, right: -992, bottom: 308 });
    assert_eq!(dest, Area { left: 0, top: 0, right: 150, bottom: 150 });
    let (src, dest) = lens_source(-1920, -200, m, 15, 10).unwrap();
    assert_eq!(src, Area { left: -1920, top: -200, right: -1912, bottom: -192 });
    assert_eq!(dest, Area { left: 70, top: 70, right: 150, bottom: 150 });
    let (src, dest) = lens_source(-1, 879, m, 15, 10).unwrap();
    assert_eq!(src, Area { left: -8, top: 872, right: 0, bottom: 880 });
    assert_eq!(dest, Area { left: 0, top: 0, right: 80, bottom: 80 });
    assert_eq!(lens_source(100, 300, m, 15, 10), None);
}

const GUARD: u32 = 1_000;

/// A left press inside the guard (the second press of a double-click on the row) is ignored with its release.
#[test]
fn a_press_inside_the_guard_and_its_release_do_nothing() {
    let mut armed = false;
    assert_eq!(on_input(&mut armed, GUARD, In::LeftDown(GUARD)), Step::Nothing);
    assert_eq!(on_input(&mut armed, GUARD, In::LeftUp), Step::Nothing);
    assert_eq!(on_input(&mut armed, GUARD, In::LeftDown(GUARD - 400)), Step::Nothing);
    assert_eq!(on_input(&mut armed, GUARD, In::LeftUp), Step::Nothing);
    // Message times wrap: a press just past the wrap is after a guard just before it.
    let near = u32::MAX - 5;
    assert_eq!(on_input(&mut armed, near, In::LeftDown(near.wrapping_add(10))), Step::Nothing);
    assert_eq!(on_input(&mut armed, near, In::LeftUp), Step::Pick);
}

/// A release with no press of its own, as of a button held from before the start, does nothing.
#[test]
fn a_release_without_a_press_does_nothing() {
    let mut armed = false;
    assert_eq!(on_input(&mut armed, GUARD, In::LeftUp), Step::Nothing);
    assert!(!armed);
}

/// A press after the guard arms, and its release picks, once.
#[test]
fn the_pick_is_at_the_left_release() {
    let mut armed = false;
    assert_eq!(on_input(&mut armed, GUARD, In::LeftDown(GUARD + 1)), Step::Nothing);
    assert!(armed);
    assert_eq!(on_input(&mut armed, GUARD, In::Other), Step::Nothing, "a move or another key between keeps the arm");
    assert_eq!(on_input(&mut armed, GUARD, In::LeftUp), Step::Pick);
    assert_eq!(on_input(&mut armed, GUARD, In::LeftUp), Step::Nothing, "a second release picks nothing");
}

/// Esc and a right release cancel at once, armed or not.
#[test]
fn escape_and_right_release_cancel_at_once() {
    for e in [In::Escape, In::RightUp] {
        let mut armed = false;
        assert_eq!(on_input(&mut armed, GUARD, e), Step::Cancel);
        let mut armed = false;
        on_input(&mut armed, GUARD, In::LeftDown(GUARD + 1));
        assert_eq!(on_input(&mut armed, GUARD, e), Step::Cancel);
    }
}

/// Other keys, key-ups, the wheel and other buttons do nothing.
#[test]
fn other_input_does_nothing() {
    let mut armed = false;
    for _ in 0..3 {
        assert_eq!(on_input(&mut armed, GUARD, In::Other), Step::Nothing);
    }
    assert!(!armed);
}

/// The picker needs both physical coordinates and every monitor.
#[test]
fn may_pick_needs_both() {
    assert!(may_pick(true, true));
    assert!(!may_pick(false, true));
    assert!(!may_pick(true, false));
    assert!(!may_pick(false, false));
}
