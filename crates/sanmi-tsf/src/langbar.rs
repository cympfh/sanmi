//! The mode icon of the taskbar indicator (the Windows 8+ input indicator).
//!
//! The indicator in the system tray has two icons by design: the IME's
//! branding icon (the profile icon registered with the text service: the
//! sanmi mark) and, on its left, the *mode icon*, which the IME supplies
//! through the language bar item whose GUID is `GUID_LBI_INPUTMODE`
//! (Microsoft's IME requirements; only the first such item is shown). Both
//! used to be the sanmi mark, which looked like a duplicated icon. The mode
//! icon now shows the language of the last conversion (あ / 中 / A, see
//! [`crate::mode`]).
//!
//! A left click toggles the IME on and off (the same as the
//! `[keys] toggle_ime` key). Right clicking calls
//! `OnClick(TF_LBI_CLK_RIGHT)` (`InitMenu` is not used there), so the menu
//! is shown here with `TrackPopupMenu`. The classic floating language bar
//! still uses `InitMenu` / `OnMenuSelect`. The menu can toggle the IME,
//! pick the last-conversion mode (あ / 中 / A), or start other programs:
//! the settings screen (`sanmi-settings.exe` next to the DLL) or Notepad
//! on the settings file. No window of ours runs inside the app.
//!
//! With `[taskbar] mode_indicator = false` the mode icon stays the sanmi mark.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};

