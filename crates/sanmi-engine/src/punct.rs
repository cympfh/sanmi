//! Per-language punctuation maps: a preset plus optional per-key overrides.
//!
//! Japanese and Chinese each have their own map. English stays ASCII.
//! Typed punctuation is converted with the conversion chord's language
//! (Ctrl+J Japanese, Ctrl+K Chinese, Ctrl+E ASCII). The Japanese map is
//! also applied to the kana reading (kana display and Shift preview).
//! Floating hints follow the same maps.
//!
//! The default presets match the previous hard-coded behaviour: the kana
//! table's `,.[]~` rules for Japanese, and [`zh_default_pairs`] for Chinese.

use std::collections::BTreeMap;
use std::fmt;

use crate::kana::KanaTable;
use crate::layout::Language;

/// A Japanese or Chinese punctuation preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JaPreset {
    /// `、。`「」〜. Other keys stay as typed. This is the default and
    /// matches the bundled kana tables.
    TenMaru,
    /// Official / academic style: `，。` plus full-width `！？・：；（）`.
    CommaMaru,
    /// `，．` plus the same full-width extras as [`CommaMaru`].
    CommaDot,
    /// Half-width ASCII `, . [ ] ~ ! ? / : ; ( )`.
    Halfwidth,
}

/// A Chinese punctuation preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZhPreset {
    /// Full-width `，。？！：；（）` and `\` → `、`. This is the default
    /// and matches the previous hard-coded Chinese conversion.
    Fullwidth,
    /// The default keys, left as ASCII (`\` stays `\`).
    Halfwidth,
    /// [`Fullwidth`] plus `[` `]` → `“”` and `<` `>` → `《》`.
    Quotes,
}

impl JaPreset {
    pub const DEFAULT: Self = Self::TenMaru;

    pub fn as_toml(self) -> &'static str {
        match self {
            Self::TenMaru => "ten-maru",
            Self::CommaMaru => "comma-maru",
            Self::CommaDot => "comma-dot",
            Self::Halfwidth => "halfwidth",
        }
    }

    pub fn parse(s: &str) -> Result<Self, PunctError> {
        match s {
            "ten-maru" => Ok(Self::TenMaru),
            "comma-maru" => Ok(Self::CommaMaru),
            "comma-dot" => Ok(Self::CommaDot),
            "halfwidth" => Ok(Self::Halfwidth),
            other => Err(PunctError::UnknownPreset {
                lang: "ja",
                value: other.to_string(),
            }),
        }
    }

    /// Bundled mappings, in a stable display order.
    pub fn pairs(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::TenMaru => &[
                (",", "、"),
                (".", "。"),
                ("[", "「"),
                ("]", "」"),
                ("~", "〜"),
            ],
            Self::CommaMaru => JA_TYPOGRAPHIC_COMMA_MARU,
            Self::CommaDot => JA_TYPOGRAPHIC_COMMA_DOT,
            Self::Halfwidth => JA_HALFWIDTH,
        }
    }
}

impl ZhPreset {
    pub const DEFAULT: Self = Self::Fullwidth;

    pub fn as_toml(self) -> &'static str {
        match self {
            Self::Fullwidth => "fullwidth",
            Self::Halfwidth => "halfwidth",
            Self::Quotes => "quotes",
        }
    }

    pub fn parse(s: &str) -> Result<Self, PunctError> {
        match s {
            "fullwidth" => Ok(Self::Fullwidth),
            "halfwidth" => Ok(Self::Halfwidth),
            "quotes" => Ok(Self::Quotes),
            other => Err(PunctError::UnknownPreset {
                lang: "zh",
                value: other.to_string(),
            }),
        }
    }

    pub fn pairs(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Fullwidth => ZH_FULLWIDTH,
            Self::Halfwidth => ZH_HALFWIDTH,
            Self::Quotes => ZH_QUOTES,
        }
    }
}

/// The previous hard-coded Chinese `punct()` table.
pub const ZH_FULLWIDTH: &[(&str, &str)] = &[
    (",", "，"),
    (".", "。"),
    ("?", "？"),
    ("!", "！"),
    (":", "："),
    (";", "；"),
    ("(", "（"),
    (")", "）"),
    ("\\", "、"),
];

const ZH_HALFWIDTH: &[(&str, &str)] = &[
    (",", ","),
    (".", "."),
    ("?", "?"),
    ("!", "!"),
    (":", ":"),
    (";", ";"),
    ("(", "("),
    (")", ")"),
    ("\\", "\\"),
];

