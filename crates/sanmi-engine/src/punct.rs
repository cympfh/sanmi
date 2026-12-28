//! Per-language punctuation maps: a preset plus optional per-key overrides.
//!
//! The maps cover only 句読点 (`,` `.`, and for Chinese `\`). Brackets, quotes
//! and every other ASCII symbol are *not* in the maps: they are typed as
//! they are and get conversion candidates (see [`conversion_alternatives`]).
//!
//! Japanese and Chinese each have their own map. English stays ASCII.
//! Typed punctuation is converted with the conversion chord's language
//! (Ctrl+J Japanese, Ctrl+K Chinese, Ctrl+E ASCII). The Japanese map is
//! also applied to the kana reading (kana display and Shift preview).
//! Floating hints follow the same maps.
//!
//! The default presets keep `、。` for Japanese and `，。` for Chinese.
//! Conversion still offers the other 句読点 forms of `,` and `.`
//! (`、` `，` `,` and `。` `．` `.`), with the configured mapping first.

use std::collections::BTreeMap;
use std::fmt;

use crate::kana::KanaTable;
use crate::layout::Language;

/// A Japanese or Chinese punctuation preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JaPreset {
    /// `、。`. This is the default and matches the bundled kana tables.
    TenMaru,
    /// Official / academic style: `，。`.
    CommaMaru,
    /// `，．`.
    CommaDot,
    /// Half-width ASCII `, .`.
    Halfwidth,
}

/// A Chinese punctuation preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZhPreset {
    /// Full-width `，。` and `\` → `、`. This is the default.
    Fullwidth,
    /// The same keys, left as ASCII (`\` stays `\`).
    Halfwidth,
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
            Self::TenMaru => &[(",", "、"), (".", "。")],
            Self::CommaMaru => JA_COMMA_MARU,
            Self::CommaDot => JA_COMMA_DOT,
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
        }
    }

    pub fn parse(s: &str) -> Result<Self, PunctError> {
        match s {
            "fullwidth" => Ok(Self::Fullwidth),
            "halfwidth" => Ok(Self::Halfwidth),
            // Removed in 0.8.0 (brackets are conversion candidates now).
            // Old settings files keep loading; see `build_punct`.
            "quotes" => Ok(Self::Fullwidth),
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
        }
    }
}

/// Chinese `，。` and `\` → `、`.
pub const ZH_FULLWIDTH: &[(&str, &str)] = &[(",", "，"), (".", "。"), ("\\", "、")];

const ZH_HALFWIDTH: &[(&str, &str)] = &[(",", ","), (".", "."), ("\\", "\\")];

const JA_COMMA_MARU: &[(&str, &str)] = &[(",", "，"), (".", "。")];

const JA_COMMA_DOT: &[(&str, &str)] = &[(",", "，"), (".", "．")];

const JA_HALFWIDTH: &[(&str, &str)] = &[(",", ","), (".", ".")];

/// The keys a punctuation map (preset or custom) may change.
pub fn is_punctuation_key(lang: &str, key: &str) -> bool {
    matches!(key, "," | ".") || (lang == "zh" && key == "\\")
}

