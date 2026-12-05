//! The sanmi icon in the taskbar (the Windows 8+ input mode indicator).
//!
//! Windows shows the first language bar item whose GUID is
//! `GUID_LBI_INPUTMODE`. Right clicking it calls `OnClick(TF_LBI_CLK_RIGHT)`
//! (`InitMenu` is not used there), so the menu is shown here with
//! `TrackPopupMenu`. Its commands only start other programs: the settings
//! screen (`sanmi-settings.exe` next to the DLL) or Notepad on the settings
//! file. No window of ours runs inside the app.

use std::path::PathBuf;

use windows::core::{implement, Interface, Ref, Result, BOOL, BSTR, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{E_INVALIDARG, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::globals::{module, module_path, wide_z, CLSID_SANMI, IDI_SANMI, SERVICE_NAME};
use crate::settings;
use crate::sta::StaCell;

const CONNECT_E_CANNOTCONNECT: HRESULT = HRESULT(0x8004_0202_u32 as i32);
const CONNECT_E_NOCONNECTION: HRESULT = HRESULT(0x8004_0200_u32 as i32);

const CMD_SETTINGS: u32 = 1;
const CMD_OPEN_CONFIG: u32 = 2;

/// Title of the settings window (to bring an open one to the front).
const SETTINGS_TITLE: &str = "sanmi 設定";

#[implement(ITfLangBarItemButton, ITfLangBarItem, ITfSource)]
pub struct LangBarButton {
    sink: StaCell<Option<ITfLangBarItemSink>>,
}

impl LangBarButton {
    pub fn create() -> ITfLangBarItemButton {
        LangBarButton {
            sink: StaCell::new(None),
        }
        .into()
    }
}

const SINK_COOKIE: u32 = 0x5a4e;

impl ITfLangBarItem_Impl for LangBarButton_Impl {
    fn GetInfo(&self, pinfo: *mut TF_LANGBARITEMINFO) -> Result<()> {
        if pinfo.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let mut desc = [0u16; 32];
        for (d, s) in desc.iter_mut().zip(SERVICE_NAME.encode_utf16()) {
            *d = s;
        }
        unsafe {
            *pinfo = TF_LANGBARITEMINFO {
                clsidService: CLSID_SANMI,
                guidItem: GUID_LBI_INPUTMODE,
                dwStyle: TF_LBI_STYLE_BTN_BUTTON | TF_LBI_STYLE_SHOWNINTRAY,
                ulSort: 0,
                szDescription: desc,
            };
        }
        Ok(())
    }

    fn GetStatus(&self) -> Result<u32> {
        Ok(0)
    }

    fn Show(&self, _fshow: BOOL) -> Result<()> {
        Ok(())
    }

    fn GetTooltipString(&self) -> Result<BSTR> {
        Ok(BSTR::from("sanmi (右クリックで設定)"))
    }
}

impl ITfLangBarItemButton_Impl for LangBarButton_Impl {
    fn OnClick(&self, click: TfLBIClick, pt: &POINT, _area: *const RECT) -> Result<()> {
        if click == TF_LBI_CLK_RIGHT {
            if let Some(cmd) = popup_menu(*pt) {
                run_command(cmd);
            }
        }
        Ok(())
    }

    /// The classic floating language bar asks for the menu here.
    fn InitMenu(&self, pmenu: Ref<ITfMenu>) -> Result<()> {
        let menu = pmenu.ok()?;
        for (id, text) in menu_items() {
            let w: Vec<u16> = text.encode_utf16().collect();
            unsafe {
                menu.AddMenuItem(
                    id,
                    0,
                    HBITMAP::default(),
                    HBITMAP::default(),
                    &w,
                    std::ptr::null_mut(),
                )?
            };
        }
        Ok(())
    }

    fn OnMenuSelect(&self, wid: u32) -> Result<()> {
        run_command(wid);
        Ok(())
    }

    fn GetIcon(&self) -> Result<HICON> {
        icon()
    }

    fn GetText(&self) -> Result<BSTR> {
        Ok(BSTR::from(SERVICE_NAME))
    }
}

impl ITfSource_Impl for LangBarButton_Impl {
    fn AdviseSink(&self, riid: *const GUID, punk: Ref<windows::core::IUnknown>) -> Result<u32> {
        if riid.is_null() || unsafe { *riid } != ITfLangBarItemSink::IID {
            return Err(CONNECT_E_CANNOTCONNECT.into());
        }
        let sink: ITfLangBarItemSink = punk.ok()?.cast()?;
        *self.sink.borrow_mut() = Some(sink);
        Ok(SINK_COOKIE)
    }

    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        if cookie != SINK_COOKIE {
            return Err(CONNECT_E_NOCONNECTION.into());
        }
        *self.sink.borrow_mut() = None;
        Ok(())
    }
}

fn menu_items() -> [(u32, &'static str); 2] {
    [
        (CMD_SETTINGS, "設定..."),
        (CMD_OPEN_CONFIG, "config.toml を開く"),
    ]
}

/// Shows the menu at `pt` and returns the chosen command.
fn popup_menu(pt: POINT) -> Option<u32> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (id, text) in menu_items() {
            let w = wide_z(text);
            let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let ver = wide_z(&format!("sanmi {}", env!("CARGO_PKG_VERSION")));
        let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(ver.as_ptr()));
        // TrackPopupMenu needs a window of this thread.
        let class = wide_z("STATIC");
        let owner = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .ok();
        if let Some(h) = owner {
            let _ = SetForegroundWindow(h);
        }
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
            pt.x,
            pt.y,
            None,
            owner.unwrap_or_default(),
            None,
        );
        let _ = DestroyMenu(menu);
        if let Some(h) = owner {
            let _ = DestroyWindow(h);
        }
        let cmd = cmd.0 as u32;
        (cmd != 0).then_some(cmd)
    }
}

