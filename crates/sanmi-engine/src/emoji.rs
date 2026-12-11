//! Emoji: the data and the lookups behind `[emoji]`.
//!
//! Two ways in, both reading `data/emoji.tsv` (compiled in; see
//! `tools/build_emoji.sh` for where it comes from):
//!
//! - **By Japanese reading**: a conversion phrase read はーと is offered ❤️ 💕
//!   💖 ... ([`EmojiData::for_reading`]), mixed into the ordinary candidates
//!   by the engine.
//! - **By GitHub name**: `:hea` lists the emoji whose `:name:` starts with
//!   `hea` ([`EmojiData::by_prefix`]); `:heart:` is exactly one
//!   ([`EmojiData::exact`]). [`tail_of`] finds the `:name` at the end of the
//!   typed keys.
//!
//! The skin tone variants are not in the data.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The bundled data: `emoji<TAB>readings<TAB>names` per line, `#` comments.
const DATA: &str = include_str!("../data/emoji.tsv");

/// How many emoji one reading offers at most.
pub const READING_MAX: usize = 12;
/// How many emoji a `:name` lists at most.
pub const SHORTCODE_MAX: usize = 45;
/// A reading shorter than this (in characters) offers no emoji: the
/// particles and one-kana nouns (は, に, て, め ...) would carry emoji all
/// the time.
pub const READING_MIN_CHARS: usize = 2;
/// A `:name` lists emoji from this many name characters on (`:D`, `:P` and
/// the like stay ordinary text).
pub const SHORTCODE_MIN_CHARS: usize = 2;

/// One emoji and what finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    emoji: String,
    names: Vec<String>,
}

/// The emoji data with its two indexes.
#[derive(Debug, Clone, Default)]
pub struct EmojiData {
    entries: Vec<Entry>,
    /// Reading -> entries, in the data's order (best first).
    by_reading: HashMap<String, Vec<usize>>,
    /// (name, entry), shortest name first, then alphabetical.
    names: Vec<(String, usize)>,
}

/// One `:name:` match: the name (without colons) and the emoji.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameMatch<'a> {
    pub name: &'a str,
    pub emoji: &'a str,
}

/// The bundled data, parsed once.
pub fn data() -> &'static EmojiData {
    static DATA_ONCE: OnceLock<EmojiData> = OnceLock::new();
    DATA_ONCE.get_or_init(|| EmojiData::parse(DATA))
}

impl EmojiData {
    /// Parses `emoji<TAB>readings<TAB>names` lines (`#` starts a comment).
    pub fn parse(text: &str) -> EmojiData {
        let mut d = EmojiData::default();
        for line in text.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut f = line.split('\t');
            let (Some(emoji), readings, names) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            let i = d.entries.len();
            let names: Vec<String> = names
                .unwrap_or("")
                .split_whitespace()
                .map(str::to_string)
                .collect();
            for r in readings.unwrap_or("").split_whitespace() {
                d.by_reading.entry(r.to_string()).or_default().push(i);
            }
            for n in &names {
                d.names.push((n.clone(), i));
            }
            d.entries.push(Entry {
                emoji: emoji.to_string(),
                names,
            });
        }
        d.names
            .sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
        d
    }

    /// The emoji read `reading` (hiragana), best first, at most
    /// [`READING_MAX`]. Nothing for a reading shorter than
    /// [`READING_MIN_CHARS`].
    pub fn for_reading(&self, reading: &str) -> Vec<&str> {
        if reading.chars().count() < READING_MIN_CHARS {
            return Vec::new();
        }
        self.by_reading
            .get(reading)
            .map(|v| {
                v.iter()
                    .take(READING_MAX)
                    .map(|&i| self.entries[i].emoji.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether `surface` is one of the emoji [`for_reading`](Self::for_reading)
    /// offers for `reading`.
    pub fn offers(&self, reading: &str, surface: &str) -> bool {
        self.for_reading(reading).contains(&surface)
    }

    /// The emoji whose name starts with `prefix` (lowercase), shortest names
    /// first, at most [`SHORTCODE_MAX`].
    pub fn by_prefix(&self, prefix: &str) -> Vec<NameMatch<'_>> {
        if prefix.is_empty() {
            return Vec::new();
        }
        self.names
            .iter()
            .filter(|(n, _)| n.starts_with(prefix))
            .take(SHORTCODE_MAX)
            .map(|(n, i)| NameMatch {
                name: n,
                emoji: &self.entries[*i].emoji,
            })
            .collect()
    }

    /// The emoji named exactly `name` (lowercase).
    pub fn exact(&self, name: &str) -> Option<&str> {
        self.names
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, i)| self.entries[*i].emoji.as_str())
    }
}

/// Characters a `:name:` is made of.
pub fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')
}