const ZH_QUOTES: &[(&str, &str)] = &[
    (",", "，"),
    (".", "。"),
    ("?", "？"),
    ("!", "！"),
    (":", "："),
    (";", "；"),
    ("(", "（"),
    (")", "）"),
    ("\\", "、"),
    ("[", "“"),
    ("]", "”"),
    ("<", "《"),
    (">", "》"),
];

const JA_EXTRAS: &[(&str, &str)] = &[
    ("!", "！"),
    ("?", "？"),
    ("/", "・"),
    (":", "："),
    (";", "；"),
    ("(", "（"),
    (")", "）"),
];

const JA_TYPOGRAPHIC_COMMA_MARU: &[(&str, &str)] = &[
    (",", "，"),
    (".", "。"),
    ("[", "「"),
    ("]", "」"),
    ("~", "〜"),
    ("!", "！"),
    ("?", "？"),
    ("/", "・"),
    (":", "："),
    (";", "；"),
    ("(", "（"),
    (")", "）"),
];

const JA_TYPOGRAPHIC_COMMA_DOT: &[(&str, &str)] = &[
    (",", "，"),
    (".", "．"),
    ("[", "「"),
    ("]", "」"),
    ("~", "〜"),
    ("!", "！"),
    ("?", "？"),
    ("/", "・"),
    (":", "："),
    (";", "；"),
    ("(", "（"),
    (")", "）"),
];

const JA_HALFWIDTH: &[(&str, &str)] = &[
    (",", ","),
    (".", "."),
    ("[", "["),
    ("]", "]"),
    ("~", "~"),
    ("!", "!"),
    ("?", "?"),
    ("/", "/"),
    (":", ":"),
    (";", ";"),
    ("(", "("),
    (")", ")"),
];

/// Error while building a punctuation map from settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PunctError {
    UnknownPreset { lang: &'static str, value: String },
    CustomKey { lang: &'static str, key: String },
    CustomValue { lang: &'static str, key: String },
}

impl fmt::Display for PunctError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownPreset { lang, value } => {
                write!(
                    f,
                    "[punctuation.{lang}] unknown preset {value:?}{}",
                    match *lang {
                        "ja" => " (ten-maru, comma-maru, comma-dot, halfwidth)",
                        "zh" => " (fullwidth, halfwidth, quotes)",
                        _ => "",
                    }
                )
            }
            Self::CustomKey { lang, key } => write!(
                f,
                "[punctuation.{lang}.custom] {key:?}: the key must be one character"
            ),
            Self::CustomValue { lang, key } => write!(
                f,
                "[punctuation.{lang}.custom] {key:?}: the value must not be empty"
            ),
        }
    }
}

impl std::error::Error for PunctError {}

/// One language's punctuation map: preset mappings with custom overrides
/// on top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PunctMap {
    rules: BTreeMap<String, String>,
}

impl PunctMap {
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        let mut rules = BTreeMap::new();
        for (k, v) in pairs {
            rules.insert((*k).to_string(), (*v).to_string());
        }
        PunctMap { rules }
    }

    pub fn ja_default() -> Self {
        Self::from_pairs(JaPreset::DEFAULT.pairs())
    }

    pub fn zh_default() -> Self {
        Self::from_pairs(ZhPreset::DEFAULT.pairs())
    }

    /// `preset` plus `custom` (custom wins). `lang` is `"ja"` or `"zh"`
    /// (for error messages).
    pub fn build(
        lang: &'static str,
        pairs: &[(&str, &str)],
        custom: &BTreeMap<String, String>,
    ) -> Result<Self, PunctError> {
        let mut map = Self::from_pairs(pairs);
        for (k, v) in custom {
            if k.chars().count() != 1 {
                return Err(PunctError::CustomKey {
                    lang,
                    key: k.clone(),
                });
            }
            if v.is_empty() {
                return Err(PunctError::CustomValue {
                    lang,
                    key: k.clone(),
                });
            }
            map.rules.insert(k.clone(), v.clone());
        }
        Ok(map)
    }

    /// The mapping for a typed character. Unmapped characters stay as is.
    pub fn map_char(&self, c: char) -> String {
        let k = c.to_string();
        self.rules.get(&k).cloned().unwrap_or(k)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.rules.get(key).map(String::as_str)
    }

    /// Every mapping, in key order (for the settings preview).
    pub fn rules(&self) -> &BTreeMap<String, String> {
        &self.rules
    }

    /// Writes these mappings into a kana table, replacing any rule with
    /// the same input. Used so the Japanese map applies to the kana
    /// reading and to Japanese conversion.
    pub fn overlay_table(&self, table: &mut KanaTable) {
        for (k, v) in &self.rules {
            table.insert(k, v, "");
        }
    }
}

