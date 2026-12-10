//! Drawing the result area: Direct2D on a software render target with DirectWrite text, colour fonts on. The
//! render target is created once and kept while the window is hidden; at a hide from the history mode the target
//! and the factory are let go ([`Renderer::release_at_history_hide`]). The input box is a child edit control and
//! draws itself. The launcher draws a [`Scene`], the history mode a [`HistoryScene`].

use std::sync::Arc;

use ft_launcher_core::placement::{INPUT_HEIGHT_DIP, LINE_HEIGHT_DIP};
use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::theme::{Palette, Rgb};

/// The font of every text the launcher draws, and of its input box.
pub const FONT: PCWSTR = w!("Microsoft YaHei UI");
/// The glyphs of action rows: the system's icon font on Windows 10 and 11.
const GLYPH_FONT: PCWSTR = w!("Segoe MDL2 Assets");
const GLYPH_DIP: f32 = 20.0;
pub const NAME_DIP: f32 = 15.0;
const SMALL_DIP: f32 = 12.0;
/// The preview pane's text (S6, design.md section 8).
const BODY_DIP: f32 = 13.0;
pub const ICON_DIP: u32 = 32;
const MARGIN: f32 = 16.0;
const TEXT_LEFT: f32 = 60.0;

/// A text and the character indices to mark in it (REQ-51).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marked {
    pub text: String,
    pub marks: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SceneLine {
    Header(String),
    Row {
        selected: bool,
        name: Marked,
        /// The alias the match went through (REQ-34), with its marks, and the detail that tells same-named
        /// entries apart (REQ-24).
        second: Option<Marked>,
        /// Text after the name, such as the broken mark of a user item (REQ-32).
        flag: Option<String>,
        /// `None` draws the placeholder (REQ-25).
        icon: Option<Arc<Vec<u8>>>,
        icon_px: u32,
    },
    /// An action (03's REQ-304): a monochrome glyph where an entry has its icon, the name, and its target under it.
    Action {
        selected: bool,
        name: Marked,
        second: Option<Marked>,
        glyph: char,
    },
    Status(String),
}

/// Everything one paint needs, copied out of the app state.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub palette: Palette,
    pub dpi: u32,
    pub lines: Vec<SceneLine>,
    /// The chip of what is attached, in the input row left of the input box (03's REQ-329).
    pub chip: Option<Chip>,
}

