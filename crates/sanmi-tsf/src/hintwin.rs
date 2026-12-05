//! Floating hint windows: one line of text above or below the composition
//! (the Chinese first candidate above, the Japanese one below). Top-level
//! popups that never take focus; system colors so they stay readable in
//! light and dark themes. Display only: nothing here touches the document.

use std::sync::Mutex;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::globals::{module, wide, DllRef};

const CLASS: PCWSTR = w!("sanmi.hint");
static CLASS_USERS: Mutex<usize> = Mutex::new(0);

pub struct HintWindow {
    hwnd: HWND,
    _dll: DllRef,
}

fn hinstance() -> HINSTANCE {
    HINSTANCE(module().0)
}

impl HintWindow {
    pub fn new() -> Option<Self> {
        let mut users = CLASS_USERS.lock().ok()?;
        if *users == 0 {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_IME,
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
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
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
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 245, LWA_ALPHA);
        }
        *users += 1;
        Some(HintWindow {
            hwnd,
            _dll: DllRef::new(),
        })
    }

    /// Shows `text` above (`above = true`) or below `anchor` (screen
    /// coordinates of the composition).
    pub fn show(&self, text: &str, anchor: RECT, above: bool) {
        if text.is_empty() {
            self.hide();
            return;
        }
        let ws = wide(text);
        let (w, h) = measure(self.hwnd, &ws);
        unsafe {
            let old = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut Vec<u16>;
            if old.is_null() {
                let data = Box::into_raw(Box::new(ws));
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, data as isize);
            } else {
                *old = ws;
            }
            let (x, y) = place(anchor, w, h, above);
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

impl Drop for HintWindow {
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

/// Above: the window's bottom sits just over the anchor. Below: its top
/// just under the anchor. Kept inside the monitor's work area.
fn place(anchor: RECT, w: i32, h: i32, above: bool) -> (i32, i32) {
    let mut x = anchor.left;
    let mut y = if above {
        anchor.top - h - 2
    } else {
        anchor.bottom + 2
    };
    unsafe {
        let mon = MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let wa = mi.rcWork;
            if x + w > wa.right {
                x = wa.right - w;
            }
            x = x.max(wa.left);
            y = y.clamp(wa.top, (wa.bottom - h).max(wa.top));
        }
    }
    (x, y)
}

fn scale(hwnd: HWND, v: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let dpi = if dpi == 0 { 96 } else { dpi as i32 };
    v * dpi / 96
}

fn font(hwnd: HWND) -> HFONT {
    unsafe {
        CreateFontW(
            -scale(hwnd, 15),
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

fn measure(hwnd: HWND, text: &[u16]) -> (i32, i32) {
    unsafe {
        let hdc = GetDC(Some(hwnd));
        let f = font(hwnd);
        let old = SelectObject(hdc, f.into());
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, text, &mut size);
        SelectObject(hdc, old);
        let _ = DeleteObject(f.into());
        ReleaseDC(Some(hwnd), hdc);
        let pad = scale(hwnd, 6);
        (size.cx + pad * 2, size.cy + scale(hwnd, 4))
    }
}

fn sys_color(i: SYS_COLOR_INDEX) -> COLORREF {
    COLORREF(unsafe { GetSysColor(i) })
}

fn paint(hwnd: HWND, text: &[u16]) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let bg = CreateSolidBrush(sys_color(COLOR_WINDOW));
        FillRect(hdc, &rc, bg);
        let _ = DeleteObject(bg.into());
        let border = CreateSolidBrush(sys_color(COLOR_HIGHLIGHT));
        let _ = FrameRect(hdc, &rc, border);
        let _ = DeleteObject(border.into());
        let f = font(hwnd);
        let old = SelectObject(hdc, f.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, sys_color(COLOR_WINDOWTEXT));
        let _ = TextOutW(hdc, scale(hwnd, 6), scale(hwnd, 2), text);
        SelectObject(hdc, old);
        let _ = DeleteObject(f.into());
        let _ = EndPaint(hwnd, &ps);
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_PAINT => {
                let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Vec<u16>;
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
                let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Vec<u16>;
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
