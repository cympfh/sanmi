//! How the candidate window draws its text, and the decisions around it that
//! do not depend on Windows (so they are tested on any OS). The drawing
//! itself is `candgfx.rs` (DirectWrite through a Direct2D DC render target)
//! and `candwin.rs` (the GDI drawing it falls back to).
//!
//! GDI cannot draw color emoji: with `TextOutW` they come out black or as
//! boxes. DirectWrite with color fonts enabled draws them from Segoe UI Emoji
//! (by font fallback); the window uses it when it can be set up, and falls
//! back to GDI for good when setting it up, or any later drawing, fails.

/// The font of every candidate (the same in both renderers).
pub const FONT_FACE: &str = "Yu Gothic UI";
/// Its size in pixels at 96 DPI.
pub const FONT_PX: i32 = 16;

/// Which renderer draws the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    DirectWrite,
    Gdi,
}

/// The renderer in use: `T` is whatever DirectWrite needs, present as long
/// as it works. Once it is lost it stays lost, so one window never switches
/// back and forth between the two looks.
pub struct Renderer<T> {
    gfx: Option<T>,
}

impl<T> Renderer<T> {
    /// From the result of setting DirectWrite up: an error means GDI.
    pub fn new<E>(init: Result<T, E>) -> Self {
        Renderer { gfx: init.ok() }
    }

    pub fn gdi_only() -> Self {
        Renderer { gfx: None }
    }

    pub fn backend(&self) -> Backend {
        if self.gfx.is_some() {
            Backend::DirectWrite
        } else {
            Backend::Gdi
        }
    }

    pub fn gfx(&self) -> Option<&T> {
        self.gfx.as_ref()
    }

    /// DirectWrite failed while drawing or measuring: use GDI from now on.
    pub fn lose(&mut self) {
        self.gfx = None;
    }
}

/// Pixels needed for a width DirectWrite measured: rounded up, so the last
/// glyph is never cut; nonsense (negative, not a number, absurdly large)
/// counts as unknown.
pub fn width_px(w: f32) -> Option<i32> {
    (w.is_finite() && (0.0..=4096.0).contains(&w)).then(|| w.ceil() as i32)
}

/// A column's width: DirectWrite's when it measured one, else GDI's. Never
/// narrower than GDI's, so plain text keeps the room it has always had.
pub fn column_width(gdi: i32, dwrite: Option<f32>) -> i32 {
    dwrite.and_then(width_px).map_or(gdi, |d| d.max(gdi))
}

/// A GDI `COLORREF` (0x00BBGGRR) as red, green and blue in 0..=1.
pub fn colorref_rgb(c: u32) -> [f32; 3] {
    let ch = |shift: u32| ((c >> shift) & 0xff) as f32 / 255.0;
    [ch(0), ch(8), ch(16)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directwrite_is_used_while_it_works() {
        let r: Renderer<u32> = Renderer::new(Ok::<_, ()>(1));
        assert_eq!(r.backend(), Backend::DirectWrite);
        assert_eq!(r.gfx(), Some(&1));
    }

    #[test]
    fn a_failed_setup_means_gdi() {
        let r: Renderer<u32> = Renderer::new(Err("no d2d1.dll"));
        assert_eq!(r.backend(), Backend::Gdi);
        assert!(r.gfx().is_none());
        assert_eq!(Renderer::<u32>::gdi_only().backend(), Backend::Gdi);
    }

    #[test]
    fn once_lost_it_stays_on_gdi() {
        let mut r: Renderer<u32> = Renderer::new(Ok::<_, ()>(1));
        r.lose();
        assert_eq!(r.backend(), Backend::Gdi);
        r.lose();
        assert_eq!(r.backend(), Backend::Gdi);
    }

    #[test]
    fn measured_widths_round_up_and_nonsense_is_unknown() {
        assert_eq!(width_px(0.0), Some(0));
        assert_eq!(width_px(15.2), Some(16));
        assert_eq!(width_px(16.0), Some(16));
        assert_eq!(width_px(-1.0), None);
        assert_eq!(width_px(f32::NAN), None);
        assert_eq!(width_px(f32::INFINITY), None);
        assert_eq!(width_px(1.0e9), None);
    }

    #[test]
    fn a_column_is_never_narrower_than_gdi_made_it() {
        // DirectWrite wider (emoji): its width.
        assert_eq!(column_width(16, Some(23.4)), 24);
        // Narrower (plain text): GDI's, so the window stays as it was.
        assert_eq!(column_width(60, Some(58.1)), 60);
        // Not measured, or nonsense: GDI's.
        assert_eq!(column_width(60, None), 60);
        assert_eq!(column_width(60, Some(f32::NAN)), 60);
    }

    #[test]
    fn colorref_is_blue_green_red() {
        assert_eq!(colorref_rgb(0x0000_0000), [0.0, 0.0, 0.0]);
        assert_eq!(colorref_rgb(0x00ff_ffff), [1.0, 1.0, 1.0]);
        assert_eq!(colorref_rgb(0x0000_00ff), [1.0, 0.0, 0.0]);
        assert_eq!(colorref_rgb(0x00ff_0000), [0.0, 0.0, 1.0]);
        let [r, g, b] = colorref_rgb(0x0033_6699);
        assert!((r - 0x99 as f32 / 255.0).abs() < 1e-6);
        assert!((g - 0x66 as f32 / 255.0).abs() < 1e-6);
        assert!((b - 0x33 as f32 / 255.0).abs() < 1e-6);
    }
}