use windows::core::{
    implement, ComObject, Interface, Ref, Result, BOOL, BSTR, GUID, HRESULT, PCWSTR,
};
use windows::Win32::Foundation::{E_INVALIDARG, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::System::Registry::{
    RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::globals::{module, module_path, wide_z, CLSID_SANMI, IDI_SANMI, SERVICE_NAME};
use crate::mode::{Indicator, Mode};
use crate::settings;
use crate::sta::StaCell;
use crate::tray_menu::{self, MenuCommand, MenuEntry};

const CONNECT_E_CANNOTCONNECT: HRESULT = HRESULT(0x8004_0202_u32 as i32);
const CONNECT_E_NOCONNECTION: HRESULT = HRESULT(0x8004_0200_u32 as i32);

/// Title of the settings window (to bring an open one to the front).
const SETTINGS_TITLE: &str = "sanmi 設定";

#[implement(ITfLangBarItemButton, ITfLangBarItem, ITfSource)]
pub struct LangBarButton {
    sink: StaCell<Option<ITfLangBarItemSink>>,
    /// Show the conversion language (`[taskbar] mode_indicator`).
    follow_mode: StaCell<bool>,
    /// The keyboard is open (the IME is on). False: the "off" icon.
    open: StaCell<bool>,
    /// The first `toggle_ime` key, named by the tooltip while off.
    toggle_key: StaCell<Option<String>>,
    /// Turns the IME on or off (the text service's `toggle_ime`).
    on_toggle: StaCell<Option<Arc<dyn Fn()>>>,
    /// The mode icon this button last told the shell about.
    shown: StaCell<Indicator>,
}

impl LangBarButton {
    pub fn create(follow_mode: bool) -> ComObject<LangBarButton> {
        let button = LangBarButton {
            sink: StaCell::new(None),
            follow_mode: StaCell::new(follow_mode),
            open: StaCell::new(true),
            toggle_key: StaCell::new(None),
            on_toggle: StaCell::new(None),
            shown: StaCell::new(Indicator::Mark),
        };
        *button.shown.borrow_mut() = button.current();
        ComObject::new(button)
    }

    /// Follows the setting; tells the shell if the icon changes.
    pub fn set_follow_mode(&self, follow: bool) {
        if *self.follow_mode.borrow() != follow {
            *self.follow_mode.borrow_mut() = follow;
            self.notify();
        }
    }

    /// Records `mode` as the last conversion language (shared by every app
    /// thread of this process, and remembered for apps started later) and
    /// refreshes the icon if it changed.
    pub fn note_mode(&self, mode: Mode) {
        set_shared_mode(mode);
        self.notify();
    }

    /// The keyboard was opened or closed (the IME turned on or off):
    /// shows or hides the "off" icon.
    pub fn set_open(&self, open: bool) {
        if *self.open.borrow() != open {
            *self.open.borrow_mut() = open;
            self.notify();
        }
    }

    /// The action for a left click (and the menu's on/off item). Cleared
    /// on deactivation so the text service is not kept alive by the button.
    pub fn set_on_toggle(&self, f: Option<Arc<dyn Fn()>>) {
        *self.on_toggle.borrow_mut() = f;
    }

    /// Follows the setting (`[keys] toggle_ime`); the tooltip names it.
    pub fn set_toggle_key(&self, key: Option<String>) {
        if *self.toggle_key.borrow() != key {
            *self.toggle_key.borrow_mut() = key;
            if !*self.open.borrow() {
                self.notify_tooltip();
            }
        }
    }

    fn notify_tooltip(&self) {
        let sink = self.sink.borrow().clone();
        if let Some(sink) = sink {
            let _ = unsafe { sink.OnUpdate(TF_LBI_TOOLTIP | TF_LBI_TEXT) };
        }
    }

    fn current(&self) -> Indicator {
        Indicator::of(
            *self.open.borrow(),
            *self.follow_mode.borrow(),
            shared_mode(),
        )
    }

    fn tooltip(&self) -> String {
        self.current().label(self.toggle_key.borrow().as_deref())
    }

    fn notify(&self) {
        let now = self.current();
        if *self.shown.borrow() == now {
            return;
        }
        *self.shown.borrow_mut() = now;
        let sink = self.sink.borrow().clone();
        if let Some(sink) = sink {
            let _ = unsafe { sink.OnUpdate(TF_LBI_ICON | TF_LBI_TOOLTIP | TF_LBI_TEXT) };
        }
    }

    fn menu_entries(&self) -> Vec<MenuEntry> {
        tray_menu::entries(
            *self.open.borrow(),
            shared_mode(),
            self.toggle_key.borrow().as_deref(),
            env!("SANMI_VERSION"),
        )
    }

    fn toggle(&self) {
        let f = self.on_toggle.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }

    fn run_command(&self, cmd: u32) {
        match tray_menu::command(cmd) {
            Some(MenuCommand::Toggle) => self.toggle(),
            Some(MenuCommand::SetMode(mode)) => self.note_mode(mode),
            Some(MenuCommand::Settings) => open_settings(),
            Some(MenuCommand::OpenConfig) => {
                if let Some(path) = settings::candidates().into_iter().next() {
                    shell_open("notepad.exe", Some(&format!("\"{}\"", path.display())));
                }
            }
            None => {}
        }
    }
}

/// The last conversion language of this process. New processes start from
/// what the previous one left in the registry, so a new app opens with the
/// mode last used (an app's own conversions then change it for that app).
static SHARED_MODE: AtomicU8 = AtomicU8::new(u8::MAX);

const MODE_KEY: &str = "Software\\sanmi";
const MODE_VALUE: &str = "Mode";

/// The language converted in last by any app thread of this process (or
/// the previous session): smart conversion (Space) leans towards it.
pub fn last_mode() -> Mode {
    shared_mode()
}

/// Records `mode` as the last conversion language, with or without a
/// taskbar button.
pub fn remember_mode(mode: Mode) {
    set_shared_mode(mode);
}

fn shared_mode() -> Mode {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        SHARED_MODE.store(read_stored_mode().to_u8(), Ordering::Relaxed);
    });
    Mode::from_u8(SHARED_MODE.load(Ordering::Relaxed))
}

fn set_shared_mode(mode: Mode) {
    if shared_mode() == mode {
        return;
    }
    SHARED_MODE.store(mode.to_u8(), Ordering::Relaxed);
    write_stored_mode(mode);
}