/// The chip as it is drawn: its label and the room it has, in DIP from the left of the input row. `Debug` shows the
/// label's length, never the label: it is cut from what is attached (03's SAFE-303).
#[derive(Clone, PartialEq)]
pub struct Chip {
    pub label: String,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl std::fmt::Debug for Chip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chip")
            .field("label_chars", &self.label.chars().count())
            .field("left", &self.left)
            .field("top", &self.top)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

/// The chip's inner margin left and right of its label, in DIP.
pub const CHIP_PAD: f32 = 8.0;

pub struct Renderer {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    name: IDWriteTextFormat,
    small: IDWriteTextFormat,
    /// The preview pane's text: wrapped, from the top.
    body: IDWriteTextFormat,
    /// An action row's glyph, centred in the icon's place.
    glyph: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
}

fn color(c: Rgb) -> D2D1_COLOR_F {
    let [r, g, b] = c.f32();
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

/// UTF-16 ranges of the marked characters, merged where they touch.
fn ranges(text: &str, marks: &[u32]) -> Vec<DWRITE_TEXT_RANGE> {
    let mut starts = Vec::with_capacity(text.chars().count() + 1);
    let mut at = 0u32;
    for c in text.chars() {
        starts.push(at);
        at += c.len_utf16() as u32;
    }
    starts.push(at);
    let mut out: Vec<DWRITE_TEXT_RANGE> = Vec::new();
    for &m in marks {
        let i = m as usize;
        if i + 1 >= starts.len() {
            continue;
        }
        let (s, e) = (starts[i], starts[i + 1]);
        match out.last_mut() {
            Some(r) if r.startPosition + r.length == s => r.length = e - r.startPosition,
            _ => out.push(DWRITE_TEXT_RANGE { startPosition: s, length: e - s }),
        }
    }
    out
}

impl Renderer {
    pub fn new() -> Result<Renderer> {
        // SAFETY: factory creation; the objects are owned here.
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |size: f32, weight: DWRITE_FONT_WEIGHT| -> Result<IDWriteTextFormat> {
                let f = dwrite.CreateTextFormat(FONT, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                let sign = dwrite.CreateEllipsisTrimmingSign(&f)?;
                let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                f.SetTrimming(&trimming, &sign)?;
                Ok(f)
            };
            let name = format(NAME_DIP, DWRITE_FONT_WEIGHT_NORMAL)?;
            let small = format(SMALL_DIP, DWRITE_FONT_WEIGHT_NORMAL)?;
            let body = dwrite.CreateTextFormat(FONT, None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, BODY_DIP, w!(""))?;
            body.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            body.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            let glyph = dwrite.CreateTextFormat(GLYPH_FONT, None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, GLYPH_DIP, w!(""))?;
            glyph.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            glyph.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            Ok(Renderer { d2d, dwrite, name, small, body, glyph, target: None })
        }
    }

    fn target(&mut self, hwnd: HWND, size: D2D_SIZE_U, dpi: f32) -> Result<ID2D1HwndRenderTarget> {
        if let Some(t) = &self.target {
            // SAFETY: plain calls on a target we own.
            let resized = unsafe { t.Resize(&size) };
            if resized.is_ok() {
                // SAFETY: as above.
                unsafe { t.SetDpi(dpi, dpi) };
                return Ok(t.clone());
            }
            // A target that cannot take the new size is replaced, so the window is not left blank.
            self.target = None;
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
        // SAFETY: the structures outlive the call.
        let t = unsafe { self.d2d.CreateHwndRenderTarget(&props, &hprops)? };
        self.target = Some(t.clone());
        Ok(t)
    }

    /// Paints the whole client area; whether the whole frame was drawn. A lost target is dropped and made again on
    /// the next paint.
    pub fn paint(&mut self, hwnd: HWND, scene: &Scene) -> bool {
        self.frame(hwnd, scene.dpi as f32, |r, t, width, height| r.draw(t, scene, width, height))
    }

    /// One frame over the whole client area at `dpi`: `draw` gets the target and the size in DIP. Whether the frame
    /// was drawn: the target was there, every drawing step succeeded, and the draw ended without error.
    fn frame(&mut self, hwnd: HWND, dpi: f32, draw: impl FnOnce(&Self, &ID2D1HwndRenderTarget, f32, f32) -> Result<()>) -> bool {
        let mut rc = RECT::default();
        // SAFETY: plain query on our window.
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        let size = D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 };
        let Ok(t) = self.target(hwnd, size, dpi) else { return false };
        let width = size.width as f32 * 96.0 / dpi;
        let height = size.height as f32 * 96.0 / dpi;
        // SAFETY: drawing calls between BeginDraw and EndDraw on a target we own.
        let (drawn, ended) = unsafe {
            t.BeginDraw();
            let drawn = draw(self, &t, width, height);
            (drawn, t.EndDraw(None, None))
        };
        if ended.is_err() {
            self.target = None;
        }
        drawn.is_ok() && ended.is_ok()
    }

    fn draw(&self, t: &ID2D1HwndRenderTarget, scene: &Scene, width: f32, height: f32) -> Result<()> {
        let p = &scene.palette;
        // SAFETY: drawing calls inside BeginDraw / EndDraw on a target we own.
        unsafe {
            t.Clear(Some(&color(p.background)));
            let brush = |c: Rgb| t.CreateSolidColorBrush(&color(c), None);
            let border = brush(p.border)?;
            let input = INPUT_HEIGHT_DIP as f32;
            t.DrawLine(point(0.0, input - 0.5), point(width, input - 0.5), &border, 1.0, None);
            if let Some(c) = &scene.chip {
                let r = rect(c.left, c.top, c.left + c.width, c.top + c.height);
                t.FillRectangle(&r, &brush(p.placeholder)?);
                t.DrawRectangle(&rect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5), &border, 1.0, None);
                let inner = rect(r.left + CHIP_PAD, r.top, (r.right - CHIP_PAD).max(r.left + CHIP_PAD), r.bottom);
                self.text(t, &c.label, &[], &self.small, inner, p.text, p.text, DWRITE_FONT_WEIGHT_NORMAL)?;
            }
            for (k, line) in scene.lines.iter().enumerate() {
                let top = input + k as f32 * LINE_HEIGHT_DIP as f32;
                let bottom = top + LINE_HEIGHT_DIP as f32;
                match line {
                    SceneLine::Header(text) => {
                        self.text(t, text, &[], &self.small, rect(MARGIN, top + 18.0, width - MARGIN, bottom), p.secondary, p.secondary, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
                    }
                    SceneLine::Status(text) => {
                        self.text(t, text, &[], &self.name, rect(MARGIN, top, width - MARGIN, bottom), p.secondary, p.secondary, DWRITE_FONT_WEIGHT_NORMAL)?;
                    }
                    SceneLine::Row { selected, name, second, flag, icon, icon_px } => {
                        let (fg, mark) = if *selected { (p.selected_text, p.selected_text) } else { (p.text, p.mark) };
                        if *selected {
                            t.FillRectangle(&rect(0.0, top, width, bottom), &brush(p.selected_background)?);
                        }
                        let icon_rect = rect(MARGIN, top + 6.0, MARGIN + ICON_DIP as f32, top + 6.0 + ICON_DIP as f32);
                        match icon.as_ref().and_then(|px| self.bitmap(t, px, *icon_px)) {
                            Some(b) => t.DrawBitmap(&b, Some(&icon_rect), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                            None => t.FillRectangle(&icon_rect, &brush(p.placeholder)?),
                        }
                        let right = width - MARGIN;
                        let name_box = if second.is_some() { rect(TEXT_LEFT, top + 3.0, right, top + 24.0) } else { rect(TEXT_LEFT, top, right, bottom) };
                        let mut name_text = name.text.clone();
                        if let Some(f) = flag {
                            name_text.push_str("  ");
                            name_text.push_str(f);
                        }
                        self.text(t, &name_text, &name.marks, &self.name, name_box, fg, mark, DWRITE_FONT_WEIGHT_BOLD)?;
                        if let Some(s) = second {
                            let sec = if *selected { p.selected_text } else { p.secondary };
                            self.text(t, &s.text, &s.marks, &self.small, rect(TEXT_LEFT, top + 24.0, right, bottom - 3.0), sec, mark, DWRITE_FONT_WEIGHT_BOLD)?;
                        }
                    }
                    SceneLine::Action { selected, name, second, glyph } => {
                        let (fg, mark, sec) = if *selected { (p.selected_text, p.selected_text, p.selected_text) } else { (p.text, p.mark, p.secondary) };
                        if *selected {
                            t.FillRectangle(&rect(0.0, top, width, bottom), &brush(p.selected_background)?);
                        }
                        let icon_rect = rect(MARGIN, top + 6.0, MARGIN + ICON_DIP as f32, top + 6.0 + ICON_DIP as f32);
                        self.text(t, &glyph.to_string(), &[], &self.glyph, icon_rect, sec, sec, DWRITE_FONT_WEIGHT_NORMAL)?;
                        let right = width - MARGIN;
                        let name_box = if second.is_some() { rect(TEXT_LEFT, top + 3.0, right, top + 24.0) } else { rect(TEXT_LEFT, top, right, bottom) };
                        self.text(t, &name.text, &name.marks, &self.name, name_box, fg, mark, DWRITE_FONT_WEIGHT_BOLD)?;
                        if let Some(s) = second {
                            self.text(t, &s.text, &s.marks, &self.small, rect(TEXT_LEFT, top + 24.0, right, bottom - 3.0), sec, mark, DWRITE_FONT_WEIGHT_BOLD)?;
                        }
                    }
                }
            }
            t.DrawRectangle(&rect(0.5, 0.5, width - 0.5, height - 0.5), &border, 1.0, None);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &self,
        t: &ID2D1HwndRenderTarget,
        text: &str,
        marks: &[u32],
        format: &IDWriteTextFormat,
        r: D2D_RECT_F,
        fg: Rgb,
        mark: Rgb,
        mark_weight: DWRITE_FONT_WEIGHT,
    ) -> Result<()> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: DirectWrite and Direct2D calls on objects owned here.
        unsafe {
            let layout = self.dwrite.CreateTextLayout(&wide, format, (r.right - r.left).max(0.0), (r.bottom - r.top).max(0.0))?;
            let marked = t.CreateSolidColorBrush(&color(mark), None)?;
            for range in ranges(text, marks) {
                layout.SetFontWeight(mark_weight, range)?;
                layout.SetDrawingEffect(&marked.cast::<windows::core::IUnknown>()?, range)?;
            }
            let base: ID2D1SolidColorBrush = t.CreateSolidColorBrush(&color(fg), None)?;
            let rt: &ID2D1RenderTarget = t;
            rt.DrawTextLayout(point(r.left, r.top), &layout, &base, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
        Ok(())
    }

    fn bitmap(&self, t: &ID2D1HwndRenderTarget, pixels: &[u8], px: u32) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap> {
        if pixels.len() != px as usize * px as usize * 4 {
            return None;
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        // SAFETY: the pixel buffer holds `px` rows of `px * 4` bytes and outlives the call.
        unsafe { t.CreateBitmap(D2D_SIZE_U { width: px, height: px }, Some(pixels.as_ptr() as *const _), px * 4, &props) }.ok()
    }
}

/// A picture ready for Direct2D: premultiplied BGRA rows, top row first.
#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
}

impl Picture {
    /// From straight-alpha BGRA rows, as the clipboard history keeps them.
    pub fn from_straight(width: u32, height: u32, straight: &[u8]) -> Picture {
        let mut out = straight.to_vec();
        for px in out.chunks_exact_mut(4) {
            let a = u16::from(px[3]);
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
        Picture { width, height, pixels: out.into() }
    }
}

/// One visible row of the history list (REQ-259 to REQ-262).
#[derive(Clone)]
pub struct HistoryLine {
    pub selected: bool,
    /// The type mark.
    pub kind: &'static str,
    pub text: Marked,
    /// An image row's thumbnail and the size, in DIP, it is drawn at (REQ-261).
    pub thumb: Option<(Picture, f32, f32)>,
    /// Source application and time of last use.
    pub detail: String,
    pub pinned: bool,
    /// The first row of the normal zone after pinned rows: a rule above it (REQ-259).
    pub rule_above: bool,
}

/// What the preview pane holds.
#[derive(Clone)]
pub enum PreviewBody {
    /// Lines from the first one in view, each laid out wrapped; `offset` DIP of the first are scrolled away.
    Lines { pieces: Vec<String>, offset: f32 },
    /// A picture, drawn at this size in DIP.
    Picture(Picture, f32, f32),
    /// The preview is being read.
    Waiting,
    Unavailable(String),
}

#[derive(Clone)]
pub struct PreviewScene {
    pub area: D2D_RECT_F,
    /// Source, time and size (REQ-263).
    pub info: String,
    pub body: PreviewBody,
}

/// Everything one paint of the history mode needs, in DIP.
#[derive(Clone)]
pub struct HistoryScene {
    pub palette: Palette,
    pub dpi: u32,
    pub input_bottom: f32,
    pub list: D2D_RECT_F,
    pub row_height: f32,
    /// 全部, 文本, 图片, 文件, and whether each is the filter in effect (REQ-269).
    pub chips: Vec<(D2D_RECT_F, &'static str, bool)>,
    pub rows: Vec<HistoryLine>,
    /// What the list area says when it has no row (REQ-256, REQ-271).
    pub empty: Option<String>,
    pub preview: Option<PreviewScene>,
    pub status_top: f32,
    pub status: String,
}

/// The preview's left and right margin, in DIP.
pub const PREVIEW_MARGIN: f32 = 8.0;
/// The preview pane's line of source, time and size, in DIP.
pub const PREVIEW_INFO: f32 = 24.0;
const KIND_LEFT: f32 = 10.0;
const ROW_TEXT_LEFT: f32 = 52.0;
const THUMB_GAP: f32 = 8.0;

impl Renderer {
    /// Paints the history mode: the whole client area.
    pub fn paint_history(&mut self, hwnd: HWND, scene: &HistoryScene) {
        let _ = self.frame(hwnd, scene.dpi as f32, |r, t, width, height| r.draw_history(t, scene, width, height));
    }

    /// At a hide from the history mode: the render target and the Direct2D factory are let go and a new factory is
    /// made; the next paint makes the target again (plan 1.6, PERF-208). The factory keeps what its software
    /// rasteriser used for the history's frames: its block, and a scratch block in each thread-pool worker that
    /// drew text (932,576 bytes each, measured). Neither a 1 × 1 frame nor letting the target go alone gives them
    /// back; letting the factory go does, at once. The next frame is then made cold, about 4 ms more (measured).
    pub fn release_at_history_hide(&mut self) {
        self.target = None;
        // SAFETY: factory creation; the object is owned here.
        match unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) } {
            Ok(f) => self.d2d = f,
            Err(e) => crate::util::log(&format!("renderer: a new factory could not be made ({e}); the old one is kept")),
        }
    }

    /// The width, in DIP, of a chip's label on one line, as the chip draws it.
    pub fn label_width(&self, text: &str) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: DirectWrite calls on objects owned here.
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&wide, &self.small, f32::MAX, f32::MAX) else { return text.chars().count() as f32 * SMALL_DIP };
            let mut m = DWRITE_TEXT_METRICS::default();
            match layout.GetMetrics(&mut m) {
                Ok(()) => m.widthIncludingTrailingWhitespace.max(0.0),
                Err(_) => text.chars().count() as f32 * SMALL_DIP,
            }
        }
    }

    /// The height, in DIP, of a preview line laid out wrapped at `width` DIP.
    pub fn line_height(&self, text: &str, width: f32) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: DirectWrite calls on objects owned here.
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&wide, &self.body, width.max(1.0), f32::MAX) else { return BODY_DIP };
            let mut m = DWRITE_TEXT_METRICS::default();
            match layout.GetMetrics(&mut m) {
                Ok(()) => m.height.max(1.0),
                Err(_) => BODY_DIP,
            }
        }
    }

    fn draw_history(&self, t: &ID2D1HwndRenderTarget, s: &HistoryScene, width: f32, height: f32) -> Result<()> {
        let p = &s.palette;
        // SAFETY: drawing calls inside BeginDraw / EndDraw on a target we own.
        unsafe {
            t.Clear(Some(&color(p.background)));
            let brush = |c: Rgb| t.CreateSolidColorBrush(&color(c), None);
            let border = brush(p.border)?;
            t.DrawLine(point(0.0, s.input_bottom - 0.5), point(width, s.input_bottom - 0.5), &border, 1.0, None);
            for (r, label, on) in &s.chips {
                if *on {
                    t.FillRectangle(&rect(r.left + 2.0, r.top + 12.0, r.right - 2.0, r.bottom - 12.0), &brush(p.selected_background)?);
                }
                let fg = if *on { p.selected_text } else { p.secondary };
                self.text(t, label, &[], &self.small, rect(r.left + 16.0, r.top, r.right, r.bottom), fg, fg, DWRITE_FONT_WEIGHT_NORMAL)?;
            }
            let l = s.list;
            for (k, row) in s.rows.iter().enumerate() {
                let top = l.top + k as f32 * s.row_height;
                let bottom = top + s.row_height;
                if row.rule_above {
                    t.DrawLine(point(l.left, top + 0.5), point(l.right, top + 0.5), &border, 1.0, None);
                }
                let (fg, mark, sec) = if row.selected {
                    t.FillRectangle(&rect(l.left, top, l.right, bottom), &brush(p.selected_background)?);
                    (p.selected_text, p.selected_text, p.selected_text)
                } else {
                    (p.text, p.mark, p.secondary)
                };
                self.text(t, row.kind, &[], &self.small, rect(l.left + KIND_LEFT, top, l.left + ROW_TEXT_LEFT, bottom), sec, sec, DWRITE_FONT_WEIGHT_NORMAL)?;
                let mut left = l.left + ROW_TEXT_LEFT;
                if let Some((pic, w, h)) = &row.thumb {
                    let y = top + (s.row_height - h) / 2.0;
                    if let Some(b) = self.picture(t, pic) {
                        t.DrawBitmap(&b, Some(&rect(left, y, left + w, y + h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                    }
                    left += 64.0 + THUMB_GAP;
                }
                let right = l.right - MARGIN;
                self.text(t, &row.text.text, &row.text.marks, &self.name, rect(left, top + 3.0, right, top + 24.0), fg, mark, DWRITE_FONT_WEIGHT_BOLD)?;
                let detail = if row.pinned { format!("置顶  ·  {}", row.detail) } else { row.detail.clone() };
                self.text(t, &detail, &[], &self.small, rect(left, top + 24.0, right, bottom - 3.0), sec, sec, DWRITE_FONT_WEIGHT_NORMAL)?;
            }
            if let Some(e) = &s.empty {
                self.text(t, e, &[], &self.name, rect(l.left + MARGIN, l.top, l.right - MARGIN, l.top + s.row_height), p.secondary, p.secondary, DWRITE_FONT_WEIGHT_NORMAL)?;
            }
            if let Some(pv) = &s.preview {
                let a = pv.area;
                t.DrawLine(point(a.left + 0.5, a.top), point(a.left + 0.5, a.bottom), &border, 1.0, None);
                let (left, right) = (a.left + PREVIEW_MARGIN, a.right - PREVIEW_MARGIN);
                self.text(t, &pv.info, &[], &self.small, rect(left, a.top, right, a.top + PREVIEW_INFO), p.secondary, p.secondary, DWRITE_FONT_WEIGHT_NORMAL)?;
                let body = rect(left, a.top + PREVIEW_INFO, right, a.bottom - PREVIEW_MARGIN);
                t.PushAxisAlignedClip(&body, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
                let drawn = self.preview_body(t, &pv.body, body, p);
                t.PopAxisAlignedClip();
                drawn?;
            }
            t.DrawLine(point(0.0, s.status_top + 0.5), point(width, s.status_top + 0.5), &border, 1.0, None);
            self.text(t, &s.status, &[], &self.small, rect(MARGIN, s.status_top, width - MARGIN, height), p.secondary, p.secondary, DWRITE_FONT_WEIGHT_NORMAL)?;
            t.DrawRectangle(&rect(0.5, 0.5, width - 0.5, height - 0.5), &border, 1.0, None);
        }
        Ok(())
    }

    fn preview_body(&self, t: &ID2D1HwndRenderTarget, body: &PreviewBody, r: D2D_RECT_F, p: &Palette) -> Result<()> {
        // SAFETY: drawing calls inside BeginDraw / EndDraw on a target we own.
        unsafe {
            match body {
                PreviewBody::Lines { pieces, offset } => {
                    let fg = t.CreateSolidColorBrush(&color(p.text), None)?;
                    let width = (r.right - r.left).max(1.0);
                    let mut y = r.top - offset;
                    for piece in pieces {
                        if y >= r.bottom {
                            break;
                        }
                        let wide: Vec<u16> = piece.encode_utf16().collect();
                        let layout = self.dwrite.CreateTextLayout(&wide, &self.body, width, f32::MAX)?;
                        let mut m = DWRITE_TEXT_METRICS::default();
                        layout.GetMetrics(&mut m)?;
                        let rt: &ID2D1RenderTarget = t;
                        rt.DrawTextLayout(point(r.left, y), &layout, &fg, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                        y += m.height.max(1.0);
                    }
                }
                PreviewBody::Picture(pic, w, h) => {
                    if let Some(b) = self.picture(t, pic) {
                        let x = r.left + ((r.right - r.left) - w).max(0.0) / 2.0;
                        let y = r.top + ((r.bottom - r.top) - h).max(0.0) / 2.0;
                        t.DrawBitmap(&b, Some(&rect(x, y, x + w, y + h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                    }
                }
                PreviewBody::Waiting => {}
                PreviewBody::Unavailable(text) => {
                    self.text(t, text, &[], &self.name, rect(r.left, r.top, r.right, r.top + 32.0), p.secondary, p.secondary, DWRITE_FONT_WEIGHT_NORMAL)?;
                }
            }
        }
        Ok(())
    }

    fn picture(&self, t: &ID2D1HwndRenderTarget, pic: &Picture) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap> {
        if pic.pixels.len() != pic.width as usize * pic.height as usize * 4 {
            return None;
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U { width: pic.width, height: pic.height };
        // SAFETY: the buffer holds `height` rows of `width * 4` bytes (checked above) and outlives the call.
        unsafe { t.CreateBitmap(size, Some(pic.pixels.as_ptr() as *const _), pic.width * 4, &props) }.ok()
    }
}

/// A point for the Direct2D calls. The `windows` crate takes the `Vector2` of its numerics crate, a
/// `#[repr(C)]` pair of `f32` in the order x, y, which this crate cannot name; the caller's parameter type
/// decides `T`. Any other `T` is refused before any bytes are reinterpreted.
fn point<T: Copy>(x: f32, y: f32) -> T {
    let name = std::any::type_name::<T>();
    assert!(
        name.starts_with("windows_numerics::") && name.ends_with("::Vector2"),
        "point() builds the numerics Vector2 only, not {name}"
    );
    assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<[f32; 2]>());
    assert_eq!(std::mem::align_of::<T>(), std::mem::align_of::<f32>());
    // SAFETY: `T` is the numerics `Vector2` (checked above): two `f32` fields, x then y, with the size and
    // alignment of `[f32; 2]`, and every bit pattern of an `f32` is valid.
    unsafe { std::mem::transmute_copy(&[x, y]) }
}

#[cfg(test)]
mod tests {
    use super::point;

    #[test]
    #[should_panic(expected = "point() builds the numerics Vector2 only")]
    fn point_refuses_other_types() {
        let _: [u32; 2] = point(1.0, 2.0);
    }
}