/// Japanese and Chinese maps used by the engine. English has none
/// (always ASCII).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PunctSettings {
    pub ja: PunctMap,
    pub ja_preset: JaPreset,
    pub ja_custom: BTreeMap<String, String>,
    pub zh: PunctMap,
    pub zh_preset: ZhPreset,
    pub zh_custom: BTreeMap<String, String>,
}

impl Default for PunctSettings {
    fn default() -> Self {
        PunctSettings {
            ja: PunctMap::ja_default(),
            ja_preset: JaPreset::DEFAULT,
            ja_custom: BTreeMap::new(),
            zh: PunctMap::zh_default(),
            zh_preset: ZhPreset::DEFAULT,
            zh_custom: BTreeMap::new(),
        }
    }
}

impl PunctSettings {
    pub fn is_default(&self) -> bool {
        self.ja_preset == JaPreset::DEFAULT
            && self.ja_custom.is_empty()
            && self.zh_preset == ZhPreset::DEFAULT
            && self.zh_custom.is_empty()
    }
}

/// Conversion candidates for a typed punctuation key: the preset or a
/// custom override first (see below), then typographic alternatives, and
/// always the raw half-width key when it is not already first.
///
/// - `(` `)`: full-width `（）` first, then half-width `()`, even when the
///   preset leaves them ASCII (so converting can pick full-width). A
///   `[punctuation.*.custom]` override for the key comes first instead.
/// - `!` `?` `:` `;`: the same full-width-then-half-width order (they are
///   not in the Japanese `ten-maru` preset, so they used to stay ASCII
///   after conversion).
/// - `[` `]`: the map's current output first (Japanese `「」`, or the
///   raw key under `halfwidth` / Chinese `fullwidth`; Chinese `quotes`
///   uses `“”`). Then Japanese `『』` `【】`, Chinese `《》` `〈〉` `【】`,
///   and the raw `[` `]`.
///
/// Returns an empty list when this key has no typographic alternatives.
pub fn conversion_alternatives(
    lang: Language,
    map: &PunctMap,
    custom: &BTreeMap<String, String>,
    typed: char,
) -> Vec<String> {
    let typographic: &[&str] = match (lang, typed) {
        (_, '(') => &["（"],
        (_, ')') => &["）"],
        (_, '!') => &["！"],
        (_, '?') => &["？"],
        (_, ':') => &["："],
        (_, ';') => &["；"],
        (Language::Japanese, '[') => &["「", "『", "【"],
        (Language::Japanese, ']') => &["」", "』", "】"],
        (Language::Chinese, '[') => &["《", "〈", "【"],
        (Language::Chinese, ']') => &["》", "〉", "】"],
        (Language::Chinese, '<') => &["《", "〈"],
        (Language::Chinese, '>') => &["》", "〉"],
        _ => &[],
    };
    let raw = typed.to_string();
    let mapped = map.map_char(typed);
    if typographic.is_empty() && mapped == raw {
        return Vec::new();
    }
    let mut out = Vec::new();
    let push = |s: &str, out: &mut Vec<String>| {
        if !s.is_empty() && !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    };
    let customized = custom.contains_key(&raw);
    let bracket = matches!(typed, '[' | ']' | '<' | '>');
    if customized || bracket {
        push(&mapped, &mut out);
        for t in typographic {
            push(t, &mut out);
        }
        push(&raw, &mut out);
    } else {
        for t in typographic {
            push(t, &mut out);
        }
        push(&mapped, &mut out);
        push(&raw, &mut out);
    }
    out
}

/// The ASCII key a punctuation surface was typed as, if it is one we
/// offer typographic alternatives for.
pub fn typed_punct_key(surface: &str, map: &PunctMap) -> Option<char> {
    let mut it = surface.chars();
    let c = it.next()?;
    if it.next().is_some() {
        return None;
    }
    if matches!(c, '(' | ')' | '[' | ']' | '!' | '?' | ':' | ';' | '<' | '>') {
        return Some(c);
    }
    for (k, v) in map.rules() {
        if v == surface {
            let mut k = k.chars();
            if let (Some(key), None) = (k.next(), k.next()) {
                if key.is_ascii_punctuation() {
                    return Some(key);
                }
            }
        }
    }
    Some(match c {
        '（' => '(',
        '）' => ')',
        '「' | '『' | '【' | '《' | '〈' | '“' | '［' => '[',
        '」' | '』' | '】' | '》' | '〉' | '”' | '］' => ']',
        '！' => '!',
        '？' => '?',
        '：' => ':',
        '；' => ';',
        _ => return None,
    })
}