/// Rules of the bundled kana tables before 0.8.0 that typed brackets and
/// `~` no longer have.
const LEGACY_TABLE_RULES: &[(&str, &str)] = &[("[", "「"), ("]", "」"), ("~", "〜")];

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
                        "zh" => " (fullwidth, halfwidth)",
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
        // Brackets and `~` are typed as they are (they are conversion
        // candidates). A copy of the kana table from before 0.8.0 (in the
        // settings folder) still turns them into 「」〜: undo exactly
        // those rules. Any other rule for these keys is the user's own.
        for (key, old) in LEGACY_TABLE_RULES {
            if table.rule(key).is_some_and(|r| r.output == *old) {
                table.remove(key);
            }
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
    /// Settings that are read but not used (old bracket / symbol entries,
    /// the removed `quotes` preset). One line each, for the log.
    pub warnings: Vec<String>,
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
            warnings: Vec::new(),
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

/// The conversion candidates of an ASCII symbol, in order, raw key last
/// (or where it belongs). Full-width first, half-width second, plus the
/// typographic extras of the language. `None` for keys without a list
/// (`,` `.` are handled in [`conversion_alternatives`]; letters and
/// digits are not symbols).
fn symbol_candidates(lang: Language, typed: char) -> Option<&'static [&'static str]> {
    let zh = lang == Language::Chinese;
    Some(match typed {
        // Any bracket can come from `(` / `)` too; the closer follows the
        // opener's kind (see `paired_closer`).
        '(' if zh => &["（", "(", "《", "〈", "【", "「", "『", "〔", "［"],
        ')' if zh => &["）", ")", "》", "〉", "】", "」", "』", "〕", "］"],
        '(' => &["（", "(", "「", "『", "【", "〔", "［", "〈", "《"],
        ')' => &["）", ")", "」", "』", "】", "〕", "］", "〉", "》"],
        '!' => &["！", "!"],
        '?' => &["？", "?"],
        ':' => &["：", ":"],
        ';' => &["；", ";"],
        '{' => &["｛", "{"],
        '}' => &["｝", "}"],
        '@' => &["＠", "@"],
        '#' => &["＃", "#"],
        '$' => &["＄", "$"],
        '%' => &["％", "%"],
        '&' => &["＆", "&"],
        '*' => &["＊", "*"],
        '+' => &["＋", "+"],
        '=' => &["＝", "="],
        '^' => &["＾", "^"],
        '_' => &["＿", "_"],
        '|' => &["｜", "|"],
        '`' => &["｀", "`"],
        '-' => &["－", "-"],
        '/' => &["／", "・", "/"],
        '\\' if zh => &["＼", "\\"],
        '\\' => &["＼", "￥", "\\"],
        '\'' => &["‘", "’", "＇", "'"],
        '"' => &["“", "”", "＂", "\""],
        '~' if zh => &["～", "〜", "~"],
        '~' => &["〜", "～", "~"],
        // Japanese: 「」 first. Chinese: the raw key first (as before
        // 0.8.0), then the guillemets.
        '[' if zh => &["[", "《", "〈", "【", "［"],
        ']' if zh => &["]", "》", "〉", "】", "］"],
        '[' => &["「", "『", "【", "［", "["],
        ']' => &["」", "』", "】", "］", "]"],
        '<' if zh => &["《", "〈", "＜", "<"],
        '>' if zh => &["》", "〉", "＞", ">"],
        '<' => &["＜", "〈", "《", "<"],
        '>' => &["＞", "〉", "》", ">"],
        _ => return None,
    })
}

/// Whether choices for this key are remembered (learning). Closing
/// brackets are not: they follow the opener that was chosen. `,` and `.`
/// belong to the punctuation setting.
pub fn is_learnable_symbol(typed: char) -> bool {
    typed.is_ascii_punctuation() && !matches!(typed, ',' | '.') && !is_closer_key(typed)
}

/// The key of a symbol in the learning history. The `sym:` prefix keeps
/// it apart from kana and pinyin readings.
pub fn symbol_reading(typed: char) -> String {
    format!("sym:{typed}")
}

/// The other 句読点 forms of `,` or `.`, after the configured mapping.
fn kuten_forms(lang: Language, typed: char) -> &'static [&'static str] {
    match (lang, typed) {
        (Language::Chinese, ',') => &["，", "、", ","],
        (_, ',') => &["、", "，", ","],
        (_, '.') => &["。", "．", "."],
        _ => &[],
    }
}

