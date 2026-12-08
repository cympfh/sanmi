//! Platform-independent key events and key binding specs.
//!
//! A binding spec is a string like `"Space"`, `"Shift+Enter"`, `"RAlt"` or
//! `"Ctrl+j"`. The TSF layer translates Windows virtual keys into [`Key`]
//! and the engine matches them against the configured specs.

use std::fmt;
use std::str::FromStr;

/// A key, independent of the platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// A printable character, as produced by the OS keyboard layout
    /// (US QWERTY on the user's HHKB). Shift is already applied.
    Char(char),
    Space,
    Enter,
    Backspace,
    Delete,
    Escape,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// Left Alt (◇ left of Space on HHKB).
    LAlt,
    /// Right Alt (◇ right of Space on HHKB).
    RAlt,
    /// Function keys F1..F24.
    F(u8),
}

/// Modifier state accompanying a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub win: bool,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers {
        shift: false,
        ctrl: false,
        alt: false,
        win: false,
    };

    pub fn shift() -> Self {
        Modifiers {
            shift: true,
            ..Self::NONE
        }
    }

    /// True if any modifier other than Shift is held.
    pub fn has_command(&self) -> bool {
        self.ctrl || self.alt || self.win
    }
}

/// A key press with modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Modifiers,
}

impl KeyEvent {
    pub fn new(key: Key, mods: Modifiers) -> Self {
        KeyEvent { key, mods }
    }

    pub fn plain(key: Key) -> Self {
        KeyEvent {
            key,
            mods: Modifiers::NONE,
        }
    }

    pub fn ch(c: char) -> Self {
        KeyEvent::plain(Key::Char(c))
    }
}

/// A key binding spec parsed from the settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeySpec {
    pub key: Key,
    pub mods: Modifiers,
}

impl KeySpec {
    /// True if `ev` matches this spec.
    ///
    /// For [`Key::Char`] specs Shift is ignored, because the character
    /// already encodes it (`"A"` vs `"a"`), unless the spec is a chord
    /// with Shift written in it (`"Ctrl+Shift+E"` needs Shift held; plain
    /// `"Ctrl+E"` still matches with Shift too). For [`Key::LAlt`]/[`Key::RAlt`]
    /// the `alt` modifier is ignored, because pressing Alt sets it.
    ///
    /// With Ctrl/Alt/Win, character specs ignore ASCII case, so `"Ctrl+I"`
    /// and `"Ctrl+i"` both match Ctrl+I (with or without CapsLock).
    pub fn matches(&self, ev: &KeyEvent) -> bool {
        let same_key = match (self.key, ev.key) {
            (Key::Char(a), Key::Char(b)) if self.mods.has_command() => a.eq_ignore_ascii_case(&b),
            (a, b) => a == b,
        };
        if !same_key {
            return false;
        }
        let (mut a, mut b) = (self.mods, ev.mods);
        // A chord written with Shift and Ctrl/Alt/Win (`Ctrl+Shift+E`)
        // needs Shift held; without Shift in the spec, Shift is ignored.
        let shift_chord = self.mods.shift && self.mods.has_command();
        if matches!(self.key, Key::Char(_)) && !shift_chord {
            a.shift = false;
            b.shift = false;
        }
        if matches!(self.key, Key::LAlt | Key::RAlt) {
            a.alt = false;
            b.alt = false;
        }
        a == b
    }
}

/// Error for an unparsable key spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySpecError(pub String);

impl fmt::Display for KeySpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid key spec: {:?}", self.0)
    }
}

impl std::error::Error for KeySpecError {}

fn parse_key(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        return Some(Key::Char(c));
    }
    let lower = name.to_ascii_lowercase();
    let key = match lower.as_str() {
        "space" => Key::Space,
        "enter" | "return" => Key::Enter,
        "backspace" | "bs" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "escape" | "esc" => Key::Escape,
        "tab" => Key::Tab,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" | "prior" => Key::PageUp,
        "pagedown" | "pgdn" | "next" => Key::PageDown,
        "lalt" | "leftalt" => Key::LAlt,
        "ralt" | "rightalt" => Key::RAlt,
        "plus" => Key::Char('+'),
        _ => {
            let n = lower.strip_prefix('f')?.parse::<u8>().ok()?;
            if (1..=24).contains(&n) {
                Key::F(n)
            } else {
                return None;
            }
        }
    };
    Some(key)
}

