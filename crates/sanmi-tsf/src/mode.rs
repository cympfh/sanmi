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
/// The icons of the keyboard being closed (the IME is off): the mode letter
/// in grey with a red x badge.
pub const IDI_MODE_OFF_JA: u16 = 105;
pub const IDI_MODE_OFF_ZH: u16 = 106;
pub const IDI_MODE_OFF_EN: u16 = 107;

/// What the taskbar mode icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indicator {
    /// The plain sanmi mark (`[taskbar] mode_indicator = false`).
    Mark,
    /// The language of the last conversion.
    Mode(Mode),
    /// The IME is off (keyboard closed): the last mode's letter in grey
    /// with a red x badge. Shown whatever `mode_indicator` says, because
    /// keys do something else now.
    Off(Mode),
}

impl Indicator {
    pub fn of(open: bool, follow_mode: bool, mode: Mode) -> Indicator {
        if !open {
            Indicator::Off(mode)
        } else if follow_mode {
            Indicator::Mode(mode)
        } else {
            Indicator::Mark
        }
    }

    pub fn icon_id(self) -> Option<u16> {
        match self {
            Indicator::Mark => None,
            Indicator::Mode(m) => Some(m.icon_id()),
            Indicator::Off(m) => Some(match m {
                Mode::Japanese => IDI_MODE_OFF_JA,
                Mode::Chinese => IDI_MODE_OFF_ZH,
                Mode::English => IDI_MODE_OFF_EN,
            }),
        }
    }

    /// Tooltip and button text. `toggle_key` is the first `toggle_ime` key
    /// (the Off tooltip names it, to say how to turn the IME back on).
    pub fn label(self, toggle_key: Option<&str>) -> String {
        let head = match self {
            Indicator::Mark => "sanmi".to_string(),
            Indicator::Mode(m) => m.label().to_string(),
            Indicator::Off(_) => match toggle_key {
                Some(key) => format!("sanmi: オフ ({key})"),
                None => "sanmi: オフ".to_string(),
            },
        };
        format!("{head}\n左クリックでオン・オフ、右クリックでメニュー")
    }
}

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
    fn indicator_shows_off_whenever_the_keyboard_is_closed() {
        for follow in [true, false] {
            assert_eq!(
                Indicator::of(false, follow, Mode::Chinese),
                Indicator::Off(Mode::Chinese)
            );
        }
        assert_eq!(
            Indicator::of(true, true, Mode::Chinese),
            Indicator::Mode(Mode::Chinese)
        );
        assert_eq!(Indicator::of(true, false, Mode::Chinese), Indicator::Mark);
        assert_eq!(Indicator::Mark.icon_id(), None);
    }

    #[test]
    fn off_icons_keep_the_mode_letter() {
        let modes = [Mode::Japanese, Mode::Chinese, Mode::English];
        let mut ids = Vec::new();
        for m in modes {
            let off = Indicator::Off(m).icon_id().unwrap();
            // One resource per mode, none shared with an on icon.
            assert!(!ids.contains(&off));
            ids.push(off);
            for m2 in modes {
                assert_ne!(Indicator::Mode(m2).icon_id(), Some(off));
            }
        }
        assert_eq!(
            ids,
            [IDI_MODE_OFF_JA, IDI_MODE_OFF_ZH, IDI_MODE_OFF_EN],
            "ja, zh, en order"
        );
        // The first line does not depend on the mode; it names the toggle key.
        // The second line tells how the icon is clicked.
        const HINT: &str = "左クリックでオン・オフ、右クリックでメニュー";
        for m in modes {
            assert_eq!(
                Indicator::Off(m).label(Some("Ctrl+Space")),
                format!("sanmi: オフ (Ctrl+Space)\n{HINT}")
            );
            assert_eq!(
                Indicator::Off(m).label(None),
                format!("sanmi: オフ\n{HINT}")
            );
            assert_ne!(
                Indicator::Mode(m).label(None),
                Indicator::Off(m).label(None)
            );
        }
        assert_eq!(Indicator::Mark.label(None), format!("sanmi\n{HINT}"));
        assert_eq!(
            Indicator::Mode(Mode::Japanese).label(None),
            format!("sanmi: 日本語 (Ctrl+J)\n{HINT}")
        );
    }

    #[test]
    fn unknown_stored_values_fall_back_to_japanese() {
        assert_eq!(Mode::from_u8(200), Mode::Japanese);
        assert_eq!(Mode::default(), Mode::Japanese);
    }
}
