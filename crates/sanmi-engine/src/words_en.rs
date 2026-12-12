//! The English words of sanmi-dict (`sanmi-dict-en.dict`).
//!
//! Each entry is `typed keys -> surface` with a cost, like the English
//! words the user registers with Ctrl+R (`btw` -> `by the way`,
//! `nagato` -> `Nagato`), but ranked below them. They are offered after the
//! typed spelling and the user's own registered words, cheapest first, and
//! a typed word that is one of them (as keys or as a surface) is "a
//! registered English word": it is never spell-corrected and smart Space
//! reads it as English.

use std::collections::{HashMap, HashSet};

use crate::jaextra::ExtraDictionary;

#[derive(Debug, Default)]
pub struct SanmiEnglish {
    /// Lowercase keys -> (cost, surface), cheapest first.
    by_key: HashMap<String, Vec<(i16, String)>>,
    /// Lowercase surfaces and keys.
    words: HashSet<String>,
}

impl SanmiEnglish {
    pub fn from_extra(d: &ExtraDictionary) -> SanmiEnglish {
        let mut s = SanmiEnglish::default();
        for (reading, e) in d.all_entries() {
            let key = reading.to_lowercase();
            s.words.insert(key.clone());
            s.words.insert(e.surface.to_lowercase());
            s.by_key.entry(key).or_default().push((e.cost, e.surface));
        }
        for v in s.by_key.values_mut() {
            v.sort();
            v.dedup();
        }
        s
    }

    pub fn len(&self) -> usize {
        self.by_key.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    /// The surfaces registered for the typed keys (any case), cheapest first.
    pub fn surfaces(&self, typed: &str) -> Vec<&str> {
        self.by_key
            .get(&typed.to_lowercase())
            .map(|v| v.iter().map(|(_, s)| s.as_str()).collect())
            .unwrap_or_default()
    }

    /// True if `lower` (already lowercase) is a key or a surface.
    /// Surfaces spelled like their keys (only the case differs, as in
    /// `nagato` -> `Nagato`) whose keys start with `prefix` (lowercase).
    pub fn spelled_with_prefix(&self, prefix: &str) -> Vec<&str> {
        let mut out: Vec<(&str, i16, &str)> = self
            .by_key
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .flat_map(|(k, v)| {
                v.iter()
                    .filter(move |(_, s)| s.to_lowercase() == *k)
                    .map(move |(c, s)| (k.as_str(), *c, s.as_str()))
            })
            .collect();
        out.sort();
        out.into_iter().map(|(_, _, s)| s).collect()
    }

    pub fn is_registered(&self, lower: &str) -> bool {
        self.words.contains(lower)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jaextra::{ExtraBuilder, Meta};

    pub(crate) fn sample() -> ExtraDictionary {
        let mut b = ExtraBuilder::new(1, Meta::new());
        b.add("btw", 0, 0, 5000, "by the way");
        b.add("btw", 0, 0, 3000, "BTW");
        b.add("nagato", 0, 0, 5000, "Nagato");
        ExtraDictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    #[test]
    fn keys_surfaces_and_costs() {
        let e = SanmiEnglish::from_extra(&sample());
        assert_eq!(e.len(), 3);
        assert_eq!(e.surfaces("BTW"), vec!["BTW", "by the way"]);
        assert!(e.surfaces("zzz").is_empty());
        assert!(e.is_registered("nagato"));
        assert!(e.is_registered("by the way"));
        assert!(e.is_registered("btw"));
        assert!(!e.is_registered("hello"));
    }
}
