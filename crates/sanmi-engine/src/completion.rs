//! English word completion: from the third letter of a typed word, the
//! words that start with it, most used first.
//!
//! The word list is the same frequency map as Ctrl+E (`sanmi-en.dict`): it
//! already includes the common inflected forms (went, written, programs,
//! ...). Learned completions (see [`crate::learn::Learner::learn_completion`])
//! and the spelled surfaces of sanmi-dict come first. Capitalization follows
//! what was typed ([`cased`]).

use crate::en::EnDictionary;
use crate::learn::WordIndex;
use crate::words_en::SanmiEnglish;

/// Shortest typed word that gets a list.
pub const MIN_CHARS: usize = 3;
/// Longest list offered (one page of the candidate window by default).
pub const MAX: usize = 9;

/// How the typed letters should be cased onto a dictionary word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Casing {
    /// Typed as lowercase: keep the dictionary spelling (proper nouns stay).
    AsDict,
    /// First letter uppercase, the rest not: Title case the result.
    Title,
    /// The first two letters (or more) uppercase: all caps.
    Upper,
}

impl Casing {
    /// From the typed prefix (ASCII letters).
    pub fn of(typed: &str) -> Casing {
        let mut it = typed.chars().filter(|c| c.is_ascii_alphabetic());
        let Some(a) = it.next() else {
            return Casing::AsDict;
        };
        if !a.is_ascii_uppercase() {
            return Casing::AsDict;
        }
        match it.next() {
            Some(b) if b.is_ascii_uppercase() => Casing::Upper,
            _ => Casing::Title,
        }
    }
}

/// Applies `casing` to a dictionary surface.
pub fn cased(surface: &str, casing: Casing) -> String {
    match casing {
        Casing::AsDict => surface.to_string(),
        Casing::Title => {
            let mut out = String::with_capacity(surface.len());
            let mut first = true;
            for c in surface.chars() {
                if first && c.is_ascii_alphabetic() {
                    out.extend(c.to_uppercase());
                    first = false;
                } else {
                    out.push(c);
                }
            }
            out
        }
        Casing::Upper => surface.to_ascii_uppercase(),
    }
}

/// Whether `typed` (the English view of the keys) is a word the completion
/// list may cover: ASCII letters and `'` only, at least [`MIN_CHARS`]
/// letters, no digit or other mark.
pub fn is_word_prefix(typed: &str) -> bool {
    let mut letters = 0usize;
    for c in typed.chars() {
        if c.is_ascii_alphabetic() {
            letters += 1;
        } else if c != '\'' {
            return false;
        }
    }
    letters >= MIN_CHARS
}

/// One completion: the word as the dictionary spells it, and as it is shown
/// (with the typed capitalization).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Lowercase dictionary key.
    pub key: String,
    /// The dictionary spelling (what is learned).
    pub surface: String,
    /// What the candidate window and a commit show.
    pub shown: String,
}

