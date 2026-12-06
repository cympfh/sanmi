//! Smart conversion (Space): decides whether the typed keys read best as
//! Japanese, Chinese or English.
//!
//! The engine summarizes the keys as [`Features`] (how each language reads
//! them); [`classify`] is a pure function of those features, the language
//! used last and the `[smart_convert] mode_bias` setting, so it is tested
//! without dictionaries.
//!
//! Each language gets a score; the highest wins. The language used last
//! gets `mode_bias` on top, so sanmi keeps converting in that language
//! unless the keys clearly read as another one.
//!
//! - Japanese: only if the keys are clean kana under the configured table
//!   (nothing left over but a final `n`). Scored by how much of the
//!   reading the dictionary covers and how natural the best path is
//!   (cost per kana).
//! - Chinese: full pinyin syllables (or, much weaker, 简拼 abbreviations),
//!   scored the same way per syllable.
//! - English: the word's frequency in the English word list; capital
//!   letters are a strong sign of English (`Rust`, `GitHub`). Keys that
//!   read as neither Japanese nor Chinese are English.

use crate::layout::Language;

/// How the Japanese table and dictionary read the keys.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct JaFeatures {
    /// The keys become kana with nothing left over (a final `n` is ん).
    pub clean: bool,
    /// Kana units of the reading.
    pub units: usize,
    /// Dictionary words on the best path.
    pub words: usize,
    /// Kana no dictionary word covers.
    pub unknown_units: usize,
    /// Cost of the best path (dictionary units), `None` without a
    /// dictionary.
    pub cost: Option<i32>,
}

/// How the pinyin dictionary reads the keys.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ZhFeatures {
    /// Letters of the input.
    pub letters: usize,
    /// The fewest full pinyin syllables the letters split into, `None` if
    /// they do not split into full syllables (简拼 at best).
    pub syllables: Option<usize>,
    /// Dictionary words on the best path.
    pub words: usize,
    /// Letters no dictionary word covers.
    pub unknown_letters: usize,
    /// Sum of the word costs on the best path.
    pub cost: i64,
    /// Vowel letters (a e i o u v) of the input: 简拼 is (nearly) all
    /// initials.
    pub vowels: usize,
}

/// What the keys look like as English.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EnFeatures {
    /// ASCII letters typed.
    pub letters: usize,
    /// An upper-case letter was typed.
    pub upper: bool,
    /// Frequency of the (lower-case) word in the English list, if it is
    /// there.
    pub freq: Option<u64>,
    /// A registered English word of the user.
    pub registered: bool,
}

/// Everything [`classify`] looks at.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Features {
    /// `None`: no Japanese reading at all.
    pub ja: Option<JaFeatures>,
    /// `None`: no pinyin reading at all (or no Chinese dictionary).
    pub zh: Option<ZhFeatures>,
    pub en: EnFeatures,
}

/// Default of `[smart_convert] mode_bias`.
pub const DEFAULT_MODE_BIAS: f32 = 2.0;

/// Japanese score (higher reads more Japanese), `None` if the keys are not
/// Japanese at all.
pub fn japanese_score(f: &JaFeatures) -> Option<f32> {
    if !f.clean || f.units == 0 {
        return None;
    }
    let n = f.units as f32;
    let coverage = 1.0 - f.unknown_units as f32 / n;
    let mut s = BASE_SCORE - COVERAGE_WEIGHT * (1.0 - coverage);
    if let Some(cost) = f.cost {
        s -= cost_penalty(cost as f32 / n, JA_COST_OK, JA_COST_SCALE);
    }
    Some(s)
}

/// Chinese score, `None` if the keys are not pinyin at all.
pub fn chinese_score(f: &ZhFeatures) -> Option<f32> {
    if f.letters == 0 || f.words == 0 {
        return None;
    }
    let coverage = 1.0 - f.unknown_letters as f32 / f.letters as f32;
    let (syllables, abbreviated) = match f.syllables {
        Some(s) => (s.max(1) as f32, false),
        // 简拼 (`zg`, `nh`, `wabj`): about one letter per syllable, and
        // hardly any vowels. Anything else that is not full pinyin is not
        // Chinese.
        None if f.vowels <= MAX_ABBREVIATION_VOWELS && f.letters <= MAX_ABBREVIATION_LETTERS => {
            (f.letters as f32, true)
        }
        None => return None,
    };
    let mut s = BASE_SCORE - COVERAGE_WEIGHT * (1.0 - coverage);
    s -= cost_penalty(f.cost as f32 / syllables, ZH_COST_OK, ZH_COST_SCALE);
    if abbreviated {
        s -= ABBREVIATION_PENALTY;
    }
    Some(s)
}

