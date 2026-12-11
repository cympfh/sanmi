//! DirectWrite drawing of the candidate window's text (see `candtext.rs`).
//!
//! The window keeps painting its background, border and highlight with GDI
//! in `WM_PAINT`; only the text goes through a Direct2D DC render target
//! bound to the window's device context for that paint. The target is
//! created with DirectWrite's default (system) font fallback, so emoji come
//! from Segoe UI Emoji, drawn in color with
//! `D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT`.

use std::cell::RefCell;

use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;

use crate::candtext::{colorref_rgb, FONT_FACE};

/// One piece of text to draw: top-left corner in the window, text, `COLORREF`.
pub struct Run<'a> {
    pub x: i32,
    pub y: i32,
    pub text: &'a str,
    pub color: u32,
}

pub struct Gfx {
    dwrite: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    /// The text format for one size, rebuilt when the size (DPI) changes.
    format: RefCell<Option<(i32, IDWriteTextFormat)>>,
}

impl Gfx {
    pub fn new() -> windows::core::Result<Gfx> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            // Pixels are the unit (96 DPI): the window is laid out in pixels.
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = d2d.CreateDCRenderTarget(&props)?;
            Ok(Gfx {
                dwrite,
                rt,
                format: RefCell::new(None),
            })
        }
    }

    fn text_format(&self, px: i32) -> windows::core::Result<IDWriteTextFormat> {
        if let Some((p, f)) = self.format.borrow().as_ref() {
            if *p == px {
                return Ok(f.clone());
            }
        }
        let face: Vec<u16> = FONT_FACE.encode_utf16().chain([0]).collect();
        let f = unsafe {
            let f = self.dwrite.CreateTextFormat(
                PCWSTR(face.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px as f32,
                w!("ja-JP"),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f
        };
        *self.format.borrow_mut() = Some((px, f.clone()));
        Ok(f)
    }

    fn layout(&self, px: i32, text: &str) -> windows::core::Result<IDWriteTextLayout> {
        let format = self.text_format(px)?;
        let ws: Vec<u16> = text.encode_utf16().collect();
        unsafe { self.dwrite.CreateTextLayout(&ws, &format, 4096.0, 4096.0) }
    }

    /// The width `text` takes at `px` pixels, with font fallback.
    pub fn width(&self, px: i32, text: &str) -> windows::core::Result<f32> {
        let layout = self.layout(px, text)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m)? };
        Ok(m.widthIncludingTrailingWhitespace)
    }

    /// Draws `runs` onto `hdc` (the whole client area `rc`) in color.
    pub fn draw(&self, hdc: HDC, rc: &RECT, px: i32, runs: &[Run]) -> windows::core::Result<()> {
        unsafe {
            self.rt.BindDC(hdc, rc)?;
            let first = runs.first().map_or([0.0; 3], |r| colorref_rgb(r.color));
            let color = |rgb: [f32; 3]| D2D1_COLOR_F {
                r: rgb[0],
                g: rgb[1],
                b: rgb[2],
                a: 1.0,
            };
            self.rt.BeginDraw();
            let drawn = (|| -> windows::core::Result<()> {
                let brush = self.rt.CreateSolidColorBrush(&color(first), None)?;
                for r in runs {
                    let layout = self.layout(px, r.text)?;
                    brush.SetColor(&color(colorref_rgb(r.color)));
                    self.rt.DrawTextLayout(
                        Vector2 {
                            x: r.x as f32,
                            y: r.y as f32,
                        },
                        &layout,
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
                Ok(())
            })();
            let ended = self.rt.EndDraw(None, None);
            drawn.and(ended)
        }
    }
}