/// The `:name` at the end of the typed keys: the position of its colon and
/// the name typed so far (lowercased, possibly empty).
///
/// The colon counts unless it follows a digit or another colon, so
/// `10:30` and `a::b` are not emoji. A letter before it is fine
/// (`arigatou:heart:`).
pub fn tail_of(raw: &[char]) -> Option<(usize, String)> {
    let mut i = raw.len();
    while i > 0 && is_name_char(raw[i - 1]) {
        i -= 1;
    }
    let colon = i.checked_sub(1)?;
    if raw[colon] != ':' {
        return None;
    }
    if colon > 0 && (raw[colon - 1].is_ascii_digit() || raw[colon - 1] == ':') {
        return None;
    }
    let name: String = raw[i..].iter().map(|c| c.to_ascii_lowercase()).collect();
    Some((colon, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn the_bundled_data_has_both_indexes() {
        let d = data();
        // Readings (Mozc) and names (gemoji) of one emoji.
        assert!(d.for_reading("はーと").contains(&"❤️"));
        assert_eq!(d.exact("heart"), Some("❤️"));
        assert_eq!(d.exact("+1"), Some("👍"));
        assert_eq!(d.exact("100"), Some("💯"));
        // The two lists are about the same set: nearly 1900 emoji.
        assert!(d.entries.len() > 1800, "{}", d.entries.len());
    }

    #[test]
    fn heart_reading_offers_hearts_best_first() {
        let v = data().for_reading("はーと");
        assert_eq!(v.len(), READING_MAX);
        // The plain ones first: ❤️ 💕 💖 are among them.
        for e in ["❤️", "💕", "💖"] {
            assert!(v.contains(&e), "{e} in {v:?}");
        }
        // No sequence of several emoji (couples, ❤️‍🔥) ahead of the plain ones.
        assert!(v.iter().all(|e| !e.contains('\u{200d}')), "{v:?}");
    }

    #[test]
    fn short_and_unknown_readings_offer_nothing() {
        let d = data();
        assert!(d.for_reading("ひ").is_empty()); // 🔥 is one kana: too short
        assert!(d.for_reading("").is_empty());
        assert!(d.for_reading("ほげほげ").is_empty());
        assert!(d.for_reading("heart").is_empty());
        assert!(d.for_reading("ハート").is_empty());
    }

    #[test]
    fn no_skin_tone_variants() {
        for e in &data().entries {
            assert!(
                e.emoji
                    .chars()
                    .all(|c| !('\u{1F3FB}'..='\u{1F3FF}').contains(&c)),
                "{}",
                e.emoji
            );
        }
    }

    #[test]
    fn prefix_lists_shortest_names_first_and_exact_comes_first() {
        let d = data();
        let v = d.by_prefix("heart");
        assert_eq!(v[0].name, "heart");
        assert_eq!(v[0].emoji, "❤️");
        assert!(v.iter().all(|m| m.name.starts_with("heart")));
        assert!(v.iter().any(|m| m.name == "heartbeat"));
        let lens: Vec<usize> = v.iter().map(|m| m.name.len()).collect();
        assert!(lens.windows(2).all(|w| w[0] <= w[1]), "{lens:?}");
        assert!(d.by_prefix("zzzz").is_empty());
        assert!(d.by_prefix("").is_empty());
        assert!(d.by_prefix("s").len() <= SHORTCODE_MAX);
    }

    #[test]
    fn names_are_lowercase_name_characters() {
        for (n, _) in &data().names {
            assert!(n.chars().all(is_name_char), "{n}");
            assert_eq!(n, &n.to_lowercase());
        }
    }

    #[test]
    fn offers_checks_the_reading() {
        let d = data();
        assert!(d.offers("はーと", "💕"));
        assert!(!d.offers("はーと", "🐱"));
        assert!(d.offers("ねこ", "🐱"));
    }

    #[test]
    fn parse_reads_a_small_table() {
        let d = EmojiData::parse("# c\n😀\tえがお にこにこ\tgrinning smile\n🐱\tねこ\t\n");
        assert_eq!(d.for_reading("えがお"), vec!["😀"]);
        assert_eq!(d.for_reading("ねこ"), vec!["🐱"]);
        assert_eq!(d.exact("smile"), Some("😀"));
        assert_eq!(d.by_prefix("gr")[0].name, "grinning");
    }

    #[test]
    fn tail_finds_the_name_after_the_last_colon() {
        assert_eq!(tail_of(&chars(":")), Some((0, String::new())));
        assert_eq!(tail_of(&chars(":hea")), Some((0, "hea".into())));
        assert_eq!(tail_of(&chars(":HeA")), Some((0, "hea".into())));
        assert_eq!(tail_of(&chars("arigatou:heart")), Some((8, "heart".into())));
        assert_eq!(tail_of(&chars(":a:hea")), Some((2, "hea".into())));
        assert_eq!(tail_of(&chars(":+1")), Some((0, "+1".into())));
        assert_eq!(
            tail_of(&chars(":thumbs_up-x")),
            Some((0, "thumbs_up-x".into()))
        );
    }

    #[test]
    fn tail_ignores_what_is_not_a_shortcode() {
        assert_eq!(tail_of(&chars("")), None);
        assert_eq!(tail_of(&chars("hea")), None);
        // A colon that is not followed by the name to the end.
        assert_eq!(tail_of(&chars(":hea)")), None);
        assert_eq!(tail_of(&chars(":hea ")), None);
        assert_eq!(tail_of(&chars(":)")), None);
        // Times, ratios and scopes.
        assert_eq!(tail_of(&chars("10:30")), None);
        assert_eq!(tail_of(&chars("std::vec")), None);
        assert_eq!(tail_of(&chars("::")), None);
    }
}
