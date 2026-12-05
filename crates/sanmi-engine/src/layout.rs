//! Per-language key layouts.
//!
//! Input is modeless: the same raw keystrokes are read by every language at
//! once. Each language therefore has its own [`KeyMap`] that remaps the raw
//! keys before its interpreter sees them. Japanese additionally has a kana
//! table (gogyo by default for this user, or the standard romaji table).

use std::collections::HashMap;

use crate::kana::KanaTable;

/// The three languages sanmi reads every composition as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Japanese,
    Chinese,
    English,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::Japanese, Language::Chinese, Language::English];

    /// The key used for this language in the settings file.
    pub fn config_key(self) -> &'static str {
        match self {
            Language::Japanese => "japanese",
            Language::Chinese => "chinese",
            Language::English => "english",
        }
    }
}

/// Remaps raw characters (as typed on the OS layout, US QWERTY here) to the
/// characters a language interpreter should see. Unmapped characters pass
/// through. The identity map is plain QWERTY.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyMap {
    map: HashMap<char, char>,
}

impl KeyMap {
    /// Plain QWERTY: no remapping.
    pub fn qwerty() -> Self {
        KeyMap::default()
    }

    pub fn insert(&mut self, from: char, to: char) {
        if from == to {
            self.map.remove(&from);
        } else {
            self.map.insert(from, to);
        }
    }

    pub fn get(&self, c: char) -> char {
        self.map.get(&c).copied().unwrap_or(c)
    }

    pub fn apply(&self, raw: &[char]) -> String {
        raw.iter().map(|&c| self.get(c)).collect()
    }

    pub fn is_identity(&self) -> bool {
        self.map.is_empty()
    }

    /// Entries sorted by source key, for a future settings screen.
    pub fn entries(&self) -> Vec<(char, char)> {
        let mut v: Vec<_> = self.map.iter().map(|(&a, &b)| (a, b)).collect();
        v.sort();
        v
    }
}

/// The layout of one language: a key remap plus, for Japanese, a kana table.
#[derive(Debug, Clone, Default)]
pub struct LanguageLayout {
    pub keymap: KeyMap,
    /// Only used by Japanese.
    pub table: Option<KanaTable>,
}

/// Layouts of all languages.
#[derive(Debug, Clone)]
pub struct Layouts {
    pub japanese: LanguageLayout,
    pub chinese: LanguageLayout,
    pub english: LanguageLayout,
}

impl Default for Layouts {
    /// gogyo for Japanese, plain QWERTY for Chinese and English.
    fn default() -> Self {
        Layouts {
            japanese: LanguageLayout {
                keymap: KeyMap::qwerty(),
                table: Some(KanaTable::gogyo()),
            },
            chinese: LanguageLayout::default(),
            english: LanguageLayout::default(),
        }
    }
}

impl Layouts {
    pub fn get(&self, lang: Language) -> &LanguageLayout {
        match lang {
            Language::Japanese => &self.japanese,
            Language::Chinese => &self.chinese,
            Language::English => &self.english,
        }
    }

    pub fn get_mut(&mut self, lang: Language) -> &mut LanguageLayout {
        match lang {
            Language::Japanese => &mut self.japanese,
            Language::Chinese => &mut self.chinese,
            Language::English => &mut self.english,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keymap_remaps_and_passes_through() {
        let mut m = KeyMap::qwerty();
        assert!(m.is_identity());
        m.insert('q', '\'');
        m.insert('a', 'a');
        assert_eq!(m.apply(&['q', 'a', 'z']), "'az");
        assert_eq!(m.entries(), vec![('q', '\'')]);
    }
}
