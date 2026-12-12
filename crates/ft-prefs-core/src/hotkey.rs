//! The form a hotkey must have to be registered (REQ-414): one or more modifiers with a main key, or a function key
//! alone other than F12. A stored hotkey of another form loads with its group and is not registered (REQ-416 ③).
//!
//! The key codes are those of Microsoft's Virtual-Key Codes table, which runs from 0x01 to 0xFE. RegisterHotKey's
//! page says F12 is reserved for the debugger and should not be registered as a hotkey.

use ft_common::summon::Hotkey;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// At least one modifier, and a main key.
    Chord,
    /// F1 to F24 with no modifier, F12 excepted.
    FunctionKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormError {
    /// Outside 0x01 to 0xFE, or a row of the table that is not a keyboard key: a mouse button, reserved, unassigned,
    /// undefined, a gamepad control, or `VK_PACKET`.
    NotAKey,
    /// Shift, Ctrl, Alt or Win as the main key.
    ModifierAsMainKey,
    /// A main key with no modifier that is not a function key, for example a bare K.
    NoModifier,
    /// F12 with no modifier.
    F12Alone,
}

const F1: u16 = 0x70;
const F12: u16 = 0x7B;
const F24: u16 = 0x87;

/// Whether `hk` may be registered, and as which form.
pub fn form(hk: Hotkey) -> Result<Form, FormError> {
    let vk = hk.virtual_key;
    let not_a_key = matches!(
        vk,
        0 | 0xFF..=0xFFFF
            // Mouse buttons.
            | 0x01 | 0x02 | 0x04..=0x06
            // Reserved.
            | 0x07 | 0x0A..=0x0B | 0x5E | 0x88..=0x8F | 0xB8..=0xB9 | 0xC1..=0xC2 | 0xE0 | 0xFC
            // Unassigned.
            | 0x0E..=0x0F | 0x97..=0x9F | 0xE8
            // Undefined.
            | 0x3A..=0x40
            // Gamepad.
            | 0xC3..=0xDA
            // VK_PACKET.
            | 0xE7
    );
    if not_a_key {
        return Err(FormError::NotAKey);
    }
    // Shift, Ctrl, Alt; the Windows keys; the left and right Shift, Ctrl and Alt.
    if matches!(vk, 0x10..=0x12 | 0x5B..=0x5C | 0xA0..=0xA5) {
        return Err(FormError::ModifierAsMainKey);
    }
    if hk.ctrl || hk.alt || hk.shift || hk.win {
        return Ok(Form::Chord);
    }
    match vk {
        F12 => Err(FormError::F12Alone),
        F1..=F24 => Ok(Form::FunctionKey),
        _ => Err(FormError::NoModifier),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hk(ctrl: bool, alt: bool, shift: bool, vk: u16) -> Hotkey {
        Hotkey { ctrl, alt, shift, win: false, virtual_key: vk }
    }

    #[test]
    fn form_rule() {
        assert_eq!(form(hk(false, false, false, 0x4B)), Err(FormError::NoModifier), "a bare K");
        assert_eq!(form(hk(false, false, false, F12)), Err(FormError::F12Alone));
        assert_eq!(form(hk(true, false, false, F12)), Ok(Form::Chord), "Ctrl+F12");
        assert_eq!(form(hk(false, false, false, F1)), Ok(Form::FunctionKey));
        assert_eq!(form(hk(false, false, false, F24)), Ok(Form::FunctionKey));
        for (vk, what) in [(0x10, "Shift"), (0x11, "Ctrl"), (0x5B, "LWIN"), (0xA2, "LCONTROL")] {
            assert_eq!(form(hk(true, false, false, vk)), Err(FormError::ModifierAsMainKey), "{what}");
        }
        for vk in [0x00, 0x01, 0x07, 0xFF, 0x100, 0x1FF, 0xFFFF] {
            assert_eq!(form(hk(true, true, false, vk)), Err(FormError::NotAKey), "{vk:#x}");
        }
        assert_eq!(form(hk(true, false, false, 0xFE)), Ok(Form::Chord), "VK_OEM_CLEAR, the table's last row");
        assert_eq!(form(Hotkey { ctrl: false, alt: false, shift: false, win: true, virtual_key: 0x4B }), Ok(Form::Chord), "Win+K");
    }

    /// Every default, and every hotkey the existing tests and the kit use, is a chord: nothing they pin changes.
    #[test]
    fn every_default_and_every_test_chord_is_a_chord() {
        for (what, h) in [
            ("01's default Alt+Space", Hotkey::DEFAULT),
            ("02's default Alt+Shift+V", ft_clip_core::settings::ClipSettings::HOTKEY),
            ("the kit's Ctrl+Alt+Shift+F9", hk(true, true, true, 0x78)),
            ("the kit's history Ctrl+Alt+Shift+F11", hk(true, true, true, 0x7A)),
            ("the live hotkey test's Ctrl+Alt+Shift+F8", hk(true, true, true, 0x77)),
        ] {
            assert_eq!(form(h), Ok(Form::Chord), "{what}");
        }
    }

    #[test]
    fn counts_over_the_whole_u16_range() {
        let passed = (0..=u16::MAX).filter(|vk| form(hk(true, false, false, *vk)).is_ok()).count();
        assert_eq!(passed, 176, "main keys accepted with Ctrl held");
    }
}
