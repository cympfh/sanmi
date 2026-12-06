//! Windows virtual keys -> engine key events.

use sanmi_engine::{Key, KeyEvent, Modifiers};

use crate::oem_us::oem_us_char;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

pub fn modifiers() -> Modifiers {
    Modifiers {
        shift: down(VK_SHIFT),
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        win: down(VK_LWIN) || down(VK_RWIN),
    }
}

/// Translates a key-down message. Returns `None` for keys the engine never
/// cares about (bare modifiers, IME keys, ...).
pub fn translate(wparam: WPARAM, lparam: LPARAM) -> Option<KeyEvent> {
    let vk = VIRTUAL_KEY(wparam.0 as u16);
    let scan = ((lparam.0 >> 16) & 0xff) as u32;
    let extended = (lparam.0 >> 24) & 1 == 1;
    let mods = modifiers();
    let key = match vk {
        VK_SPACE => Key::Space,
        VK_RETURN => Key::Enter,
        VK_BACK => Key::Backspace,
        VK_DELETE => Key::Delete,
        VK_ESCAPE => Key::Escape,
        VK_TAB => Key::Tab,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VK_LMENU => Key::LAlt,
        VK_RMENU => Key::RAlt,
        VK_MENU => {
            if extended {
                Key::RAlt
            } else {
                Key::LAlt
            }
        }
        _ if (VK_F1.0..=VK_F24.0).contains(&vk.0) => Key::F((vk.0 - VK_F1.0 + 1) as u8),
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_CONTROL | VK_LCONTROL | VK_RCONTROL | VK_LWIN
        | VK_RWIN | VK_CAPITAL | VK_PACKET => return None,
        _ => Key::Char(to_char(vk, scan, mods)?),
    };
    Some(KeyEvent::new(key, mods))
}

/// The character produced for `vk`.
///
/// While Ctrl/Alt/Win is held, `ToUnicode` is not used. With an IME active
/// it often returns a control character (Ctrl+O → U+000F) or nothing, even
/// when Ctrl is cleared in the state array, so `translate` would return
/// `None`, OnTestKeyDown would not eat the key, and the application would
/// see the chord (Notepad's Open dialog for Ctrl+O). Letter keys are mapped
/// from the virtual key instead (`VK_A`..`VK_Z`); KeySpec matching already
/// ignores ASCII case for Ctrl/Alt/Win chords.
fn to_char(vk: VIRTUAL_KEY, scan: u32, mods: Modifiers) -> Option<char> {
    if !mods.has_command() {
        if let Some(c) = to_unicode(vk, scan, mods) {
            if !c.is_control() {
                return Some(c);
            }
        }
        // ToUnicode can return nothing while an IME is active. Letters
        // already fall back to VK_A..VK_Z; punctuation keys do not, so
        // `[` / `]` never reached the engine and stayed unconverted.
        if let Some(c) = oem_us_char(vk.0, mods.shift) {
            return Some(c);
        }
    }
    letter_from_vk(vk, shift_effectively_upper(mods.shift))
}

/// Shift xor CapsLock, for alphabetic virtual keys.
fn shift_effectively_upper(shift: bool) -> bool {
    let caps = unsafe { (GetKeyState(VK_CAPITAL.0 as i32) as u16 & 1) != 0 };
    shift ^ caps
}

fn to_unicode(vk: VIRTUAL_KEY, scan: u32, mods: Modifiers) -> Option<char> {
    let mut state = [0u8; 256];
    if mods.shift {
        state[VK_SHIFT.0 as usize] = 0x80;
    }
    // CapsLock is a toggle: the low bit is the lock state, not "currently held".
    if unsafe { (GetKeyState(VK_CAPITAL.0 as i32) as u16 & 1) != 0 } {
        state[VK_CAPITAL.0 as usize] = 0x01;
    }
    let mut buf = [0u16; 8];
    // Flag 0x4: do not change the keyboard state (dead keys), Windows 10 1607+.
    let n = unsafe { ToUnicode(vk.0 as u32, scan, Some(&state), &mut buf, 0x4) };
    if n != 1 {
        return None;
    }
    char::from_u32(buf[0] as u32)
}

/// `VK_A`..`VK_Z` (and Ctrl+A..Ctrl+Z as U+0001..U+001A, if we ever see them).
fn letter_from_vk(vk: VIRTUAL_KEY, upper: bool) -> Option<char> {
    let code = vk.0;
    let lower = if (VK_A.0..=VK_Z.0).contains(&code) {
        char::from_u32(b'a' as u32 + (code - VK_A.0) as u32)?
    } else {
        return None;
    };
    Some(if upper {
        lower.to_ascii_uppercase()
    } else {
        lower
    })
}

/// Left, right or generic Shift virtual key.
pub fn is_shift_key(wparam: WPARAM) -> bool {
    matches!(
        VIRTUAL_KEY(wparam.0 as u16),
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT
    )
}

/// Key identity used in the "eaten key-down" set. Left, right and generic
/// Shift are the same key, so a key-up of VK_SHIFT still matches a key-down
/// of VK_LSHIFT or VK_RSHIFT (and the other way around).
pub fn eaten_key(wparam: WPARAM) -> usize {
    if is_shift_key(wparam) {
        VK_SHIFT.0 as usize
    } else {
        wparam.0
    }
}