fn shell_open(file: &str, params: Option<&str>) {
    let verb = wide_z("open");
    let file_w = wide_z(file);
    let params_w = params.map(wide_z);
    let r = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file_w.as_ptr()),
            params_w
                .as_ref()
                .map(|p| PCWSTR(p.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if r.0 as usize <= 32 {
        settings::debug_log(&format!("sanmi: could not start {file} ({})", r.0 as usize));
    }
}

fn run_command(cmd: u32) {
    match cmd {
        CMD_SETTINGS => open_settings(),
        CMD_OPEN_CONFIG => {
            if let Some(p) = settings::candidates().into_iter().next() {
                shell_open("notepad.exe", Some(&format!("\"{}\"", p.display())));
            }
        }
        _ => {}
    }
}

/// Starts `sanmi-settings.exe` (next to the DLL), or brings an open one to
/// the front.
fn open_settings() {
    let title = wide_z(SETTINGS_TITLE);
    if let Ok(h) = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) } {
        if h != HWND::default() {
            unsafe {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
            return;
        }
    }
    let dll = PathBuf::from(module_path());
    if let Some(exe) = dll.parent().map(|d| d.join("sanmi-settings.exe")) {
        shell_open(&exe.to_string_lossy(), None);
    }
}

/// The indicator icon. Tries `sanmi.ico` next to the DLL, then the icon
/// compiled into the DLL, then a drawn fallback. The caller frees it.
fn icon() -> Result<HICON> {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let dll = PathBuf::from(module_path());
    if let Some(ico) = dll.parent().map(|d| d.join("sanmi.ico")) {
        if ico.is_file() {
            let w = wide_z(&ico.to_string_lossy());
            if let Ok(h) = unsafe {
                LoadImageW(
                    None,
                    PCWSTR(w.as_ptr()),
                    IMAGE_ICON,
                    size,
                    size,
                    LR_LOADFROMFILE,
                )
            } {
                return Ok(HICON(h.0));
            }
        }
    }
    if let Ok(h) = unsafe {
        LoadImageW(
            Some(module().into()),
            PCWSTR(IDI_SANMI as usize as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    } {
        return Ok(HICON(h.0));
    }
    drawn_icon(size)
}

fn drawn_icon(size: i32) -> Result<HICON> {
    let n = size as usize;
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: size,
        biHeight: -size,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let info = BITMAPINFO {
        bmiHeader: header,
        ..Default::default()
    };
    unsafe {
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, n * n);
        let s = n as f32 / 16.0;
        let r = 2.5 * s;
        for y in 0..n {
            for x in 0..n {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let cx = fx.clamp(r, n as f32 - r);
                let cy = fy.clamp(r, n as f32 - r);
                if (fx - cx).powi(2) + (fy - cy).powi(2) > r * r {
                    px[y * n + x] = 0;
                    continue;
                }
                let (u, v) = (fx / s, fy / s);
                let bar = (3.5..12.5).contains(&u)
                    && [(3.5, 5.0), (7.25, 8.75), (11.0, 12.5)]
                        .iter()
                        .any(|&(a, b)| (a..b).contains(&v));
                // BGRA
                px[y * n + x] = if bar { 0xffff_ffff } else { 0xff00_6e96 };
            }
        }
        let mask = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
