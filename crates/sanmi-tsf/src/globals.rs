use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

use windows::core::GUID;
use windows::Win32::Foundation::HMODULE;

/// CLSID of the sanmi text service.
pub const CLSID_SANMI: GUID = GUID::from_u128(0x89751e2f_34bb_47b6_a0a9_3ce45c8ebb1b);
/// GUID of the sanmi language profile (registered under Japanese).
pub const GUID_PROFILE: GUID = GUID::from_u128(0x73d3cc0c_bfe0_48b4_83f1_60f4a13d3b6e);
/// GUID of the display attribute for text being composed.
pub const GUID_ATTR_INPUT: GUID = GUID::from_u128(0x3ab559fc_08c4_4b31_9ccb_5e67b0a00962);
/// GUID of the display attribute for a selected conversion candidate.
pub const GUID_ATTR_CONVERTED: GUID = GUID::from_u128(0xafc910cc_9430_468a_a5d2_d8965cbb936f);

/// GUID of the display attribute for converted phrases that are not focused.
pub const GUID_ATTR_SEGMENT: GUID = GUID::from_u128(0x5d2e7f0a_6c1b_4f3e_9a8d_2b7c4e1f6a90);
/// GUID of the display attribute for the parenthetical preview (not committed).
pub const GUID_ATTR_HINT: GUID = GUID::from_u128(0x6b8e4c21_9d7a_4f05_8c3e_1a52b0d947e8);

/// Japanese (ja-JP).
pub const LANGID_JAPANESE: u16 = 0x0411;

pub const SERVICE_NAME: &str = "sanmi";

/// Win32 resource ID of the IME icon (must match the `.rc` compiled by build.rs).
pub const IDI_SANMI: u16 = 101;

static DLL_MODULE: AtomicIsize = AtomicIsize::new(0);
static DLL_REFS: AtomicUsize = AtomicUsize::new(0);

pub fn set_module(h: HMODULE) {
    DLL_MODULE.store(h.0 as isize, Ordering::SeqCst);
}

pub fn module() -> HMODULE {
    HMODULE(DLL_MODULE.load(Ordering::SeqCst) as *mut _)
}

pub fn dll_add_ref() {
    DLL_REFS.fetch_add(1, Ordering::SeqCst);
}

pub fn dll_release() {
    DLL_REFS.fetch_sub(1, Ordering::SeqCst);
}

pub fn dll_in_use() -> bool {
    DLL_REFS.load(Ordering::SeqCst) > 0
}

/// Counts a live COM object for `DllCanUnloadNow`.
pub struct DllRef;

impl DllRef {
    pub fn new() -> Self {
        dll_add_ref();
        DllRef
    }
}

impl Drop for DllRef {
    fn drop(&mut self) {
        dll_release();
    }
}

/// UTF-16 without a terminating NUL.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// UTF-16 with a terminating NUL.
pub fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Full path of this DLL.
pub fn module_path() -> String {
    let mut buf = vec![0u16; 1024];
    let n = unsafe {
        windows::Win32::System::LibraryLoader::GetModuleFileNameW(Some(module()), &mut buf)
    };
    String::from_utf16_lossy(&buf[..n as usize])
}
