//! Learned segmentation: where the user wants phrase (文節) boundaries.
//!
//! When the user changes a boundary during a Japanese conversion (Shift+←/→)
//! and commits, the engine remembers the readings of the phrase they sized
//! and of its neighbours, written as a *pattern*: the committed phrases
//! joined by `|`. `こう|ほ` says "split between こう and ほ", `こうほ` says "keep
//! こうほ in one piece". A pattern lives in the learning history like a word
//! does (reading = pattern, surface = [`SEG_MARK`](crate::learn::SEG_MARK)),
//! so it is saved, merged between processes and trimmed with it.
//!
//! [`Segmentation`] turns the patterns into a verdict for each boundary of
//! the input being converted ([`Boundaries`]): wherever a pattern's reading
//! occurs, even inside a longer input, each boundary inside it is a
//! [`Verdict::Cut`] (a `|`) or a [`Verdict::Join`]. When patterns disagree
//! about a boundary the most recently learned one wins, so changing your mind
//! works. The lattice ([`Lattice::with_boundaries`](crate::convert::Lattice))
//! then keeps a word from straddling a cut, discourages a boundary inside a
//! join, and builds its phrases accordingly.

use std::collections::HashMap;

use crate::layout::Language;
use crate::learn::{History, SEG_MARK};

/// What is wanted at a boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// No boundary here.
    Join,
    /// A boundary here.
    Cut,
}

/// The verdict for each boundary of an input: index `p` is the boundary
/// before unit `p` (`0` and `len` are the ends and never have one).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Boundaries {
    verdicts: Vec<Option<Verdict>>,
}

impl Boundaries {
    pub fn get(&self, p: usize) -> Option<Verdict> {
        self.verdicts.get(p).copied().flatten()
    }

    pub fn is_empty(&self) -> bool {
        self.verdicts.iter().all(Option::is_none)
    }
}

/// The text of a pattern from committed phrase readings.
pub fn pattern_text<S: AsRef<str>>(parts: &[S]) -> String {
    let v: Vec<&str> = parts.iter().map(|p| p.as_ref()).collect();
    v.join("|")
}