/// The closing form that pairs with an opening surface (`《` → `》`).
pub fn paired_closer(open: &str) -> Option<&'static str> {
    Some(match open {
        "(" => ")",
        "（" => "）",
        "[" => "]",
        "［" => "］",
        "「" => "」",
        "『" => "』",
        "【" => "】",
        "《" => "》",
        "〈" => "〉",
        "“" => "”",
        "‘" => "’",
        "<" => ">",
        _ => return None,
    })
}

/// True if `typed` is a closing punctuation key that may follow a pair.
pub fn is_closer_key(typed: char) -> bool {
    matches!(typed, ')' | ']' | '>')
}

/// Merge typographic alternatives into a phrase's candidates.
/// `preferred` (a closer matching an already chosen opener) is put first.
pub fn merge_conversion_candidates(
    cands: &mut Vec<String>,
    alts: &[String],
    preferred: Option<&str>,
) {
    if alts.is_empty() && preferred.is_none() {
        return;
    }
    let mut out = Vec::new();
    if let Some(p) = preferred.filter(|s| !s.is_empty()) {
        out.push(p.to_string());
    }
    for a in alts {
        if !out.contains(a) {
            out.push(a.clone());
        }
    }
    for c in cands.iter() {
        if !out.contains(c) {
            out.push(c.clone());
        }
    }
    if !out.is_empty() {
        *cands = out;
    }
}

/// True if `s` is a non-empty run of punctuation (ASCII or typical CJK
/// punctuation). Used so punctuation starts its own conversion phrase
/// and does not glue onto neighbouring unknown letters or kana.
pub fn is_punct_surface(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_punct_char)
}

/// True if `c` is punctuation we treat as a phrase boundary.
pub fn is_punct_char(c: char) -> bool {
    if c.is_ascii_punctuation() {
        return true;
    }
    matches!(
        c,
        '、' | '。'
            | '〈'
            | '〉'
            | '《'
            | '》'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
            | '〔'
            | '〕'
            | '〖'
            | '〗'
            | '〘'
            | '〙'
            | '〚'
            | '〛'
            | '・'
            | '〜'
            | '〝'
            | '〞'
            | '〟'
            | '‘'
            | '’'
            | '“'
            | '”'
            | '…'
            | '‥'
            | '—'
            | '–'
            | '―'
            | '～'
            | '«'
            | '»'
            | '‹'
            | '›'
            | '｡'
            | '｢'
            | '｣'
            | '､'
            | '･'
    ) || ('\u{FF01}'..='\u{FF0F}').contains(&c)
        || ('\u{FF1A}'..='\u{FF20}').contains(&c)
        || ('\u{FF3B}'..='\u{FF40}').contains(&c)
        || ('\u{FF5B}'..='\u{FF5E}').contains(&c)
}

