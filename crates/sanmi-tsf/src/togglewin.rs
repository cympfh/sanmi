//! The balloon shown by the caret when the IME is turned on or off: a small
//! framed box with one character (三 / A) that disappears after the
//! configured time, or on the next key. A top-level popup in the style of the candidate
//! window (system colors, thin border) that never takes focus and lets
//! clicks through. Display only: nothing here touches the document.

use std::sync::Mutex;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::anchor::Area;
use crate::globals::{module, wide, DllRef};
use crate::indicator::{self, Target};

const CLASS: PCWSTR = w!("sanmi.toggle");
static CLASS_USERS: Mutex<usize> = Mutex::new(0);
/// The timer that hides the balloon.
const TIMER: usize = 1;

pub struct ToggleWindow {
    hwnd: HWND,
    _dll: DllRef,
}

fn hinstance() -> HINSTANCE {
    HINSTANCE(module().0)
}

impl ToggleWindow {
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
        // WS_EX_TRANSPARENT only lets clicks through on a layered window.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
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
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        }
        *users += 1;
        Some(ToggleWindow {
            hwnd,
            _dll: DllRef::new(),
        })
    }

    /// Shows `text` at `target` and (re)starts the hide timer (`None`: no
    /// timer, it stays until [`Self::hide`]), so showing again while it is
    /// up only updates the text and the time.
    pub fn show(&self, text: &str, target: Target, hide_after: Option<u32>) {
        let ws = wide(text);
        let (w, h) = measure(self.hwnd, &ws);
        let (x, y) = indicator::place(target, w, h, work_area(target), scale(self.hwnd, 4));
        unsafe {
            let old = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut Vec<u16>;
            if old.is_null() {
                let data = Box::into_raw(Box::new(ws));
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, data as isize);
            } else {
                *old = ws;
            }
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
            // Same id: this replaces the running timer. Without a time, an
            // earlier timer must not hide this one.
            let _ = KillTimer(Some(self.hwnd), TIMER);
            if let Some(ms) = hide_after {
                SetTimer(Some(self.hwnd), TIMER, ms, None);
            }
        }
    }

    /// Hides the balloon if it is shown (cheap when it is not).
    pub fn hide(&self) {
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                let _ = KillTimer(Some(self.hwnd), TIMER);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for ToggleWindow {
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

fn to_rect(a: Area) -> RECT {
    RECT {
        left: a.left,
        top: a.top,
        right: a.right,
        bottom: a.bottom,
    }
}

/// The work area of the monitor the target is on.
fn work_area(target: Target) -> Area {
    let rect = match target {
        Target::Caret(a) | Target::Window(a) => to_rect(a),
    };
    unsafe {
        let mon = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let wa = mi.rcWork;
            return Area {
                left: wa.left,
                top: wa.top,
                right: wa.right,
                bottom: wa.bottom,
            };
        }
    }
    // No monitor information: do not move the balloon.
    Area {
        left: i32::MIN / 2,
        top: i32::MIN / 2,
        right: i32::MAX / 2,
        bottom: i32::MAX / 2,
    }
}

/// The client area of the foreground window, in screen coordinates (the
/// place of last resort when no caret is known).
pub fn foreground_client() -> Option<Area> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc).ok()?;
        let mut a = POINT {
            x: rc.left,
            y: rc.top,
        };
        let mut b = POINT {
            x: rc.right,
            y: rc.bottom,
        };
        if !ClientToScreen(hwnd, &mut a).as_bool() || !ClientToScreen(hwnd, &mut b).as_bool() {
            return None;
        }
        Some(Area {
            left: a.x,
            top: a.y,
            right: b.x,
            bottom: b.y,
        })
    }
}

fn scale(hwnd: HWND, v: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let dpi = if dpi == 0 { 96 } else { dpi as i32 };
    v * dpi / 96
}

fn font(hwnd: HWND) -> HFONT {
    unsafe {
        CreateFontW(
            -scale(hwnd, 16),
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

fn text_size(hwnd: HWND, text: &[u16]) -> SIZE {
    unsafe {
        let hdc = GetDC(Some(hwnd));
        let f = font(hwnd);
        let old = SelectObject(hdc, f.into());
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, text, &mut size);
        SelectObject(hdc, old);
        let _ = DeleteObject(f.into());
        ReleaseDC(Some(hwnd), hdc);
        size
    }
}

/// The balloon's size: the text with a little padding, at least square.
fn measure(hwnd: HWND, text: &[u16]) -> (i32, i32) {
    let size = text_size(hwnd, text);
    let w = size.cx + scale(hwnd, 16);
    let h = size.cy + scale(hwnd, 10);
    (w.max(h), h)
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
        let border = CreateSolidBrush(sys_color(COLOR_WINDOWTEXT));
        let _ = FrameRect(hdc, &rc, border);
        let _ = DeleteObject(border.into());
        let f = font(hwnd);
        let old = SelectObject(hdc, f.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, sys_color(COLOR_WINDOWTEXT));
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, text, &mut size);
        let x = (rc.right - rc.left - size.cx) / 2;
        let y = (rc.bottom - rc.top - size.cy) / 2;
        let _ = TextOutW(hdc, x, y, text);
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
            WM_TIMER if wparam.0 == TIMER => {
                let _ = KillTimer(Some(hwnd), TIMER);
                let _ = ShowWindow(hwnd, SW_HIDE);
                LRESULT(0)
            }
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