impl FromStr for KeySpec {
    type Err = KeySpecError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || KeySpecError(s.to_string());
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let (last, mods_part) = parts.split_last().ok_or_else(err)?;
        let mut mods = Modifiers::NONE;
        for m in mods_part {
            match m.to_ascii_lowercase().as_str() {
                "shift" => mods.shift = true,
                "ctrl" | "control" => mods.ctrl = true,
                "alt" => mods.alt = true,
                "win" | "super" => mods.win = true,
                _ => return Err(err()),
            }
        }
        let key = parse_key(last).ok_or_else(err)?;
        Ok(KeySpec { key, mods })
    }
}

impl fmt::Display for KeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.mods.alt {
            f.write_str("Alt+")?;
        }
        if self.mods.win {
            f.write_str("Win+")?;
        }
        if self.mods.shift {
            f.write_str("Shift+")?;
        }
        match self.key {
            Key::Char('+') => f.write_str("Plus"),
            Key::Char(c) => write!(f, "{c}"),
            Key::F(n) => write!(f, "F{n}"),
            Key::LAlt => f.write_str("LAlt"),
            Key::RAlt => f.write_str("RAlt"),
            k => write!(f, "{k:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_char_spec_ignores_case() {
        let mut ctrl = Modifiers::NONE;
        ctrl.ctrl = true;
        for (spec, ch) in [("Ctrl+I", 'i'), ("Ctrl+O", 'o')] {
            let spec: KeySpec = spec.parse().unwrap();
            assert!(spec.matches(&KeyEvent::new(Key::Char(ch), ctrl)));
            assert!(spec.matches(&KeyEvent::new(Key::Char(ch.to_ascii_uppercase()), ctrl)));
            assert!(!spec.matches(&KeyEvent::ch(ch)));
        }
        let plain: KeySpec = "I".parse().unwrap();
        assert!(!plain.matches(&KeyEvent::ch('i')));
        let pg: KeySpec = "PageDown".parse().unwrap();
        assert_eq!(pg.key, Key::PageDown);
    }

    #[test]
    fn parse_specs() {
        let s: KeySpec = "Shift+Enter".parse().unwrap();
        assert_eq!(s.key, Key::Enter);
        assert!(s.mods.shift);
        assert_eq!("RAlt".parse::<KeySpec>().unwrap().key, Key::RAlt);
        assert_eq!("ctrl+j".parse::<KeySpec>().unwrap().key, Key::Char('j'));
        assert_eq!("F7".parse::<KeySpec>().unwrap().key, Key::F(7));
        assert_eq!("Plus".parse::<KeySpec>().unwrap().key, Key::Char('+'));
        assert!("Hyper+x".parse::<KeySpec>().is_err());
        assert!("F99".parse::<KeySpec>().is_err());
        assert!("".parse::<KeySpec>().is_err());
    }

    #[test]
    fn display_roundtrip() {
        for s in ["Shift+Enter", "Ctrl+Alt+j", "RAlt", "F12", "Space", "Plus"] {
            let spec: KeySpec = s.parse().unwrap();
            assert_eq!(spec.to_string().parse::<KeySpec>().unwrap(), spec);
        }
    }

    #[test]
    fn matching() {
        let enter: KeySpec = "Enter".parse().unwrap();
        let shift_enter: KeySpec = "Shift+Enter".parse().unwrap();
        let ev = KeyEvent::new(Key::Enter, Modifiers::shift());
        assert!(!enter.matches(&ev));
        assert!(shift_enter.matches(&ev));
        let mut ctrl = Modifiers::NONE;
        ctrl.ctrl = true;
        let mut ctrl_shift = ctrl;
        ctrl_shift.shift = true;
        let ctrl_e: KeySpec = "Ctrl+E".parse().unwrap();
        let ctrl_shift_e: KeySpec = "Ctrl+Shift+E".parse().unwrap();
        for c in ['e', 'E'] {
            assert!(ctrl_e.matches(&KeyEvent::new(Key::Char(c), ctrl)));
            assert!(ctrl_e.matches(&KeyEvent::new(Key::Char(c), ctrl_shift)));
            assert!(!ctrl_shift_e.matches(&KeyEvent::new(Key::Char(c), ctrl)));
            assert!(ctrl_shift_e.matches(&KeyEvent::new(Key::Char(c), ctrl_shift)));
        }
        let ralt: KeySpec = "RAlt".parse().unwrap();
        let mut alt = Modifiers::NONE;
        alt.alt = true;
        assert!(ralt.matches(&KeyEvent::new(Key::RAlt, alt)));
    }
}