/// Japanese typographic extras included in the non-default typographic
/// presets (exported so docs and the settings screen can list them).
pub fn ja_typographic_extras() -> &'static [(&'static str, &'static str)] {
    JA_EXTRAS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ja_matches_kana_tables() {
        let t = KanaTable::gogyo();
        let r = KanaTable::romaji();
        let m = PunctMap::ja_default();
        for (k, v) in JaPreset::TenMaru.pairs() {
            assert_eq!(t.rule(k).map(|r| r.output.as_str()), Some(*v), "gogyo {k}");
            assert_eq!(r.rule(k).map(|r| r.output.as_str()), Some(*v), "romaji {k}");
            assert_eq!(m.get(k), Some(*v));
        }
    }

    #[test]
    fn default_zh_pairs_are_the_historical_table() {
        let m = PunctMap::zh_default();
        assert_eq!(m.map_char(','), "，");
        assert_eq!(m.map_char('.'), "。");
        assert_eq!(m.map_char('?'), "？");
        assert_eq!(m.map_char('!'), "！");
        assert_eq!(m.map_char(':'), "：");
        assert_eq!(m.map_char(';'), "；");
        assert_eq!(m.map_char('('), "（");
        assert_eq!(m.map_char(')'), "）");
        assert_eq!(m.map_char('\\'), "、");
        // Unmapped keys stay as typed (current behaviour).
        assert_eq!(m.map_char('['), "[");
        assert_eq!(m.map_char('~'), "~");
        assert_eq!(m.map_char('/'), "/");
        assert_eq!(m.map_char('a'), "a");
    }

    #[test]
    fn custom_overrides_preset() {
        let mut custom = BTreeMap::new();
        custom.insert(",".into(), "，".into());
        let m = PunctMap::build("ja", JaPreset::TenMaru.pairs(), &custom).unwrap();
        assert_eq!(m.map_char(','), "，");
        assert_eq!(m.map_char('.'), "。");
    }

    #[test]
    fn custom_rejects_bad_keys() {
        let mut custom = BTreeMap::new();
        custom.insert("ab".into(), "、".into());
        assert!(matches!(
            PunctMap::build("ja", JaPreset::TenMaru.pairs(), &custom),
            Err(PunctError::CustomKey { .. })
        ));
        custom.clear();
        custom.insert(",".into(), "".into());
        assert!(matches!(
            PunctMap::build("ja", JaPreset::TenMaru.pairs(), &custom),
            Err(PunctError::CustomValue { .. })
        ));
    }

    #[test]
    fn overlay_replaces_table_rules() {
        let mut t = KanaTable::gogyo();
        let m = PunctMap::from_pairs(&[(",", "，"), (".", "。")]);
        m.overlay_table(&mut t);
        assert_eq!(t.convert("ha,").to_string(), "か，");
        assert_eq!(t.convert("[ha]").to_string(), "「か」");
    }

    #[test]
    fn halfwidth_overlay_keeps_ascii() {
        let mut t = KanaTable::gogyo();
        PunctMap::from_pairs(JaPreset::Halfwidth.pairs()).overlay_table(&mut t);
        assert_eq!(t.convert("ha,.").to_string(), "か,.");
        assert_eq!(t.convert("[ha]").to_string(), "[か]");
        assert_eq!(t.convert("z/").to_string(), "・");
    }

    #[test]
    fn punctuation_surfaces() {
        assert!(is_punct_surface("、。，．"));
        assert!(is_punct_surface("“”"));
        assert!(is_punct_surface(","));
        assert!(!is_punct_surface("か、"));
        assert!(!is_punct_surface(""));
        assert!(!is_punct_surface("ー"));
        assert!(!is_punct_char('ー'));
        assert!(is_punct_char('・'));
        assert!(is_punct_char('！'));
    }

    #[test]
    fn ja_presets_map_ascii_brackets_to_kagi_kakko() {
        for p in [JaPreset::TenMaru, JaPreset::CommaMaru, JaPreset::CommaDot] {
            let m = PunctMap::from_pairs(p.pairs());
            assert_eq!(m.map_char('['), "「", "{p:?}");
            assert_eq!(m.map_char(']'), "」", "{p:?}");
        }
        let half = PunctMap::from_pairs(JaPreset::Halfwidth.pairs());
        assert_eq!(half.map_char('['), "[");
        assert_eq!(half.map_char(']'), "]");
        // Chinese fullwidth leaves [ ] alone; the quotes preset maps them
        // to “”. 【】 is not part of the existing Chinese design.
        assert_eq!(PunctMap::zh_default().map_char('['), "[");
        assert_eq!(PunctMap::zh_default().map_char(']'), "]");
        let quotes = PunctMap::from_pairs(ZhPreset::Quotes.pairs());
        assert_eq!(quotes.map_char('['), "“");
        assert_eq!(quotes.map_char(']'), "”");
    }

    #[test]
    fn custom_can_override_japanese_brackets() {
        let m = PunctMap::build(
            "ja",
            JaPreset::TenMaru.pairs(),
            &BTreeMap::from([("[".into(), "『".into()), ("]".into(), "』".into())]),
        )
        .unwrap();
        assert_eq!(m.map_char('['), "『");
        assert_eq!(m.map_char(']'), "』");
        assert_eq!(m.map_char(','), "、");
    }

    #[test]
    fn preset_parse_roundtrip() {
        for p in [
            JaPreset::TenMaru,
            JaPreset::CommaMaru,
            JaPreset::CommaDot,
            JaPreset::Halfwidth,
        ] {
            assert_eq!(JaPreset::parse(p.as_toml()).unwrap(), p);
        }
        for p in [ZhPreset::Fullwidth, ZhPreset::Halfwidth, ZhPreset::Quotes] {
            assert_eq!(ZhPreset::parse(p.as_toml()).unwrap(), p);
        }
        assert!(JaPreset::parse("nope").is_err());
        assert!(ZhPreset::parse("ten-maru").is_err());
    }

    #[test]
    fn paren_conversion_prefers_fullwidth_then_halfwidth() {
        for lang in [Language::Japanese, Language::Chinese] {
            for (preset_pairs, custom) in [
                (JaPreset::TenMaru.pairs(), BTreeMap::new()),
                (JaPreset::Halfwidth.pairs(), BTreeMap::new()),
            ] {
                let map = PunctMap::from_pairs(preset_pairs);
                // Chinese maps: use zh presets for Chinese.
                let map = if lang == Language::Chinese {
                    PunctMap::from_pairs(ZhPreset::Fullwidth.pairs())
                } else {
                    map
                };
                let alts = conversion_alternatives(lang, &map, &custom, '(');
                assert_eq!(alts[0], "（", "{lang:?}");
                assert!(alts.contains(&"(".to_string()), "{alts:?}");
                let close = conversion_alternatives(lang, &map, &custom, ')');
                assert_eq!(close[0], "）", "{lang:?}");
                assert!(close.contains(&")".to_string()));
            }
        }
        // A custom override comes first.
        let mut custom = BTreeMap::new();
        custom.insert("(".into(), "(".into());
        let map = PunctMap::from_pairs(JaPreset::Halfwidth.pairs());
        let alts = conversion_alternatives(Language::Japanese, &map, &custom, '(');
        assert_eq!(alts[0], "(");
        assert!(alts.contains(&"（".to_string()));
    }

    #[test]
    fn japanese_brackets_keep_mapped_first_and_offer_raw() {
        let map = PunctMap::ja_default();
        let alts = conversion_alternatives(Language::Japanese, &map, &BTreeMap::new(), '[');
        assert_eq!(alts[0], "「");
        assert!(alts.contains(&"[".to_string()));
        assert!(alts.contains(&"『".to_string()));
        assert!(alts.contains(&"【".to_string()));
        let close = conversion_alternatives(Language::Japanese, &map, &BTreeMap::new(), ']');
        assert_eq!(close[0], "」");
        assert!(close.contains(&"]".to_string()));
        assert!(close.contains(&"』".to_string()));
        assert!(close.contains(&"】".to_string()));
    }

    #[test]
    fn chinese_brackets_offer_guillemets_and_raw() {
        let map = PunctMap::zh_default();
        let alts = conversion_alternatives(Language::Chinese, &map, &BTreeMap::new(), '[');
        assert_eq!(alts[0], "[", "fullwidth default leaves [ as is");
        assert_eq!(&alts[1..], &["《".to_string(), "〈".into(), "【".into()]);
        let quotes = PunctMap::from_pairs(ZhPreset::Quotes.pairs());
        let alts = conversion_alternatives(Language::Chinese, &quotes, &BTreeMap::new(), '[');
        assert_eq!(alts[0], "“");
        assert!(alts.contains(&"《".to_string()));
        assert!(alts.contains(&"〈".to_string()));
        assert!(alts.contains(&"【".to_string()));
        assert!(alts.contains(&"[".to_string()));
        let close = conversion_alternatives(Language::Chinese, &quotes, &BTreeMap::new(), ']');
        assert_eq!(close[0], "”");
        assert!(close.contains(&"》".to_string()));
        assert!(close.contains(&"〉".to_string()));
        assert!(close.contains(&"】".to_string()));
        assert!(close.contains(&"]".to_string()));
    }

    #[test]
    fn typed_punct_key_reverses_mapped_surfaces() {
        let map = PunctMap::ja_default();
        assert_eq!(typed_punct_key("「", &map), Some('['));
        assert_eq!(typed_punct_key("[", &map), Some('['));
        assert_eq!(typed_punct_key("（", &map), Some('('));
        assert_eq!(typed_punct_key("《", &map), Some('['));
        assert_eq!(paired_closer("《"), Some("》"));
        assert_eq!(paired_closer("「"), Some("」"));
    }

    #[test]
    fn bang_question_colon_semicolon_fullwidth_first() {
        let map = PunctMap::ja_default();
        for (raw, wide) in [('!', "！"), ('?', "？"), (':', "："), (';', "；")] {
            let alts = conversion_alternatives(Language::Japanese, &map, &BTreeMap::new(), raw);
            assert_eq!(alts[0], wide, "{raw}");
            assert!(alts.contains(&raw.to_string()));
        }
    }
}