/// English score.
pub fn english_score(f: &EnFeatures) -> f32 {
    let mut s = match f.freq {
        Some(freq) if freq > 0 => (1.2 * ((freq as f32).log10() - 4.0)).clamp(-1.0, 7.0),
        _ => -1.0,
    };
    if f.registered {
        s = s.max(5.0);
    }
    if f.upper {
        s += 6.0;
    }
    s
}

/// Score of a reading the dictionary covers completely and naturally.
const BASE_SCORE: f32 = 5.0;
/// Points lost when nothing is covered (passed through as typed).
const COVERAGE_WEIGHT: f32 = 8.0;
/// Cost per kana of the best path up to which a reading counts as natural.
/// Sentences are 1,000-1,700 (きょうはいいてんきですね 1,280), single
/// words up to about 2,100 (こんにちは, にはお); readings of other
/// languages' keys are dearer (にはおま for `nihaoma` 2,700, へっぉ for
/// `hello` 3,600, ←おんっぐお for `zhongguo` 4,150).
const JA_COST_OK: f32 = 1_700.0;
/// Cost per kana above that worth one point.
const JA_COST_SCALE: f32 = 250.0;
/// Cost per syllable (word costs only) up to which a pinyin reading counts
/// as natural: 你好, 中国, 谢谢 are 330-410, sentences 480-600; Japanese
/// keys read as pinyin 740-900 (`watashi`, `nihongo`, `arigatou`).
const ZH_COST_OK: f32 = 450.0;
const ZH_COST_SCALE: f32 = 120.0;
/// Most points the cost can take away.
const MAX_COST_PENALTY: f32 = 6.0;
/// 简拼 (`zg` for 中国) is far weaker evidence than full pinyin: it wins
/// over an unknown English word only with the mode bias of Chinese.
const ABBREVIATION_PENALTY: f32 = 6.5;
const MAX_ABBREVIATION_VOWELS: usize = 1;
const MAX_ABBREVIATION_LETTERS: usize = 8;

fn cost_penalty(per_unit: f32, ok: f32, scale: f32) -> f32 {
    ((per_unit - ok) / scale).clamp(0.0, MAX_COST_PENALTY)
}

/// The three scores (Japanese, Chinese, English), without the mode bias.
/// `None`: the language does not read the keys at all.
pub fn scores(f: &Features) -> [Option<f32>; 3] {
    [
        f.ja.as_ref().and_then(japanese_score),
        f.zh.as_ref().and_then(chinese_score),
        Some(english_score(&f.en)),
    ]
}

/// The language Space converts the keys as. `mode` is the language used
/// last; it gets `mode_bias` on top of its score (if it reads the keys at
/// all), and wins ties.
pub fn classify(f: &Features, mode: Language, mode_bias: f32) -> Language {
    const LANGS: [Language; 3] = [Language::Japanese, Language::Chinese, Language::English];
    // Digits and symbols only (`123`, `:)`): nothing to convert.
    if f.en.letters == 0 {
        return Language::English;
    }
    let s = scores(f);
    let mut best: Option<(f32, Language)> = None;
    // The mode first, so it wins ties.
    let order = std::iter::once(mode).chain(LANGS.into_iter().filter(|l| *l != mode));
    for lang in order {
        let i = LANGS
            .iter()
            .position(|l| *l == lang)
            .expect("known language");
        let Some(mut v) = s[i] else { continue };
        if lang == mode {
            v += mode_bias;
        }
        if best.is_none_or(|(b, _)| v > b) {
            best = Some((v, lang));
        }
    }
    best.map_or(Language::English, |(_, l)| l)
}

/// The fewest full pinyin syllables `letters` splits into (`'` forces a
/// boundary; other characters must not appear), `None` if it does not
/// split.
pub fn full_syllables(letters: &str, is_syllable: impl Fn(&str) -> bool) -> Option<usize> {
    let mut total = 0;
    for part in letters.split('\'') {
        if part.is_empty() {
            continue;
        }
        if !part.bytes().all(|b| b.is_ascii_lowercase()) {
            return None;
        }
        let n = part.len();
        let mut best = vec![usize::MAX; n + 1];
        best[0] = 0;
        for i in 0..n {
            if best[i] == usize::MAX {
                continue;
            }
            for j in i + 1..=(i + 6).min(n) {
                if is_syllable(&part[i..j]) && best[i] + 1 < best[j] {
                    best[j] = best[i] + 1;
                }
            }
        }
        if best[n] == usize::MAX {
            return None;
        }
        total += best[n];
    }
    (total > 0).then_some(total)
}
