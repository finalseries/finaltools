//! The program's two hotkeys (02's REQ-249): never both registered while equal.

use ft_common::summon::{EqualHotkeys, Hotkey, Hotkeys};

const ALT_SPACE: Hotkey = Hotkey::DEFAULT;
const ALT_SHIFT_V: Hotkey = Hotkey { ctrl: false, alt: true, shift: true, win: false, virtual_key: 0x56 };
const CTRL_F12: Hotkey = Hotkey { ctrl: true, alt: false, shift: false, win: false, virtual_key: 0x7B };

#[test]
fn req_249_two_different_hotkeys_are_both_registered() {
    let h = Hotkeys::new(ALT_SPACE, ALT_SHIFT_V);
    assert_eq!((h.launcher(), h.history_registered()), (ALT_SPACE, Some(ALT_SHIFT_V)));
}

#[test]
fn req_249_owners_ruling_2026_12_06_equal_at_start_the_launcher_keeps_its_hotkey() {
    // The settings found at start give both modes the same hotkey: the launcher's is registered, the history's
    // is not (the user is told to change it).
    let h = Hotkeys::new(ALT_SHIFT_V, ALT_SHIFT_V);
    assert_eq!((h.launcher(), h.history_registered()), (ALT_SHIFT_V, None));
    // Once the user changes one of them, the history hotkey is registered again.
    let mut h = h;
    assert_eq!(h.set_history(CTRL_F12), Ok(()));
    assert_eq!(h.history_registered(), Some(CTRL_F12));
    let mut h = Hotkeys::new(ALT_SHIFT_V, ALT_SHIFT_V);
    assert_eq!(h.set_launcher(ALT_SPACE), Ok(()));
    assert_eq!(h.history_registered(), Some(ALT_SHIFT_V));
}

#[test]
fn req_249_a_change_that_makes_the_hotkeys_equal_is_refused_and_the_earlier_value_stays() {
    let mut h = Hotkeys::new(ALT_SPACE, ALT_SHIFT_V);
    assert_eq!(h.set_launcher(ALT_SHIFT_V), Err(EqualHotkeys(ALT_SHIFT_V)));
    assert_eq!((h.launcher(), h.history()), (ALT_SPACE, ALT_SHIFT_V));
    assert_eq!(h.set_history(ALT_SPACE), Err(EqualHotkeys(ALT_SPACE)));
    assert_eq!((h.launcher(), h.history()), (ALT_SPACE, ALT_SHIFT_V));
    // Other changes go through.
    assert_eq!(h.set_launcher(CTRL_F12), Ok(()));
    assert_eq!(h.set_history(ALT_SPACE), Ok(()));
    assert_eq!((h.launcher(), h.history_registered()), (CTRL_F12, Some(ALT_SPACE)));
}

#[test]
fn req_249_setting_a_hotkey_to_its_own_value_is_no_change() {
    // Equal at start, the same values given again (a settings file saved unchanged) are not refused.
    let mut h = Hotkeys::new(ALT_SHIFT_V, ALT_SHIFT_V);
    assert_eq!(h.set_launcher(ALT_SHIFT_V), Ok(()));
    assert_eq!(h.set_history(ALT_SHIFT_V), Ok(()));
    assert_eq!(h.history_registered(), None);
}
