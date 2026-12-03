//! Colours that stay readable in the light and dark modes and in high contrast (WIN-13). The colour choices
//! themselves belong to 04-preferences; these are the module's defaults.

use windows::core::w;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, SYS_COLOR_INDEX,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn colorref(self) -> COLORREF {
        COLORREF(u32::from(self.0) | (u32::from(self.1) << 8) | (u32::from(self.2) << 16))
    }
    pub fn f32(self) -> [f32; 3] {
        [f32::from(self.0) / 255.0, f32::from(self.1) / 255.0, f32::from(self.2) / 255.0]
    }
    fn from_sys(i: SYS_COLOR_INDEX) -> Rgb {
        // SAFETY: plain query.
        let c = unsafe { GetSysColor(i) };
        Rgb((c & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, ((c >> 16) & 0xFF) as u8)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: Rgb,
    pub text: Rgb,
    pub secondary: Rgb,
    /// Matched characters (REQ-51) on an unselected row; they are also bold.
    pub mark: Rgb,
    pub selected_background: Rgb,
    pub selected_text: Rgb,
    pub border: Rgb,
    pub placeholder: Rgb,
    /// A broken user item's mark (REQ-32).
    pub warning: Rgb,
}

fn high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW { cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    // SAFETY: the structure is sized and outlives the call.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, Some(&mut hc as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    }
    .is_ok();
    ok && hc.dwFlags.contains(HCF_HIGHCONTRASTON)
}

fn apps_use_dark() -> bool {
    let mut v = 1u32;
    let mut size = 4u32;
    // SAFETY: a DWORD read into a local of the right size.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok() && v == 0
}

/// The palette for the current system settings.
pub fn current() -> Palette {
    if high_contrast() {
        let text = Rgb::from_sys(COLOR_WINDOWTEXT);
        return Palette {
            background: Rgb::from_sys(COLOR_WINDOW),
            text,
            secondary: Rgb::from_sys(COLOR_GRAYTEXT),
            mark: text,
            selected_background: Rgb::from_sys(COLOR_HIGHLIGHT),
            selected_text: Rgb::from_sys(COLOR_HIGHLIGHTTEXT),
            border: text,
            placeholder: Rgb::from_sys(COLOR_GRAYTEXT),
            warning: text,
        };
    }
    if apps_use_dark() {
        return Palette {
            background: Rgb(0x20, 0x20, 0x20),
            text: Rgb(0xF2, 0xF2, 0xF2),
            secondary: Rgb(0xA8, 0xA8, 0xA8),
            mark: Rgb(0x60, 0xCD, 0xFF),
            selected_background: Rgb(0x3A, 0x3A, 0x3A),
            selected_text: Rgb(0xFF, 0xFF, 0xFF),
            border: Rgb(0x50, 0x50, 0x50),
            placeholder: Rgb(0x6A, 0x6A, 0x6A),
            warning: Rgb(0xFF, 0x99, 0x80),
        };
    }
    Palette {
        background: Rgb(0xFF, 0xFF, 0xFF),
        text: Rgb(0x1A, 0x1A, 0x1A),
        secondary: Rgb(0x60, 0x60, 0x60),
        mark: Rgb(0x00, 0x5F, 0xB8),
        selected_background: Rgb(0xE5, 0xF0, 0xFB),
        selected_text: Rgb(0x00, 0x00, 0x00),
        border: Rgb(0xC8, 0xC8, 0xC8),
        placeholder: Rgb(0xC0, 0xC0, 0xC0),
        warning: Rgb(0xB0, 0x30, 0x20),
    }
}
