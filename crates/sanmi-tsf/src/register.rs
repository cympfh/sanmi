//! COM and TSF registration (`regsvr32`).
//!
//! TSF only loads text services whose profile is registered under
//! `HKLM\SOFTWARE\Microsoft\CTF\TIP`, so registration needs administrator
//! rights once. Enabling the IME for a user (adding it to the input method
//! list) is per user and done by the install script without elevation.

use windows::core::{Result, GUID, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
use windows::Win32::UI::TextServices::*;

use crate::globals::*;

/// Categories the text service registers in.
const CATEGORIES: [GUID; 5] = [
    GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
    GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
];

fn clsid_key() -> String {
    format!("SOFTWARE\\Classes\\CLSID\\{{{:?}}}", CLSID_SANMI)
}

fn check(e: WIN32_ERROR) -> Result<()> {
    if e == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(e.to_hresult().into())
    }
}

fn set_string(key: HKEY, name: Option<&str>, value: &str) -> Result<()> {
    let name_w = name.map(wide_z);
    let name_p = name_w
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());
    let data = wide_z(value);
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
    check(unsafe { RegSetValueExW(key, name_p, None, REG_SZ, Some(bytes)) })
}

fn create_key(root: HKEY, path: &str) -> Result<HKEY> {
    let path_w = wide_z(path);
    let mut key = HKEY::default();
    check(unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(path_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        )
    })?;
    Ok(key)
}

fn register_com() -> Result<()> {
    let key = create_key(HKEY_LOCAL_MACHINE, &clsid_key())?;
    let r = set_string(key, None, SERVICE_NAME);
    unsafe {
        let _ = RegCloseKey(key);
    }
    r?;
    let key = create_key(
        HKEY_LOCAL_MACHINE,
        &format!("{}\\InprocServer32", clsid_key()),
    )?;
    let r = set_string(key, None, &module_path())
        .and_then(|_| set_string(key, Some("ThreadingModel"), "Apartment"));
    unsafe {
        let _ = RegCloseKey(key);
    }
    r
}

fn unregister_com() -> Result<()> {
    let path = wide_z(&clsid_key());
    let e = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(path.as_ptr())) };
    if e == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    check(e)
}

struct ComInit {
    /// True if this call succeeded (S_OK or S_FALSE) and must be balanced.
    initialized: bool,
}

impl ComInit {
    fn new() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        ComInit {
            initialized: hr.is_ok(),
        }
    }
}

impl Drop for ComInit {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}

fn register_tsf() -> Result<()> {
    let _com = ComInit::new();
    unsafe {
        let profiles: ITfInputProcessorProfileMgr =
            CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        let desc = wide(SERVICE_NAME);
        let icon = wide(&module_path());
        // Drop a previous registration so a reinstall can pick up a new icon.
        let _ = profiles.UnregisterProfile(&CLSID_SANMI, LANGID_JAPANESE, &GUID_PROFILE, 0);
        profiles.RegisterProfile(
            &CLSID_SANMI,
            LANGID_JAPANESE,
            &GUID_PROFILE,
            &desc,
            &icon,
            0,
            HKL::default(),
            0,
            false,
            0,
        )?;
        let categories: ITfCategoryMgr =
            CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
        for cat in CATEGORIES {
            categories.RegisterCategory(&CLSID_SANMI, &cat, &CLSID_SANMI)?;
        }
    }
    Ok(())
}

fn unregister_tsf() -> Result<()> {
    let _com = ComInit::new();
    unsafe {
        let categories: ITfCategoryMgr =
            CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
        for cat in CATEGORIES {
            let _ = categories.UnregisterCategory(&CLSID_SANMI, &cat, &CLSID_SANMI);
        }
        let profiles: ITfInputProcessorProfileMgr =
            CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        let _ = profiles.UnregisterProfile(&CLSID_SANMI, LANGID_JAPANESE, &GUID_PROFILE, 0);
    }
    Ok(())
}

pub fn register() -> Result<()> {
    register_com()?;
    register_tsf()
}

pub fn unregister() -> Result<()> {
    let tsf = unregister_tsf();
    let com = unregister_com();
    // Remove the TSF key directly as well; profile APIs answer per user.
    let tip = wide_z(&format!(
        "SOFTWARE\\Microsoft\\CTF\\TIP\\{{{:?}}}",
        CLSID_SANMI
    ));
    unsafe {
        let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(tip.as_ptr()));
    }
    tsf.and(com)
}