/// Conversion candidates for a typed key (empty if there are none).
///
/// - Brackets, quotes and every ASCII symbol: [`symbol_candidates`]
///   (full-width first, half-width second, plus extras: Japanese `[` →
///   「 『 【 ［ `[`, `<` → ＜ 〈 《, `/` → ／ ・, ...).
/// - `,` `.`: the punctuation map first, then the other 句読点 forms
///   (Japanese `,` → `、` `，` `,`; Chinese `,` → `，` `、` `,`; `.` →
///   `。` `．` `.`), deduplicated.
/// - Chinese `\`: what the punctuation map gives, then the symbol list.
pub fn conversion_alternatives(lang: Language, map: &PunctMap, typed: char) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let push = |s: &str, out: &mut Vec<String>| {
        if !s.is_empty() && !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    };
    let raw = typed.to_string();
    let mapped = map.map_char(typed);
    match symbol_candidates(lang, typed) {
        Some(list) => {
            // A mapped key (Chinese `\` → `、`) leads.
            if mapped != raw {
                push(&mapped, &mut out);
            }
            for t in list {
                push(t, &mut out);
            }
            push(&raw, &mut out);
        }
        None => {
            if matches!(typed, ',' | '.') {
                push(&mapped, &mut out);
                for t in kuten_forms(lang, typed) {
                    push(t, &mut out);
                }
                return out;
            }
            if mapped == raw {
                return Vec::new();
            }
            push(&mapped, &mut out);
            push(&raw, &mut out);
        }
    }
    out
}

/// The ASCII key a punctuation surface was typed as, if it is one we
/// offer alternatives for.
pub fn typed_punct_key(surface: &str, map: &PunctMap) -> Option<char> {
    let mut it = surface.chars();
    let c = it.next()?;
    if it.next().is_some() {
        return None;
    }
    if c.is_ascii_punctuation() {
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
        '「' | '『' | '【' | '《' | '〈' => '[',
        '」' | '』' | '】' | '》' | '〉' => ']',
        '“' | '”' => '"',
        '‘' | '’' => '\'',
        '￥' => '\\',
        // 句読点 forms that are not the current map value (halfwidth `,`
        // still converts to `、`). Chinese `\` → `、` is found in the map
        // above.
        '、' => ',',
        '。' => '.',
        // Full-width forms ！..～ are the ASCII ! .. ~ plus 0xFEE0.
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0)?,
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
        "{" => "}",
        "｛" => "｝",
        "「" => "」",
        "『" => "』",
        "【" => "】",
        "《" => "》",
        "〈" => "〉",
        "〔" => "〕",
        "“" => "”",
        "‘" => "’",
        "<" => ">",
        "＜" => "＞",
        _ => return None,
    })
}

/// The opener that `close` pairs with (the reverse of [`paired_closer`]).
pub fn paired_opener(close: &str) -> Option<&'static str> {
    Some(match close {
        ")" => "(",
        "）" => "（",
        "]" => "[",
        "］" => "［",
        "}" => "{",
        "｝" => "｛",
        "」" => "「",
        "』" => "『",
        "】" => "【",
        "》" => "《",
        "〉" => "〈",
        "〕" => "〔",
        ">" => "<",
        "＞" => "＜",
        _ => return None,
    })
}

/// The bracket pair a typed key opens or closes: `(`, `[`, `<` or `{`.
pub fn bracket_family(typed: char) -> Option<char> {
    match typed {
        '(' | ')' => Some('('),
        '[' | ']' => Some('['),
        '<' | '>' => Some('<'),
        '{' | '}' => Some('{'),
        _ => None,
    }
}

/// True if `typed` is an opening bracket key.
pub fn is_opener_key(typed: char) -> bool {
    matches!(typed, '(' | '[' | '<' | '{')
}

/// True if `typed` is a closing bracket key that may follow a pair.
pub fn is_closer_key(typed: char) -> bool {
    matches!(typed, ')' | ']' | '>' | '}')
}

