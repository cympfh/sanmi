//! The candidate window: a small top-level popup that never takes focus.
//!
//! It lists one page of the focused phrase's candidates with their select
//! keys, highlights the current one, and shows `page/pages` when there is
//! more than one page. Colors come from the system (window / highlight), so
//! it is readable in light and dark themes.

use std::cell::RefCell;
use std::sync::Mutex;

use sanmi_engine::CandidatePage;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::candgfx::{Gfx, Run};
use crate::candtext::{column_width, Backend, Renderer, FONT_PX};
use crate::globals::{module, wide, DllRef};

const CLASS: PCWSTR = w!("sanmi.candidates");
/// Live candidate windows; the class is unregistered when this drops to 0.
static CLASS_USERS: Mutex<usize> = Mutex::new(0);

struct Data {
    page: CandidatePage,
    /// DirectWrite (color emoji) while it works, else GDI.
    renderer: RefCell<Renderer<Gfx>>,
}

pub struct CandidateWindow {
    hwnd: HWND,
    _dll: DllRef,
}

fn hinstance() -> HINSTANCE {
    HINSTANCE(module().0)
}

impl CandidateWindow {
    pub fn new() -> Option<Self> {
        let mut users = CLASS_USERS.lock().ok()?;
        if *users == 0 {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_IME | CS_DROPSHADOW,
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance(),
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
                lpszClassName: CLASS,
                ..Default::default()
            };
            if unsafe { RegisterClassExW(&wc) } == 0 {
                return None;
            }
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinstance()),
                None,
            )
        };
        let hwnd = match hwnd {
            Ok(h) => h,
            Err(_) => {
                if *users == 0 {
                    let _ = unsafe { UnregisterClassW(CLASS, Some(hinstance())) };
                }
                return None;
            }
        };
        // The window's data exists from the start: the renderer is set up
        // once here (any failure means GDI) and the page is replaced by
        // `show`.
        let data = Box::new(Data {
            page: CandidatePage {
                items: Vec::new(),
                selected: None,
                page: 0,
                pages: 0,
            },
            renderer: RefCell::new(Renderer::new(Gfx::new())),
        });
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(data) as isize) };
        *users += 1;
        Some(CandidateWindow {
            hwnd,
            _dll: DllRef::new(),
        })
    }

    /// Shows `page` below `anchor` (screen coordinates of the focused phrase).
    pub fn show(&self, page: CandidatePage, anchor: RECT) {
        if page.items.is_empty() {
            self.hide();
            return;
        }
        unsafe {
            let data = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut Data;
            if data.is_null() {
                return;
            }
            (*data).page = page;
            let (w, h) = measure(self.hwnd, &*data);
            let (x, y) = place(anchor, w, h);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for CandidateWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
        if let Ok(mut users) = CLASS_USERS.lock() {
            *users = users.saturating_sub(1);
            if *users == 0 {
                let _ = unsafe { UnregisterClassW(CLASS, Some(hinstance())) };
            }
        }
    }
}

/// Window position: below the anchor, flipped above it when there is no
/// room, kept inside the monitor's work area.
fn place(anchor: RECT, w: i32, h: i32) -> (i32, i32) {
    let mut x = anchor.left;
    let mut y = anchor.bottom + 2;
    unsafe {
        let mon = MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let wa = mi.rcWork;
            if y + h > wa.bottom {
                y = (anchor.top - h - 2).max(wa.top);
            }
            if x + w > wa.right {
                x = wa.right - w;
            }
            x = x.max(wa.left);
        }
    }
    (x, y)
}

struct Metrics {
    pad: i32,
    row: i32,
    label_w: i32,
}

fn scale(hwnd: HWND, v: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let dpi = if dpi == 0 { 96 } else { dpi as i32 };
    v * dpi / 96
}

fn font(hwnd: HWND) -> HFONT {
    unsafe {
        CreateFontW(
            -scale(hwnd, FONT_PX),
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Yu Gothic UI"),
        )
    }
}

fn text_size(hdc: HDC, s: &str) -> SIZE {
    let mut size = SIZE::default();
    let ws = wide(s);
    unsafe {
        let _ = GetTextExtentPoint32W(hdc, &ws, &mut size);
    }
    size
}

fn footer(page: &CandidatePage) -> Option<String> {
    (page.pages > 1).then(|| format!("{}/{}", page.page + 1, page.pages))
}

/// The font size in pixels at the window's DPI.
fn font_px(hwnd: HWND) -> i32 {
    scale(hwnd, FONT_PX)
}

/// Computes the layout with the window's font in `hdc`. With DirectWrite
/// the columns are as wide as it needs (emoji come from another font) but
/// never narrower than GDI made them; the heights are GDI's, so the rows and
/// the window are the size they have always been.
fn layout(hwnd: HWND, hdc: HDC, page: &CandidatePage, gfx: Option<&Gfx>) -> (Metrics, i32, i32) {
    let pad = scale(hwnd, 6);
    let px = font_px(hwnd);
    let mut label_w = 0;
    let mut text_w = 0;
    let mut text_h = scale(hwnd, 16);
    let dw = |s: &str| gfx.and_then(|g| g.width(px, s).ok());
    for (label, cand) in &page.items {
        let l = text_size(hdc, label);
        let c = text_size(hdc, cand);
        label_w = label_w.max(column_width(l.cx, dw(label)));
        text_w = text_w.max(column_width(c.cx, dw(cand)));
        text_h = text_h.max(l.cy).max(c.cy);
    }
    if let Some(f) = footer(page) {
        text_w = text_w.max(column_width(text_size(hdc, &f).cx, dw(&f)));
    }
    let row = text_h + scale(hwnd, 4);
    let rows = page.items.len() as i32 + footer(page).is_some() as i32;
    let w = pad + label_w + pad + text_w + pad * 2;
    let h = rows * row + pad;
    (Metrics { pad, row, label_w }, w.max(scale(hwnd, 80)), h)
}