/// The characters of a pattern and the offsets of its cuts. `None` if a
/// part is empty (a stray `|`).
fn parse(pattern: &str) -> Option<(Vec<char>, Vec<usize>)> {
    let mut chars = Vec::new();
    let mut cuts = Vec::new();
    for (i, part) in pattern.split('|').enumerate() {
        if part.is_empty() {
            return None;
        }
        if i > 0 {
            cuts.push(chars.len());
        }
        chars.extend(part.chars());
    }
    Some((chars, cuts))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pattern {
    chars: Vec<char>,
    /// Offsets in `chars` where a boundary is wanted (the rest, inside, are
    /// joins).
    cuts: Vec<usize>,
    /// When it was last learned.
    last: u64,
}

/// A language's learned patterns, read-only. Cheap to share.
#[derive(Debug, Clone, Default)]
pub struct Segmentation {
    /// Oldest first (ties in a fixed order), so newer patterns override.
    patterns: Vec<Pattern>,
    by_first: HashMap<char, Vec<usize>>,
}

impl Segmentation {
    pub fn build(h: &History, lang: Language) -> Segmentation {
        let mut patterns: Vec<(u64, String, Pattern)> = Vec::new();
        for (l, reading, surface, stat) in h.iter() {
            if l != lang || surface != SEG_MARK {
                continue;
            }
            let Some((chars, cuts)) = parse(reading) else {
                continue;
            };
            if chars.len() < 2 {
                continue;
            }
            patterns.push((
                stat.last,
                reading.to_string(),
                Pattern {
                    chars,
                    cuts,
                    last: stat.last,
                },
            ));
        }
        patterns.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let patterns: Vec<Pattern> = patterns.into_iter().map(|p| p.2).collect();
        let mut by_first: HashMap<char, Vec<usize>> = HashMap::new();
        for (i, p) in patterns.iter().enumerate() {
            by_first.entry(p.chars[0]).or_default().push(i);
        }
        Segmentation { patterns, by_first }
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// The verdicts for an input. `units[i]` is the kana of unit `i`, or
    /// `None` for a unit that is still a key (patterns only match kana).
    pub fn boundaries(&self, units: &[Option<char>]) -> Boundaries {
        let n = units.len();
        let mut found: Vec<(usize, usize)> = Vec::new(); // (pattern, start)
        for (a, u) in units.iter().enumerate() {
            let Some(c) = u else { continue };
            for &pi in self.by_first.get(c).map(Vec::as_slice).unwrap_or(&[]) {
                let p = &self.patterns[pi];
                if a + p.chars.len() <= n
                    && p.chars
                        .iter()
                        .enumerate()
                        .all(|(k, pc)| units[a + k] == Some(*pc))
                {
                    found.push((pi, a));
                }
            }
        }
        // Older patterns first: the newest says the last word.
        found.sort();
        let mut verdicts = vec![None; n + 1];
        for (pi, a) in found {
            let p = &self.patterns[pi];
            for q in 1..p.chars.len() {
                verdicts[a + q] = Some(if p.cuts.contains(&q) {
                    Verdict::Cut
                } else {
                    Verdict::Join
                });
            }
        }
        Boundaries { verdicts }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<Option<char>> {
        s.chars().map(Some).collect()
    }

    fn history(rows: &[(&str, u64)]) -> History {
        let mut h = History::default();
        for (p, t) in rows {
            assert!(h.add(Language::Japanese, p, SEG_MARK, 1, *t));
        }
        h
    }

    #[test]
    fn pattern_text_and_parse() {
        assert_eq!(pattern_text(&["こう", "ほ"]), "こう|ほ");
        assert_eq!(
            parse("こう|ほを"),
            Some((vec!['こ', 'う', 'ほ', 'を'], vec![2]))
        );
        assert_eq!(parse("こうほ"), Some((vec!['こ', 'う', 'ほ'], vec![])));
        assert_eq!(parse("こう||ほ"), None);
        assert_eq!(parse("|こう"), None);
    }

    #[test]
    fn verdicts_inside_a_longer_input() {
        let s = Segmentation::build(
            &history(&[("こうほ", 1), ("えん|じ", 2)]),
            Language::Japanese,
        );
        let b = s.boundaries(&units("あこうほえんじ"));
        // あ0 こ1 う2 ほ3 え4 ん5 じ6: こうほ is [1,4), えん|じ is [4,7).
        assert_eq!(b.get(1), None);
        assert_eq!(b.get(2), Some(Verdict::Join));
        assert_eq!(b.get(3), Some(Verdict::Join));
        assert_eq!(b.get(4), None);
        assert_eq!(b.get(5), Some(Verdict::Join));
        assert_eq!(b.get(6), Some(Verdict::Cut));
        assert_eq!(b.get(0), None);
        assert_eq!(b.get(7), None);
    }

    #[test]
    fn the_newest_pattern_wins_a_disagreement() {
        let old_join = history(&[("こうほ", 1), ("こう|ほ", 2)]);
        let b = Segmentation::build(&old_join, Language::Japanese).boundaries(&units("こうほ"));
        assert_eq!(b.get(2), Some(Verdict::Cut));
        let old_cut = history(&[("こう|ほ", 1), ("こうほ", 2)]);
        let b = Segmentation::build(&old_cut, Language::Japanese).boundaries(&units("こうほ"));
        assert_eq!(b.get(2), Some(Verdict::Join));
    }

    #[test]
    fn keys_do_not_match_and_other_languages_are_ignored() {
        let s = Segmentation::build(&history(&[("こうほ", 1)]), Language::Japanese);
        let mut u = units("こうほ");
        u[1] = None;
        assert!(s.boundaries(&u).is_empty());
        assert!(Segmentation::build(&history(&[("こうほ", 1)]), Language::Chinese).is_empty());
    }
}
