//! Kana tables in the Google IME romaji table format, and the conversion
//! from a key sequence to a mixed kana/letter view.
//!
//! A table is a TSV file with one rule per line:
//! `input<TAB>output[<TAB>next]`. `next` is fed back as pending input after
//! the rule fires (used for `kk` -> `っ` + `k`). Both the bundled standard
//! romaji table and gogyo use this format; the engine has no special cases
//! for either.

use std::collections::{HashMap, HashSet};
use std::fmt;

/// One rule of a kana table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub output: String,
    pub next: String,
}

/// A kana table loaded from the Google IME romaji TSV format.
#[derive(Debug, Clone, Default)]
pub struct KanaTable {
    rules: HashMap<String, Rule>,
    /// Every proper prefix of every rule input.
    prefixes: HashSet<String>,
}

/// Error while parsing a table file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for TableError {}

/// The bundled gogyo table.
pub const GOGYO_TSV: &str = include_str!("../data/gogyo.txt");
/// The bundled standard romaji table (Google IME / MS-IME compatible).
pub const ROMAJI_TSV: &str = include_str!("../data/romaji.txt");

impl KanaTable {
    /// Parses a table. Empty lines and lines starting with `#` are ignored.
    /// Later rules with the same input override earlier ones.
    pub fn parse(tsv: &str) -> Result<Self, TableError> {
        let mut table = KanaTable::default();
        for (i, line) in tsv.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 2 || cols.len() > 3 || cols[0].is_empty() {
                return Err(TableError {
                    line: i + 1,
                    message: format!("expected 2 or 3 tab-separated columns, got {line:?}"),
                });
            }
            let next = cols.get(2).copied().unwrap_or("");
            table.insert(cols[0], cols[1], next);
        }
        Ok(table)
    }

    /// Adds (or replaces) one rule.
    pub fn insert(&mut self, input: &str, output: &str, next: &str) {
        let chars: Vec<char> = input.chars().collect();
        for n in 1..chars.len() {
            self.prefixes.insert(chars[..n].iter().collect());
        }
        self.rules.insert(
            input.to_string(),
            Rule {
                output: output.to_string(),
                next: next.to_string(),
            },
        );
    }

    /// The bundled gogyo table.
    pub fn gogyo() -> Self {
        Self::parse(GOGYO_TSV).expect("bundled gogyo table is valid")
    }

    /// The bundled standard romaji table.
    pub fn romaji() -> Self {
        Self::parse(ROMAJI_TSV).expect("bundled romaji table is valid")
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn rule(&self, input: &str) -> Option<&Rule> {
        self.rules.get(input)
    }

    /// True if `s` is a proper prefix of some rule input.
    pub fn is_prefix(&self, s: &str) -> bool {
        self.prefixes.contains(s)
    }

    /// Kana that the unfinished key string `keys` can stand for, used as a
    /// wildcard by the converter: the output of the rule `keys` itself (if
    /// any) plus every rule `keys` + one more key (the "row"). Only outputs
    /// made of kana are returned. For gogyo `h` this is か行 (か き く け こ
    /// きゃ ...); for romaji `n` it is ん plus な行.
    pub fn reading_options(&self, keys: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |s: &str| {
            if is_kana_str(s) && !out.iter().any(|o| o == s) {
                out.push(s.to_string());
            }
        };
        if let Some(r) = self.rules.get(keys) {
            if r.next.is_empty() {
                push(&r.output);
            }
        }
        let n = keys.chars().count();
        let mut row: Vec<(&String, &Rule)> = self
            .rules
            .iter()
            .filter(|(k, r)| r.next.is_empty() && k.starts_with(keys) && k.chars().count() == n + 1)
            .collect();
        row.sort_by(|a, b| a.0.cmp(b.0));
        for (_, r) in row {
            push(&r.output);
        }
        out
    }

    /// Converts a key sequence into a [`KanaView`].
    ///
    /// The trailing keys that may still grow into a longer rule stay as
    /// [`KanaPiece::Pending`]. Keys that no rule covers are kept as
    /// [`KanaPiece::Literal`].
    pub fn convert(&self, keys: &str) -> KanaView {
        let mut view = KanaView::default();
        let mut pending: Vec<char> = Vec::new();
        for c in keys.chars() {
            pending.push(c);
            self.drain(&mut pending, &mut view, false);
        }
        if !pending.is_empty() {
            view.pieces
                .push(KanaPiece::Pending(pending.iter().collect()));
        }
        view
    }

    /// Like [`convert`](Self::convert), but resolves the pending tail as if
    /// input ended (e.g. a trailing `n` becomes `ん` in the romaji table).
    pub fn convert_finished(&self, keys: &str) -> KanaView {
        let mut view = KanaView::default();
        let mut pending: Vec<char> = Vec::new();
        for c in keys.chars() {
            pending.push(c);
            self.drain(&mut pending, &mut view, false);
        }
        self.drain(&mut pending, &mut view, true);
        view
    }

    /// Resolves as much of `pending` as possible. With `finish`, resolves all
    /// of it.
    fn drain(&self, pending: &mut Vec<char>, view: &mut KanaView, finish: bool) {
        // Each step consumes at least one key, so this terminates; the guard
        // protects against tables whose `next` regrows the input.
        let mut guard = 0;
        while !pending.is_empty() && guard < 256 {
            guard += 1;
            let s: String = pending.iter().collect();
            if !finish && self.is_prefix(&s) {
                return; // wait for more keys
            }
            if let Some(rule) = self.rules.get(&s) {
                view.push_kana(&rule.output);
                let next: Vec<char> = rule.next.chars().collect();
                if next == *pending {
                    // A self-feeding rule would loop forever; drop it.
                    pending.clear();
                } else {
                    *pending = next;
                }
                continue;
            }
            // No rule for the whole pending string: fire the longest rule
            // that matches a prefix, or emit the first key as a literal.
            let mut fired = false;
            for n in (1..pending.len()).rev() {
                let head: String = pending[..n].iter().collect();
                if let Some(rule) = self.rules.get(&head) {
                    view.push_kana(&rule.output);
                    let mut rest: Vec<char> = rule.next.chars().collect();
                    rest.extend_from_slice(&pending[n..]);
                    *pending = rest;
                    fired = true;
                    break;
                }
            }
            if !fired {
                let c = pending.remove(0);
                view.pieces.push(KanaPiece::Literal(c));
            }
        }
    }
}