fn measure(hwnd: HWND, data: &Data) -> (i32, i32) {
    unsafe {
        let hdc = GetDC(Some(hwnd));
        let f = font(hwnd);
        let old = SelectObject(hdc, f.into());
        let renderer = data.renderer.borrow();
        let (_, w, h) = layout(hwnd, hdc, &data.page, renderer.gfx());
        SelectObject(hdc, old);
        let _ = DeleteObject(f.into());
        ReleaseDC(Some(hwnd), hdc);
        (w, h)
    }
}

fn sys_color(i: SYS_COLOR_INDEX) -> COLORREF {
    COLORREF(unsafe { GetSysColor(i) })
}

fn paint(hwnd: HWND, data: &Data) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let bg = CreateSolidBrush(sys_color(COLOR_WINDOW));
        FillRect(hdc, &rc, bg);
        let _ = DeleteObject(bg.into());
        let border = CreateSolidBrush(sys_color(COLOR_WINDOWTEXT));
        let _ = FrameRect(hdc, &rc, border);
        let _ = DeleteObject(border.into());

        let f = font(hwnd);
        let old = SelectObject(hdc, f.into());
        SetBkMode(hdc, TRANSPARENT);
        let page = &data.page;
        let (m, _, _) = layout(hwnd, hdc, page, data.renderer.borrow().gfx());
        // Backgrounds first (GDI), then every piece of text at once.
        let mut y = m.pad / 2;
        let mut texts: Vec<(i32, i32, String, COLORREF)> = Vec::new();
        for (i, (label, cand)) in page.items.iter().enumerate() {
            let selected = Some(i) == page.selected;
            let color = if selected {
                let hl = CreateSolidBrush(sys_color(COLOR_HIGHLIGHT));
                let r = RECT {
                    left: 1,
                    top: y,
                    right: rc.right - 1,
                    bottom: y + m.row,
                };
                FillRect(hdc, &r, hl);
                let _ = DeleteObject(hl.into());
                sys_color(COLOR_HIGHLIGHTTEXT)
            } else {
                sys_color(COLOR_WINDOWTEXT)
            };
            let ty = y + scale(hwnd, 2);
            texts.push((m.pad, ty, label.clone(), color));
            texts.push((m.pad * 2 + m.label_w, ty, cand.clone(), color));
            y += m.row;
        }
        if let Some(fo) = footer(page) {
            let ty = y + scale(hwnd, 2);
            texts.push((m.pad * 2 + m.label_w, ty, fo, sys_color(COLOR_WINDOWTEXT)));
        }
        let drawn = draw_directwrite(hwnd, hdc, &rc, data, &texts);
        if !drawn {
            for (x, ty, text, color) in &texts {
                SetTextColor(hdc, *color);
                let _ = TextOutW(hdc, *x, *ty, &wide(text));
            }
        }
        SelectObject(hdc, old);
        let _ = DeleteObject(f.into());
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Draws `texts` with DirectWrite (color emoji). `false`: it is not in use
/// or failed (then it is not used again by this window); the caller draws
/// them with GDI.
fn draw_directwrite(
    hwnd: HWND,
    hdc: HDC,
    rc: &RECT,
    data: &Data,
    texts: &[(i32, i32, String, COLORREF)],
) -> bool {
    let mut renderer = data.renderer.borrow_mut();
    if renderer.backend() != Backend::DirectWrite {
        return false;
    }
    let ok = renderer.gfx().is_some_and(|g| {
        let runs: Vec<Run> = texts
            .iter()
            .map(|(x, y, text, color)| Run {
                x: *x,
                y: *y,
                text,
                color: color.0,
            })
            .collect();
        g.draw(hdc, rc, font_px(hwnd), &runs).is_ok()
    });
    if !ok {
        renderer.lose();
    }
    ok
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_PAINT => {
                let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Data;
                if data.is_null() {
                    let mut ps = PAINTSTRUCT::default();
                    BeginPaint(hwnd, &mut ps);
                    let _ = EndPaint(hwnd, &ps);
                } else {
                    paint(hwnd, &*data);
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Data;
                if !data.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(data));
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Caret rectangle of the focused window, in screen coordinates, as a
/// fallback when the application cannot report text positions.
pub fn caret_rect() -> Option<RECT> {
    unsafe {
        let mut gti = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(0, &mut gti).ok()?;
        if gti.hwndCaret.is_invalid() {
            return None;
        }
        let mut a = POINT {
            x: gti.rcCaret.left,
            y: gti.rcCaret.top,
        };
        let mut b = POINT {
            x: gti.rcCaret.right,
            y: gti.rcCaret.bottom,
        };
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(gti.hwndCaret, &mut a);
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(gti.hwndCaret, &mut b);
        Some(RECT {
            left: a.x,
            top: a.y,
            right: b.x,
            bottom: b.y,
        })
    }
}
