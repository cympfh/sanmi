//! US-layout characters for OEM virtual keys.
//!
//! `ToUnicode` is the usual path, but while an IME is active it sometimes
//! returns nothing, even for unshifted punctuation. Letter keys then fall
//! back to `VK_A`..`VK_Z`. OEM keys (`[`, `]`, `,`, ...) had no such
//! fallback, so they never entered the composition and were not converted.
//! The user types on a US-layout keyboard, so these assignments match that
//! layout. They are used only when `ToUnicode` does not produce a character
//! and no Ctrl/Alt/Win modifier is held.

/// `VK_OEM_1` and neighbours, as in Win32.
pub const VK_OEM_1: u16 = 0xBA;
pub const VK_OEM_PLUS: u16 = 0xBB;
pub const VK_OEM_COMMA: u16 = 0xBC;
pub const VK_OEM_MINUS: u16 = 0xBD;
pub const VK_OEM_PERIOD: u16 = 0xBE;
pub const VK_OEM_2: u16 = 0xBF;
pub const VK_OEM_3: u16 = 0xC0;
pub const VK_OEM_4: u16 = 0xDB;
pub const VK_OEM_5: u16 = 0xDC;
pub const VK_OEM_6: u16 = 0xDD;
pub const VK_OEM_7: u16 = 0xDE;

/// The character a US-layout keyboard produces for `vk`.
///
/// `shift` is the Shift key only (CapsLock does not change these).
pub fn oem_us_char(vk: u16, shift: bool) -> Option<char> {
    Some(match (vk, shift) {
        (VK_OEM_1, false) => ';',
        (VK_OEM_1, true) => ':',
        (VK_OEM_PLUS, false) => '=',
        (VK_OEM_PLUS, true) => '+',
        (VK_OEM_COMMA, false) => ',',
        (VK_OEM_COMMA, true) => '<',
        (VK_OEM_MINUS, false) => '-',
        (VK_OEM_MINUS, true) => '_',
        (VK_OEM_PERIOD, false) => '.',
        (VK_OEM_PERIOD, true) => '>',
        (VK_OEM_2, false) => '/',
        (VK_OEM_2, true) => '?',
        (VK_OEM_3, false) => '`',
        (VK_OEM_3, true) => '~',
        (VK_OEM_4, false) => '[',
        (VK_OEM_4, true) => '{',
        (VK_OEM_5, false) => '\\',
        (VK_OEM_5, true) => '|',
        (VK_OEM_6, false) => ']',
        (VK_OEM_6, true) => '}',
        (VK_OEM_7, false) => '\'',
        (VK_OEM_7, true) => '"',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_brackets_and_common_punct() {
        assert_eq!(oem_us_char(VK_OEM_4, false), Some('['));
        assert_eq!(oem_us_char(VK_OEM_4, true), Some('{'));
        assert_eq!(oem_us_char(VK_OEM_6, false), Some(']'));
        assert_eq!(oem_us_char(VK_OEM_6, true), Some('}'));
        assert_eq!(oem_us_char(VK_OEM_COMMA, false), Some(','));
        assert_eq!(oem_us_char(VK_OEM_PERIOD, false), Some('.'));
        assert_eq!(oem_us_char(VK_OEM_3, true), Some('~'));
        assert_eq!(oem_us_char(VK_OEM_5, false), Some('\\'));
        assert_eq!(oem_us_char(VK_OEM_7, false), Some('\''));
        assert_eq!(oem_us_char(0x41, false), None);
    }
}