fn read_stored_mode() -> Mode {
    let key = wide_z(MODE_KEY);
    let name = wide_z(MODE_VALUE);
    let mut v = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut len),
        )
    };
    if r.0 == 0 {
        Mode::from_u8(v.min(255) as u8)
    } else {
        Mode::default()
    }
}

fn write_stored_mode(mode: Mode) {
    let key = wide_z(MODE_KEY);
    let name = wide_z(MODE_VALUE);
    let v = mode.to_u8() as u32;
    let _ = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_DWORD.0,
            Some(&v as *const u32 as *const _),
            std::mem::size_of::<u32>() as u32,
        )
    };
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
        Ok(BSTR::from(self.tooltip()))
    }
}

impl ITfLangBarItemButton_Impl for LangBarButton_Impl {
    fn OnClick(&self, click: TfLBIClick, pt: &POINT, _area: *const RECT) -> Result<()> {
        if click == TF_LBI_CLK_RIGHT {
            if let Some(cmd) = popup_menu(*pt, &self.menu_entries()) {
                self.run_command(cmd);
            }
        } else if click == TF_LBI_CLK_LEFT {
            self.toggle();
        }
        Ok(())
    }

    /// The classic floating language bar asks for the menu here.
    fn InitMenu(&self, pmenu: Ref<ITfMenu>) -> Result<()> {
        let menu = pmenu.ok()?;
        for entry in self.menu_entries() {
            let (id, flags, text) = match &entry {
                MenuEntry::Separator => (0, TF_LBMENUF_SEPARATOR, String::new()),
                MenuEntry::Command { id, label, .. } => (*id, tf_menu_flags(&entry), label.clone()),
            };
            let w: Vec<u16> = text.encode_utf16().collect();
            unsafe {
                menu.AddMenuItem(
                    id,
                    flags,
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
        self.run_command(wid);
        Ok(())
    }

    fn GetIcon(&self) -> Result<HICON> {
        match self.current().icon_id() {
            Some(id) => mode_icon(id).or_else(|_| icon()),
            None => icon(),
        }
    }

    fn GetText(&self) -> Result<BSTR> {
        Ok(BSTR::from(self.tooltip()))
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

fn tf_menu_flags(entry: &MenuEntry) -> u32 {
    match entry {
        MenuEntry::Separator => TF_LBMENUF_SEPARATOR,
        MenuEntry::Command {
            grayed, checked, ..
        } => {
            let mut flags = 0u32;
            if *checked {
                flags |= TF_LBMENUF_RADIOCHECKED;
            }
            if *grayed {
                flags |= TF_LBMENUF_GRAYED;
            }
            flags
        }
    }
}

fn popup_flags(entry: &MenuEntry) -> MENU_ITEM_FLAGS {
    match entry {
        MenuEntry::Separator => MF_SEPARATOR,
        MenuEntry::Command {
            grayed, checked, ..
        } => {
            let mut flags = MF_STRING;
            if *checked {
                flags |= MF_CHECKED;
            }
            if *grayed {
                flags |= MF_GRAYED;
            }
            flags
        }
    }
}

/// Shows the menu at `pt` and returns the chosen command.
fn popup_menu(pt: POINT, entries: &[MenuEntry]) -> Option<u32> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        // Keep wide strings alive until TrackPopupMenu returns.
        let mut texts: Vec<Vec<u16>> = Vec::new();
        for entry in entries {
            match entry {
                MenuEntry::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
                MenuEntry::Command { id, label, .. } => {
                    texts.push(wide_z(label));
                    let w = texts.last().unwrap();
                    let _ = AppendMenuW(menu, popup_flags(entry), *id as usize, PCWSTR(w.as_ptr()));
                }
            }
        }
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

/// The mode icon (あ / 中 / A) from the DLL's resources. The caller frees it.
fn mode_icon(id: u16) -> Result<HICON> {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let h = unsafe {
        LoadImageW(
            Some(module().into()),
            PCWSTR(id as usize as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    }?;
    Ok(HICON(h.0))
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