/// The completions of `typed` (English view): learned first, then
/// sanmi-dict spelled surfaces, then the frequency list. At most [`MAX`].
pub fn matches(
    typed: &str,
    dict: Option<&EnDictionary>,
    learned: Option<&WordIndex>,
    sanmi: Option<&SanmiEnglish>,
) -> Vec<Match> {
    if !is_word_prefix(typed) {
        return Vec::new();
    }
    let casing = Casing::of(typed);
    let prefix = typed.to_ascii_lowercase();
    let mut out: Vec<Match> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let push = |out: &mut Vec<Match>,
                seen: &mut std::collections::HashSet<String>,
                key: &str,
                surface: &str| {
        if out.len() >= MAX || !key.starts_with(&prefix) {
            return;
        }
        if !seen.insert(key.to_string()) {
            return;
        }
        let shown = cased(surface, casing);
        // What is already typed is not offered (Enter commits it).
        if shown == typed {
            return;
        }
        out.push(Match {
            key: key.to_string(),
            surface: surface.to_string(),
            shown,
        });
    };
    if let Some(idx) = learned {
        // Best first per reading; readings that start with the prefix, the
        // shortest (exact) first.
        let mut rows: Vec<(&str, &[_])> = idx.with_prefix(&prefix).collect();
        rows.sort_by_key(|(r, _)| r.len());
        for (reading, words) in rows {
            for w in words {
                push(&mut out, &mut seen, reading, &w.surface);
            }
        }
    }
    if let Some(s) = sanmi {
        for surface in s.spelled_with_prefix(&prefix) {
            let key = surface.to_lowercase();
            push(&mut out, &mut seen, &key, surface);
        }
    }
    if let Some(d) = dict {
        // Ask for enough that learned/sanmi ones already taken do not leave
        // the page short.
        let want = MAX.saturating_sub(out.len()) + seen.len().min(MAX);
        for (word, _) in d.most_frequent_with_prefix(&prefix, want.max(MAX)) {
            push(&mut out, &mut seen, &word, &word);
        }
    }
    out.truncate(MAX);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::en::EnDictionary;

    fn dict(words: &[(&str, u64)]) -> EnDictionary {
        EnDictionary::from_entries(words.iter().map(|(w, f)| (w.to_string(), *f))).unwrap()
    }

    #[test]
    fn casing_from_the_typed_prefix() {
        assert_eq!(Casing::of("pro"), Casing::AsDict);
        assert_eq!(Casing::of("Pro"), Casing::Title);
        assert_eq!(Casing::of("PROG"), Casing::Upper);
        assert_eq!(Casing::of("PRo"), Casing::Upper);
        assert_eq!(Casing::of("pRo"), Casing::AsDict);
        assert_eq!(Casing::of("PROg"), Casing::Upper);
        assert_eq!(cased("program", Casing::AsDict), "program");
        assert_eq!(cased("program", Casing::Title), "Program");
        assert_eq!(cased("program", Casing::Upper), "PROGRAM");
        // Proper nouns keep their dictionary spelling when typed lowercase.
        assert_eq!(cased("London", Casing::AsDict), "London");
        assert_eq!(cased("London", Casing::Title), "London");
        assert_eq!(cased("London", Casing::Upper), "LONDON");
    }

    #[test]
    fn a_prefix_needs_three_letters() {
        assert!(!is_word_prefix("pr"));
        assert!(is_word_prefix("pro"));
        assert!(!is_word_prefix("pro1"));
        assert!(!is_word_prefix("pro-"));
        assert!(is_word_prefix("don't"));
    }

    #[test]
    fn most_frequent_first_and_at_most_nine() {
        let d = dict(&[
            ("program", 100),
            ("progress", 90),
            ("problem", 80),
            ("promise", 70),
            ("product", 60),
            ("process", 50),
            ("project", 40),
            ("provide", 30),
            ("protect", 20),
            ("produce", 10),
            ("probe", 5),
        ]);
        let m = matches("pro", Some(&d), None, None);
        assert_eq!(m.len(), 9);
        assert_eq!(m[0].shown, "program");
        assert_eq!(m[1].shown, "progress");
        assert!(!m.iter().any(|x| x.key == "probe"));
    }

    #[test]
    fn title_and_upper_case_the_list() {
        let d = dict(&[("program", 1), ("progress", 1)]);
        assert_eq!(
            matches("Pro", Some(&d), None, None)
                .into_iter()
                .map(|m| m.shown)
                .collect::<Vec<_>>(),
            ["Program", "Progress"]
        );
        assert_eq!(
            matches("PROG", Some(&d), None, None)
                .into_iter()
                .map(|m| m.shown)
                .collect::<Vec<_>>(),
            ["PROGRAM", "PROGRESS"]
        );
    }

    #[test]
    fn the_word_as_typed_is_not_offered() {
        let d = dict(&[("program", 10), ("pro", 1)]);
        let m = matches("pro", Some(&d), None, None);
        assert!(!m.iter().any(|x| x.key == "pro"));
        assert!(m.iter().any(|x| x.key == "program"));
        // A complete word with nothing longer: no list.
        assert!(matches("program", Some(&d), None, None).is_empty());
        // Typed in another case it is offered as cased.
        assert_eq!(matches("Pro", Some(&d), None, None)[0].shown, "Program");
    }
}
