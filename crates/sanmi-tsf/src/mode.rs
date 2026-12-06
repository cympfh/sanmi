//! The mode shown by the taskbar indicator.
//!
//! sanmi has no input modes: letters are always typed as they are, and
//! Ctrl+J / Ctrl+K / Ctrl+E convert them on demand. So the indicator shows
//! the language of the *last conversion* (あ / 中 / A), and あ until
//! something is converted. It is a hint about what the user did last, not
//! a state that changes what keys do.
//!
//! Platform neutral so the model is tested on Linux.

use sanmi_engine::{Engine, Language};

/// Win32 resource ids of the mode icons (must match `build.rs`).
pub const IDI_MODE_JA: u16 = 102;
pub const IDI_MODE_ZH: u16 = 103;
pub const IDI_MODE_EN: u16 = 104;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Japanese,
    Chinese,
    English,
}

impl Mode {
    pub fn of_language(lang: Language) -> Mode {
        match lang {
            Language::Japanese => Mode::Japanese,
            Language::Chinese => Mode::Chinese,
            Language::English => Mode::English,
        }
    }

    pub fn language(self) -> Language {
        match self {
            Mode::Japanese => Language::Japanese,
            Mode::Chinese => Language::Chinese,
            Mode::English => Language::English,
        }
    }

    /// The mode after `engine` handled a key: the language of the
    /// conversion in progress (or English when Space just committed the
    /// keys as English), or `None` if the key used no language (the mode
    /// stays as it was).
    pub fn of_engine(engine: &Engine) -> Option<Mode> {
        engine.language_used().map(Mode::of_language)
    }

    pub fn icon_id(self) -> u16 {
        match self {
            Mode::Japanese => IDI_MODE_JA,
            Mode::Chinese => IDI_MODE_ZH,
            Mode::English => IDI_MODE_EN,
        }
    }

    /// The glyph on the icon.
    pub fn glyph(self) -> &'static str {
        match self {
            Mode::Japanese => "あ",
            Mode::Chinese => "中",
            Mode::English => "A",
        }
    }

    /// Tooltip and button text.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Japanese => "sanmi: 日本語 (Ctrl+J)",
            Mode::Chinese => "sanmi: 中国語 (Ctrl+K)",
            Mode::English => "sanmi: 英語 (Ctrl+E)",
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Mode::Japanese => 0,
            Mode::Chinese => 1,
            Mode::English => 2,
        }
    }

    pub fn from_u8(v: u8) -> Mode {
        match v {
            1 => Mode::Chinese,
            2 => Mode::English,
            _ => Mode::Japanese,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_map_to_their_modes() {
        assert_eq!(Mode::of_language(Language::Japanese), Mode::Japanese);
        assert_eq!(Mode::of_language(Language::Chinese), Mode::Chinese);
        assert_eq!(Mode::of_language(Language::English), Mode::English);
        for m in [Mode::Japanese, Mode::Chinese, Mode::English] {
            assert_eq!(Mode::of_language(m.language()), m);
        }
    }

    #[test]
    fn icons_and_glyphs_are_distinct() {
        let all = [Mode::Japanese, Mode::Chinese, Mode::English];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.icon_id(), b.icon_id());
                assert_ne!(a.glyph(), b.glyph());
                assert_ne!(a.label(), b.label());
            }
            // 101 is the sanmi mark (icon index 0 of the DLL).
            assert!(a.icon_id() > 101);
            assert_eq!(Mode::from_u8(a.to_u8()), *a);
        }
    }

    #[test]
    fn unknown_stored_values_fall_back_to_japanese() {
        assert_eq!(Mode::from_u8(200), Mode::Japanese);
        assert_eq!(Mode::default(), Mode::Japanese);
    }
}