/// True if `s` is non-empty and consists of hiragana (and ー).
pub fn is_kana_str(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| ('\u{3041}'..='\u{309f}').contains(&c) || c == 'ー')
}

/// Hiragana -> katakana.
pub fn to_katakana(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{3041}'..='\u{3096}' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Hiragana and full-width katakana to half-width katakana (voiced marks
/// become separate ﾞ / ﾟ). Other characters are kept.
pub fn to_halfwidth_katakana(s: &str) -> String {
    const BASE: &[(char, char)] = &[
        ('ア', 'ｱ'),
        ('ァ', 'ｧ'),
        ('イ', 'ｲ'),
        ('ィ', 'ｨ'),
        ('ウ', 'ｳ'),
        ('ゥ', 'ｩ'),
        ('エ', 'ｴ'),
        ('ェ', 'ｪ'),
        ('オ', 'ｵ'),
        ('ォ', 'ｫ'),
        ('カ', 'ｶ'),
        ('キ', 'ｷ'),
        ('ク', 'ｸ'),
        ('ケ', 'ｹ'),
        ('コ', 'ｺ'),
        ('サ', 'ｻ'),
        ('シ', 'ｼ'),
        ('ス', 'ｽ'),
        ('セ', 'ｾ'),
        ('ソ', 'ｿ'),
        ('タ', 'ﾀ'),
        ('チ', 'ﾁ'),
        ('ツ', 'ﾂ'),
        ('ッ', 'ｯ'),
        ('テ', 'ﾃ'),
        ('ト', 'ﾄ'),
        ('ナ', 'ﾅ'),
        ('ニ', 'ﾆ'),
        ('ヌ', 'ﾇ'),
        ('ネ', 'ﾈ'),
        ('ノ', 'ﾉ'),
        ('ハ', 'ﾊ'),
        ('ヒ', 'ﾋ'),
        ('フ', 'ﾌ'),
        ('ヘ', 'ﾍ'),
        ('ホ', 'ﾎ'),
        ('マ', 'ﾏ'),
        ('ミ', 'ﾐ'),
        ('ム', 'ﾑ'),
        ('メ', 'ﾒ'),
        ('モ', 'ﾓ'),
        ('ヤ', 'ﾔ'),
        ('ャ', 'ｬ'),
        ('ユ', 'ﾕ'),
        ('ュ', 'ｭ'),
        ('ヨ', 'ﾖ'),
        ('ョ', 'ｮ'),
        ('ラ', 'ﾗ'),
        ('リ', 'ﾘ'),
        ('ル', 'ﾙ'),
        ('レ', 'ﾚ'),
        ('ロ', 'ﾛ'),
        ('ワ', 'ﾜ'),
        ('ヲ', 'ｦ'),
        ('ン', 'ﾝ'),
        ('ー', 'ｰ'),
        ('・', '･'),
        ('「', '｢'),
        ('」', '｣'),
        ('。', '｡'),
        ('、', '､'),
        ('゛', 'ﾞ'),
        ('゜', 'ﾟ'),
    ];
    let half = |c: char| BASE.iter().find(|(f, _)| *f == c).map(|(_, h)| *h);
    let mut out = String::new();
    for c in to_katakana(s).chars() {
        if let Some(h) = half(c) {
            out.push(h);
            continue;
        }
        if c == 'ヴ' {
            out.push_str("ｳﾞ");
            continue;
        }
        let u = c as u32;
        // Voiced (ガ = カ + 1) and semi-voiced (パ = ハ + 2) katakana.
        let voiced = "ガギグゲゴザジズゼゾダヂヅデドバビブベボ".contains(c);
        let semi = "パピプペポ".contains(c);
        let base = if voiced {
            char::from_u32(u - 1).and_then(half)
        } else if semi {
            char::from_u32(u - 2).and_then(half)
        } else {
            None
        };
        match base {
            Some(b) => {
                out.push(b);
                out.push(if voiced { 'ﾞ' } else { 'ﾟ' });
            }
            None => out.push(c),
        }
    }
    out
}

/// One piece of the Japanese view of a composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KanaPiece {
    /// Output of table rules (kana or symbols such as `ー` `「`).
    Kana(String),
    /// A key that no rule covers; shown as is.
    Literal(char),
    /// Trailing keys that may still complete a rule. A later converter treats
    /// these as wildcards (e.g. a consonant key standing for a whole row).
    Pending(String),
}