/// True for the quote keys, which open or close depending on what came
/// before.
pub fn is_quote_key(typed: char) -> bool {
    matches!(typed, '"' | '\'')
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

#[cfg(test)]
mod tests {
    use super::*;

    fn alts(lang: Language, map: &PunctMap, c: char) -> Vec<String> {
        conversion_alternatives(lang, map, c)
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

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
    fn tables_leave_brackets_and_symbols_raw() {
        // Typed brackets and `~` are not converted by the kana tables.
        for t in [KanaTable::gogyo(), KanaTable::romaji()] {
            for k in ["[", "]", "~"] {
                assert!(t.rule(k).is_none(), "{k}");
            }
            assert_eq!(t.convert("[](~)").to_string(), "[](~)");
        }
    }

    #[test]
    fn presets_cover_only_kuten() {
        for p in [
            JaPreset::TenMaru,
            JaPreset::CommaMaru,
            JaPreset::CommaDot,
            JaPreset::Halfwidth,
        ] {
            let keys: Vec<_> = p.pairs().iter().map(|(k, _)| *k).collect();
            assert_eq!(keys, [",", "."], "{p:?}");
        }
        for p in [ZhPreset::Fullwidth, ZhPreset::Halfwidth] {
            let keys: Vec<_> = p.pairs().iter().map(|(k, _)| *k).collect();
            assert_eq!(keys, [",", ".", "\\"], "{p:?}");
        }
        let m = |p: JaPreset| PunctMap::from_pairs(p.pairs());
        assert_eq!(m(JaPreset::TenMaru).map_char(','), "、");
        assert_eq!(m(JaPreset::CommaMaru).map_char(','), "，");
        assert_eq!(m(JaPreset::CommaMaru).map_char('.'), "。");
        assert_eq!(m(JaPreset::CommaDot).map_char('.'), "．");
        assert_eq!(m(JaPreset::Halfwidth).map_char(','), ",");
        assert_eq!(m(JaPreset::Halfwidth).map_char('.'), ".");
        // Nothing else is mapped.
        for c in "[](){}<>!?/@#$~:;".chars() {
            assert_eq!(m(JaPreset::CommaMaru).map_char(c), c.to_string());
        }
    }

    #[test]
    fn default_zh_pairs() {
        let m = PunctMap::zh_default();
        assert_eq!(m.map_char(','), "，");
        assert_eq!(m.map_char('.'), "。");
        assert_eq!(m.map_char('\\'), "、");
        // Everything else stays as typed; it is a conversion candidate.
        for c in "?!:;()[]<>~/a".chars() {
            assert_eq!(m.map_char(c), c.to_string(), "{c}");
        }
    }

    #[test]
    fn zh_quotes_preset_is_still_read() {
        assert_eq!(ZhPreset::parse("quotes").unwrap(), ZhPreset::Fullwidth);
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
    fn punctuation_keys() {
        assert!(is_punctuation_key("ja", ","));
        assert!(is_punctuation_key("zh", "."));
        assert!(is_punctuation_key("zh", "\\"));
        assert!(!is_punctuation_key("ja", "\\"));
        for k in ["[", "]", "(", "!", "/", "<", "~", "\"", "a"] {
            assert!(!is_punctuation_key("ja", k), "{k}");
            assert!(!is_punctuation_key("zh", k), "{k}");
        }
    }

    #[test]
    fn overlay_replaces_table_rules() {
        let mut t = KanaTable::gogyo();
        let m = PunctMap::from_pairs(&[(",", "，"), (".", "。")]);
        m.overlay_table(&mut t);
        assert_eq!(t.convert("ha,").to_string(), "か，");
        assert_eq!(t.convert("[ha]").to_string(), "[か]");
    }

    #[test]
    fn halfwidth_overlay_keeps_ascii() {
        let mut t = KanaTable::gogyo();
        PunctMap::from_pairs(JaPreset::Halfwidth.pairs()).overlay_table(&mut t);
        assert_eq!(t.convert("ha,.").to_string(), "か,.");
        assert_eq!(t.convert("[ha]").to_string(), "[か]");
        assert_eq!(t.convert("z/").to_string(), "・");
        // `-` is still ー in Japanese.
        assert_eq!(t.convert("ha-").to_string(), "かー");
    }

    #[test]
    fn overlay_neutralizes_old_bracket_rules_of_installed_tables() {
        // A copy of the table from before 0.8.0.
        let mut t = KanaTable::parse("[\t「\n]\t」\n~\t〜\nz[\t『\n").unwrap();
        PunctMap::ja_default().overlay_table(&mut t);
        assert_eq!(t.convert("[]~").to_string(), "[]~");
        assert_eq!(t.convert("z[").to_string(), "『");
        // A deliberate custom rule is kept.
        let mut t = KanaTable::parse("[\t『\n").unwrap();
        PunctMap::ja_default().overlay_table(&mut t);
        assert_eq!(t.convert("[").to_string(), "『");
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
    fn preset_parse_roundtrip() {
        for p in [
            JaPreset::TenMaru,
            JaPreset::CommaMaru,
            JaPreset::CommaDot,
            JaPreset::Halfwidth,
        ] {
            assert_eq!(JaPreset::parse(p.as_toml()).unwrap(), p);
        }
        for p in [ZhPreset::Fullwidth, ZhPreset::Halfwidth] {
            assert_eq!(ZhPreset::parse(p.as_toml()).unwrap(), p);
        }
        assert!(JaPreset::parse("nope").is_err());
        assert!(ZhPreset::parse("ten-maru").is_err());
    }

    #[test]
    fn full_width_then_half_width_for_pairs_and_marks() {
        for lang in [Language::Japanese, Language::Chinese] {
            let map = PunctMap::from_pairs(&[]);
            // `(` / `)`: full-width and half-width first, then the other
            // brackets.
            for (raw, wide) in [('(', "（"), (')', "）")] {
                let got = alts(lang, &map, raw);
                assert_eq!(
                    got[..2],
                    strs(&[wide, &raw.to_string()])[..],
                    "{lang:?} {raw}"
                );
                assert!(got.len() > 2, "{lang:?} {raw}");
                for g in &got {
                    let pair = if raw == '(' {
                        paired_closer(g)
                    } else {
                        paired_opener(g)
                    };
                    assert!(pair.is_some(), "{lang:?} {g}");
                }
            }
            for (raw, wide) in [
                ('!', "！"),
                ('?', "？"),
                (':', "："),
                (';', "；"),
                ('{', "｛"),
                ('}', "｝"),
                ('@', "＠"),
                ('#', "＃"),
                ('$', "＄"),
                ('%', "％"),
                ('&', "＆"),
                ('*', "＊"),
                ('+', "＋"),
                ('=', "＝"),
                ('^', "＾"),
                ('_', "＿"),
                ('|', "｜"),
                ('`', "｀"),
                ('-', "－"),
            ] {
                assert_eq!(
                    alts(lang, &map, raw),
                    strs(&[wide, &raw.to_string()]),
                    "{lang:?} {raw}"
                );
            }
        }
    }

    #[test]
    fn slash_adds_nakaguro() {
        let map = PunctMap::ja_default();
        for lang in [Language::Japanese, Language::Chinese] {
            assert_eq!(alts(lang, &map, '/'), strs(&["／", "・", "/"]));
        }
    }

    #[test]
    fn angle_brackets() {
        let ja = PunctMap::ja_default();
        let zh = PunctMap::zh_default();
        assert_eq!(
            alts(Language::Japanese, &ja, '<'),
            strs(&["＜", "〈", "《", "<"])
        );
        assert_eq!(
            alts(Language::Japanese, &ja, '>'),
            strs(&["＞", "〉", "》", ">"])
        );
        assert_eq!(
            alts(Language::Chinese, &zh, '<'),
            strs(&["《", "〈", "＜", "<"])
        );
        assert_eq!(
            alts(Language::Chinese, &zh, '>'),
            strs(&["》", "〉", "＞", ">"])
        );
    }

    #[test]
    fn japanese_square_brackets_start_with_kagi_kakko() {
        let map = PunctMap::ja_default();
        assert_eq!(
            alts(Language::Japanese, &map, '['),
            strs(&["「", "『", "【", "［", "["])
        );
        assert_eq!(
            alts(Language::Japanese, &map, ']'),
            strs(&["」", "』", "】", "］", "]"])
        );
    }

    #[test]
    fn chinese_square_brackets_keep_the_old_order() {
        let map = PunctMap::zh_default();
        let open = alts(Language::Chinese, &map, '[');
        assert_eq!(&open[..4], &strs(&["[", "《", "〈", "【"])[..]);
        assert!(open.contains(&"［".to_string()));
        let close = alts(Language::Chinese, &map, ']');
        assert_eq!(&close[..4], &strs(&["]", "》", "〉", "】"])[..]);
    }

    #[test]
    fn tilde_quotes_backslash() {
        let ja = PunctMap::ja_default();
        let zh = PunctMap::zh_default();
        assert_eq!(alts(Language::Japanese, &ja, '~'), strs(&["〜", "～", "~"]));
        assert_eq!(alts(Language::Chinese, &zh, '~'), strs(&["～", "〜", "~"]));
        assert_eq!(
            alts(Language::Japanese, &ja, '"'),
            strs(&["“", "”", "＂", "\""])
        );
        assert_eq!(
            alts(Language::Japanese, &ja, '\''),
            strs(&["‘", "’", "＇", "'"])
        );
        assert_eq!(
            alts(Language::Japanese, &ja, '\\'),
            strs(&["＼", "￥", "\\"])
        );
        // Chinese `\` is 、 by the punctuation map, and stays first.
        assert_eq!(
            alts(Language::Chinese, &zh, '\\'),
            strs(&["、", "＼", "\\"])
        );
        let half = PunctMap::from_pairs(ZhPreset::Halfwidth.pairs());
        assert_eq!(alts(Language::Chinese, &half, '\\'), strs(&["＼", "\\"]));
    }

    #[test]
    fn kuten_candidates_follow_the_map() {
        let map = PunctMap::ja_default();
        assert_eq!(
            alts(Language::Japanese, &map, ','),
            strs(&["、", "，", ","])
        );
        assert_eq!(
            alts(Language::Japanese, &map, '.'),
            strs(&["。", "．", "."])
        );
        let half = PunctMap::from_pairs(JaPreset::Halfwidth.pairs());
        assert_eq!(
            alts(Language::Japanese, &half, ','),
            strs(&[",", "、", "，"])
        );
        assert_eq!(
            alts(Language::Japanese, &half, '.'),
            strs(&[".", "。", "．"])
        );
    }

    #[test]
    fn kuten_candidates_cover_every_preset_and_custom() {
        let ja = |p: JaPreset| PunctMap::from_pairs(p.pairs());
        assert_eq!(
            alts(Language::Japanese, &ja(JaPreset::TenMaru), ','),
            strs(&["、", "，", ","])
        );
        assert_eq!(
            alts(Language::Japanese, &ja(JaPreset::TenMaru), '.'),
            strs(&["。", "．", "."])
        );
        assert_eq!(
            alts(Language::Japanese, &ja(JaPreset::CommaMaru), ','),
            strs(&["，", "、", ","])
        );
        assert_eq!(
            alts(Language::Japanese, &ja(JaPreset::CommaMaru), '.'),
            strs(&["。", "．", "."])
        );
        assert_eq!(
            alts(Language::Japanese, &ja(JaPreset::CommaDot), ','),
            strs(&["，", "、", ","])
        );
        assert_eq!(
            alts(Language::Japanese, &ja(JaPreset::CommaDot), '.'),
            strs(&["．", "。", "."])
        );
        assert_eq!(
            alts(Language::Japanese, &ja(JaPreset::Halfwidth), ','),
            strs(&[",", "、", "，"])
        );
        assert_eq!(
            alts(Language::Japanese, &ja(JaPreset::Halfwidth), '.'),
            strs(&[".", "。", "．"])
        );

        let zh_full = PunctMap::zh_default();
        assert_eq!(
            alts(Language::Chinese, &zh_full, ','),
            strs(&["，", "、", ","])
        );
        assert_eq!(
            alts(Language::Chinese, &zh_full, '.'),
            strs(&["。", "．", "."])
        );
        let zh_half = PunctMap::from_pairs(ZhPreset::Halfwidth.pairs());
        assert_eq!(
            alts(Language::Chinese, &zh_half, ','),
            strs(&[",", "，", "、"])
        );
        assert_eq!(
            alts(Language::Chinese, &zh_half, '.'),
            strs(&[".", "。", "．"])
        );

        let mut custom = BTreeMap::new();
        custom.insert(",".into(), "，".into());
        custom.insert(".".into(), "．".into());
        let over = PunctMap::build("ja", JaPreset::TenMaru.pairs(), &custom).unwrap();
        assert_eq!(
            alts(Language::Japanese, &over, ','),
            strs(&["，", "、", ","])
        );
        assert_eq!(
            alts(Language::Japanese, &over, '.'),
            strs(&["．", "。", "."])
        );

        custom.clear();
        custom.insert(",".into(), "、".into());
        let zh_over = PunctMap::build("zh", ZhPreset::Fullwidth.pairs(), &custom).unwrap();
        assert_eq!(
            alts(Language::Chinese, &zh_over, ','),
            strs(&["、", "，", ","])
        );
        assert_eq!(
            alts(Language::Chinese, &zh_over, '.'),
            strs(&["。", "．", "."])
        );
    }

    #[test]
    fn letters_and_digits_have_no_candidates() {
        let map = PunctMap::ja_default();
        for c in "az09AZ".chars() {
            assert!(alts(Language::Japanese, &map, c).is_empty());
        }
    }

    #[test]
    fn typed_punct_key_reverses_mapped_surfaces() {
        let map = PunctMap::ja_default();
        assert_eq!(typed_punct_key("「", &map), Some('['));
        assert_eq!(typed_punct_key("[", &map), Some('['));
        assert_eq!(typed_punct_key("（", &map), Some('('));
        assert_eq!(typed_punct_key("《", &map), Some('['));
        assert_eq!(typed_punct_key("、", &map), Some(','));
        assert_eq!(typed_punct_key(",", &map), Some(','));
        assert_eq!(typed_punct_key(".", &map), Some('.'));
        assert_eq!(typed_punct_key("。", &map), Some('.'));
        assert_eq!(typed_punct_key("，", &map), Some(','));
        assert_eq!(typed_punct_key("．", &map), Some('.'));
        assert_eq!(typed_punct_key("＄", &map), Some('$'));
        assert_eq!(typed_punct_key("／", &map), Some('/'));
        assert_eq!(typed_punct_key("“", &map), Some('"'));
        assert_eq!(typed_punct_key("@", &map), Some('@'));
        assert_eq!(typed_punct_key("あ", &map), None);
        let half = PunctMap::from_pairs(JaPreset::Halfwidth.pairs());
        assert_eq!(typed_punct_key(",", &half), Some(','));
        assert_eq!(typed_punct_key(".", &half), Some('.'));
        assert_eq!(typed_punct_key("、", &half), Some(','));
        assert_eq!(typed_punct_key("。", &half), Some('.'));
        assert_eq!(typed_punct_key("，", &half), Some(','));
        assert_eq!(typed_punct_key("．", &half), Some('.'));
        let zh = PunctMap::zh_default();
        assert_eq!(typed_punct_key("、", &zh), Some('\\'));
        assert_eq!(typed_punct_key("，", &zh), Some(','));
        assert_eq!(typed_punct_key(",", &zh), Some(','));
        assert_eq!(typed_punct_key(".", &zh), Some('.'));
        assert_eq!(paired_closer("《"), Some("》"));
        assert_eq!(paired_closer("「"), Some("」"));
        assert_eq!(paired_closer("｛"), Some("｝"));
        assert_eq!(paired_closer("＜"), Some("＞"));
    }

    #[test]
    fn learnable_symbols() {
        for c in "([{<!?/@#$%&*+=~^_|`:;'\"\\-".chars() {
            assert!(is_learnable_symbol(c), "{c}");
        }
        // Closers follow their opener; , . are the punctuation setting.
        for c in ")]}>,.a1".chars() {
            assert!(!is_learnable_symbol(c), "{c}");
        }
        assert_eq!(symbol_reading('['), "sym:[");
    }
}