/// The Japanese view of a key sequence: a mix of kana, literal keys and a
/// pending tail. The raw keys remain the source of truth; this view is always
/// recomputed from them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KanaView {
    pub pieces: Vec<KanaPiece>,
}

impl KanaView {
    fn push_kana(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if let Some(KanaPiece::Kana(last)) = self.pieces.last_mut() {
            last.push_str(s);
        } else {
            self.pieces.push(KanaPiece::Kana(s.to_string()));
        }
    }

    /// The pending tail, if any.
    pub fn pending(&self) -> Option<&str> {
        match self.pieces.last() {
            Some(KanaPiece::Pending(p)) => Some(p),
            _ => None,
        }
    }
}

impl fmt::Display for KanaView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for p in &self.pieces {
            match p {
                KanaPiece::Kana(s) | KanaPiece::Pending(s) => f.write_str(s)?,
                KanaPiece::Literal(c) => write!(f, "{c}")?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halfwidth_katakana() {
        assert_eq!(to_halfwidth_katakana("がっこうパンヴィkー"), "ｶﾞｯｺｳﾊﾟﾝｳﾞｨkｰ");
        assert_eq!(to_halfwidth_katakana("カナ。"), "ｶﾅ｡");
    }

    fn gogyo(keys: &str) -> String {
        KanaTable::gogyo().convert(keys).to_string()
    }

    fn gogyo_fin(keys: &str) -> String {
        KanaTable::gogyo().convert_finished(keys).to_string()
    }

    fn romaji(keys: &str) -> String {
        KanaTable::romaji().convert(keys).to_string()
    }

    fn romaji_fin(keys: &str) -> String {
        KanaTable::romaji().convert_finished(keys).to_string()
    }

    #[test]
    fn parse_rejects_bad_lines() {
        assert!(KanaTable::parse("a").is_err());
        assert!(KanaTable::parse("a\tb\tc\td").is_err());
        let t = KanaTable::parse("# comment\n\nka\tか\r\n").unwrap();
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn bundled_tables_parse() {
        assert!(KanaTable::gogyo().len() > 200);
        assert!(KanaTable::romaji().len() > 200);
    }

    #[test]
    fn gogyo_vowels_and_rows() {
        assert_eq!(gogyo("asdfg"), "あいうえお");
        assert_eq!(gogyo("hahshdhfhg"), "かきくけこ");
        assert_eq!(gogyo("ya"), "が");
        assert_eq!(gogyo(";a"), "は");
    }

    #[test]
    fn gogyo_pending_consonants_stay_as_letters() {
        // `h` alone is a prefix (か行), so it stays pending.
        let v = KanaTable::gogyo().convert("ah");
        assert_eq!(v.to_string(), "あh");
        assert_eq!(v.pending(), Some("h"));
        // `kl` is the prefix of ま行.
        assert_eq!(gogyo("kl"), "kl");
        assert_eq!(gogyo("kla"), "ま");
        assert_eq!(gogyo("ka"), "た");
    }

    #[test]
    fn gogyo_symbols_emit_directly() {
        assert_eq!(gogyo("-"), "ー");
        assert_eq!(gogyo("[ha]"), "「か」");
    }

    #[test]
    fn gogyo_sokuon_with_next() {
        // `xk` -> っ, then `k` stays and combines with the next vowel.
        assert_eq!(gogyo("xka"), "った");
        assert_eq!(gogyo("xkd"), "っ");
    }

    #[test]
    fn gogyo_longer_rules_win() {
        assert_eq!(gogyo("hq"), "hq"); // may become hqq
        assert_eq!(gogyo_fin("hq"), "きゃ");
        assert_eq!(gogyo("hqq"), "きゃあ");
        assert_eq!(gogyo("hqa"), "きゃあ");
    }

    #[test]
    fn gogyo_mixed_letters_and_kana() {
        let v = KanaTable::gogyo().convert("hahk");
        assert_eq!(
            v.pieces,
            vec![
                KanaPiece::Kana("か".into()),
                KanaPiece::Literal('h'),
                KanaPiece::Pending("k".into())
            ]
        );
        assert_eq!(v.to_string(), "かhk");
    }

    #[test]
    fn unknown_keys_are_literals() {
        assert_eq!(gogyo("A1"), "A1");
        assert_eq!(romaji("Q"), "Q");
    }

    #[test]
    fn romaji_basic() {
        assert_eq!(romaji("konnnichiha"), "こんにちは");
        assert_eq!(romaji("aiueo"), "あいうえお");
        assert_eq!(romaji("shinbun"), "しんぶn");
        assert_eq!(romaji_fin("shinbun"), "しんぶん");
    }

    #[test]
    fn romaji_n_variants() {
        assert_eq!(romaji("nn"), "ん");
        assert_eq!(romaji("n'"), "ん");
        // Like Google IME, `nn` is ん, so な after ん needs three n.
        assert_eq!(romaji("kanna"), "かんあ");
        assert_eq!(romaji("kannna"), "かんな");
        assert_eq!(romaji("kan'i"), "かんい");
        assert_eq!(romaji("kani"), "かに");
        assert_eq!(romaji("nk"), "んk");
    }

    #[test]
    fn romaji_sokuon() {
        assert_eq!(romaji("kitte"), "きって");
        assert_eq!(romaji("zassi"), "ざっし");
        assert_eq!(romaji("matcha"), "まっちゃ");
        assert_eq!(romaji("xtu"), "っ");
        assert_eq!(romaji("ltu"), "っ");
        assert_eq!(romaji("ltsu"), "っ");
    }

    #[test]
    fn romaji_youon_and_variants() {
        assert_eq!(romaji("kyouto"), "きょうと");
        assert_eq!(romaji("shasin"), "しゃしn");
        assert_eq!(romaji("tyotto"), "ちょっと");
        assert_eq!(romaji("fairu"), "ふぁいる");
        assert_eq!(romaji("thi"), "てぃ");
        assert_eq!(romaji("wo"), "を");
        assert_eq!(romaji("xa"), "ぁ");
        assert_eq!(romaji("la"), "ぁ");
    }

    #[test]
    fn romaji_symbols() {
        assert_eq!(romaji("ra-men"), "らーめn");
        assert_eq!(romaji("[a],."), "「あ」、。");
        assert_eq!(romaji("z/"), "・");
    }

    #[test]
    fn reading_options_rows() {
        let g = KanaTable::gogyo();
        let h = g.reading_options("h");
        for k in ["か", "き", "く", "け", "こ"] {
            assert!(h.contains(&k.to_string()));
        }
        assert!(h.contains(&"きゃ".to_string()));
        // `kl` is ま行; `k` alone is た行.
        assert!(g.reading_options("kl").contains(&"ま".to_string()));
        assert!(g.reading_options("k").contains(&"た".to_string()));
        assert!(!g.reading_options("k").contains(&"ま".to_string()));
        // voiced rows are distinct keys
        assert!(g.reading_options("y").contains(&"が".to_string()));
        assert!(!g.reading_options("h").contains(&"が".to_string()));
        let r = KanaTable::romaji();
        let n = r.reading_options("n");
        assert_eq!(n[0], "ん");
        assert!(n.contains(&"な".to_string()));
        assert!(r.reading_options("1").is_empty());
    }

    #[test]
    fn katakana() {
        assert_eq!(to_katakana("かんじー"), "カンジー");
    }

    #[test]
    fn next_column_loop_is_guarded() {
        let t = KanaTable::parse("a\t\ta\n").unwrap();
        assert_eq!(t.convert_finished("a").to_string(), "");
    }
}
