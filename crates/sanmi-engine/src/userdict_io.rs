//! Export and import of the user dictionary.
//!
//! The export is ONE file in the [`cympfh/sanmi-dict`](https://github.com/cympfh/sanmi-dict)
//! `words.tsv` format, so a written file can be pasted or merged into that
//! repository as it is:
//!
//! ```text
//! 言語<TAB>読み<TAB>表記[<TAB>コスト[<TAB>メモ]]
//! ```
//!
//! - `言語` is `ja`, `zh` or `en`;
//! - the reading is hiragana (`ja`), toneless pinyin in lowercase letters
//!   without spaces (`zh`), or the typed keys in lowercase (`en`);
//! - sorted by `(言語, 読み, 表記)`, UTF-8 (no BOM), LF; `#` lines are
//!   comments.
//!
//! The cost column is omitted, so sanmi-dict treats the word as cost 5000
//! (its default). Japanese readings written in katakana are turned into
//! hiragana first.
//!
//! Import autodetects:
//! - this format (comments, optional cost / memo)
//! - the previous Japanese-only `words.tsv` (`読み TAB 表記 [TAB コスト [TAB メモ]]`)
//! - sanmi's own `user_dict.tsv` (`sanmi-user-dict\t1`)
//! - the language-tagged lines of the old `<name>.other.tsv` export
//!   (`z` / `e` TAB reading TAB word)
//! - Google 日本語入力 / Mozc TSV (`読み TAB 単語 TAB 品詞 [TAB コメント]`)
//! - MS-IME dictionary export (often UTF-16LE with a BOM; same columns,
//!   sometimes a `!Microsoft IME...` header)
//!
//! Exact `(language, reading, word)` duplicates are skipped (English
//! readings compare in lowercase). Katakana readings (full-width or
//! half-width) become hiragana.

use crate::kana::to_hiragana;
use crate::layout::Language;
use crate::learn::now_secs;
use crate::userdict::{self, Entries};

/// Default cost that sanmi-dict applies when the cost column is omitted.
pub const DEFAULT_COST: i16 = 5_000;

/// One imported or exported word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub lang: Language,
    pub reading: String,
    pub word: String,
}

/// The export: one file for all languages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    /// The whole file (header comments + sorted lines).
    pub text: String,
    /// Data lines only (no comments), for the clipboard or appending.
    pub lines: String,
    pub ja_count: usize,
    pub zh_count: usize,
    pub en_count: usize,
    /// Entries that cannot be written in the sanmi-dict format (a Japanese
    /// reading that is not kana, an English reading with spaces, ...).
    pub skipped: usize,
}

impl Export {
    pub fn count(&self) -> usize {
        self.ja_count + self.zh_count + self.en_count
    }

    /// `3 語 (日本語 2, 中国語 1, 英語 0)` for the settings screen.
    pub fn counts_ja(&self) -> String {
        format!(
            "{} 語 (日本語 {}, 中国語 {}, 英語 {})",
            self.count(),
            self.ja_count,
            self.zh_count,
            self.en_count
        )
    }
}

/// Counts from an import (good lines applied or prepared).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    pub skipped: usize,
    pub errors: usize,
    /// A few sample notes (bad lines, and similar).
    pub notes: Vec<String>,
}

impl ImportReport {
    fn note(&mut self, s: String) {
        if self.notes.len() < 8 {
            self.notes.push(s);
        }
    }

    /// Short Japanese summary for the settings screen.
    pub fn summary_ja(&self) -> String {
        let mut s = format!("{} 語を追加しました", self.added);
        let mut extra = Vec::new();
        if self.skipped > 0 {
            extra.push(format!("{} 語は既にありました", self.skipped));
        }
        if self.errors > 0 {
            extra.push(format!("{} 行は読み込めませんでした", self.errors));
        }
        if !extra.is_empty() {
            s.push_str(" (");
            s.push_str(&extra.join(", "));
            s.push(')');
        }
        s.push('.');
        if !self.notes.is_empty() {
            s.push(' ');
            s.push_str(&self.notes.join(" / "));
        }
        s
    }
}

/// True if `s` is a non-empty sanmi-dict reading (hiragana and `ー`).
pub fn is_dict_hiragana(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| ('\u{3041}'..='\u{3096}').contains(&c) || c == 'ー')
}

/// Turns a Japanese reading into sanmi-dict hiragana, if possible.
pub fn ja_reading_for_dict(reading: &str) -> Option<String> {
    let h = to_hiragana(reading.trim());
    is_dict_hiragana(&h).then_some(h)
}

/// The sanmi-dict language code.
pub fn lang_code(lang: Language) -> &'static str {
    match lang {
        Language::Japanese => "ja",
        Language::Chinese => "zh",
        Language::English => "en",
    }
}

fn from_code(s: &str) -> Option<Language> {
    match s {
        "ja" => Some(Language::Japanese),
        "zh" => Some(Language::Chinese),
        "en" => Some(Language::English),
        _ => None,
    }
}

/// The single-letter tags of sanmi's own files and the old `.other.tsv`.
fn from_tag(s: &str) -> Option<Language> {
    match s {
        "j" => Some(Language::Japanese),
        "z" => Some(Language::Chinese),
        "e" => Some(Language::English),
        _ => None,
    }
}

/// The reading as sanmi-dict writes it, or `None` if it cannot be.
fn reading_for_dict(lang: Language, reading: &str) -> Option<String> {
    match lang {
        Language::Japanese => ja_reading_for_dict(reading),
        Language::Chinese => {
            let r = userdict::normalize_reading(lang, reading);
            (!r.is_empty()).then_some(r)
        }
        Language::English => {
            let r = reading.trim().to_lowercase();
            let ok = !r.is_empty()
                && r.chars().count() <= 64
                && !r.chars().any(|c| c.is_whitespace() || c.is_control());
            ok.then_some(r)
        }
    }
}

/// Builds the export from the current user dictionary.
pub fn export_from_entries(entries: &Entries) -> Export {
    let mut rows: Vec<(&'static str, String, String)> = Vec::new();
    let mut skipped = 0;
    for e in entries.iter() {
        match reading_for_dict(e.lang, &e.reading) {
            Some(r) if e.word == e.word.trim() => rows.push((lang_code(e.lang), r, e.word.clone())),
            _ => skipped += 1,
        }
    }
    rows.sort();
    rows.dedup();

    let count = |code: &str| rows.iter().filter(|r| r.0 == code).count();
    let (ja_count, zh_count, en_count) = (count("ja"), count("zh"), count("en"));
    let mut lines = String::new();
    for (lang, r, w) in &rows {
        lines.push_str(&format!("{lang}\t{r}\t{w}\n"));
    }
    let mut text = format!(
        "# sanmi ユーザー辞書からの書き出し.\n\
         # 形式は sanmi-dict の words.tsv と同じ: 言語 TAB 読み TAB 表記 [TAB コスト [TAB メモ]]\n\
         # 言語は ja / zh / en. 読みは ja: ひらがな, zh: 声調なしのピンヌン(小文字, 空白なし), en: 打つキー(小文字).\n\
         # コストは書いていないので, sanmi-dict に足すと {DEFAULT_COST} になる.\n",
    );
    text.push_str(&lines);
    Export {
        text,
        lines,
        ja_count,
        zh_count,
        en_count,
        skipped,
    }
}

/// Writes `text` as UTF-8 (no BOM) with LF newlines.
pub fn write_lf(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    std::fs::write(path, text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Decodes bytes that may be UTF-8, UTF-8 with BOM, or UTF-16 (LE/BE, with
/// or without a BOM). MS-IME often writes UTF-16LE with a BOM.
pub fn decode_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Ok(String::new());
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return utf16(bytes, false).ok_or_else(|| "UTF-16LE として読めません".into());
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return utf16(bytes, true).ok_or_else(|| "UTF-16BE として読めません".into());
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(bytes[3..].to_vec()).map_err(|_| "UTF-8 として読めません".into());
    }
    if looks_like_utf16_le(bytes) {
        if let Some(s) = utf16(bytes, false) {
            return Ok(s);
        }
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| "UTF-8 として読めません".into())
}

fn utf16(bytes: &[u8], big: bool) -> Option<String> {
    let start = if bytes.len() >= 2
        && ((bytes[0] == 0xFF && bytes[1] == 0xFE) || (bytes[0] == 0xFE && bytes[1] == 0xFF))
    {
        2
    } else {
        0
    };
    let rest = &bytes[start..];
    if rest.is_empty() {
        return Some(String::new());
    }
    let mut units = Vec::with_capacity(rest.len() / 2);
    for chunk in rest.chunks(2) {
        if chunk.len() != 2 {
            break;
        }
        let u = if big {
            u16::from_be_bytes([chunk[0], chunk[1]])
        } else {
            u16::from_le_bytes([chunk[0], chunk[1]])
        };
        units.push(u);
    }
    String::from_utf16(&units).ok()
}

fn looks_like_utf16_le(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return false;
    }
    // Many NULs on odd positions (ASCII stored as UTF-16LE).
    let nuls = bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    nuls * 2 >= bytes.len() / 2
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Native,
    /// `ja|zh|en TAB reading TAB word [TAB cost [TAB memo]]`.
    SanmiDictLangs,
    /// `z|e TAB reading TAB word` (the old `.other.tsv`).
    LangTagged,
    /// The previous Japanese-only `words.tsv`.
    SanmiDict,
    Ime,
}

fn is_comment_or_blank(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

fn is_ime_header(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('!')
        || t.starts_with('！')
        || t.starts_with("Microsoft IME")
        || t.starts_with("＠＠＠＠")
        || t.eq_ignore_ascii_case("reading\tword\tpos")
}

fn is_ime_header_row(cols: &[&str]) -> bool {
    if cols.len() < 2 {
        return false;
    }
    matches!(cols[0], "読み" | "よみ" | "読み仮名" | "Reading")
        && matches!(cols[1], "単語" | "語句" | "表記" | "Word")
}

fn looks_like_pos(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() {
        return false;
    }
    // A sanmi-dict cost is a number 0..32767. Everything else in the third
    // column of an IME export is a part-of-speech name.
    if s.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    true
}

fn detect_format(text: &str) -> Format {
    let mut lines = text.lines().map(|l| l.trim_end_matches('\r'));
    if let Some(first) = lines.next() {
        if first.trim_end() == "sanmi-user-dict\t1" || first.trim_end() == "sanmi-user-dict" {
            return Format::Native;
        }
    }
    let mut langs = 0;
    let mut lang = 0;
    let mut ime = 0;
    let mut dict = 0;
    let mut n = 0;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if is_comment_or_blank(line) || is_ime_header(line) {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 2 {
            continue;
        }
        n += 1;
        if from_code(cols[0]).is_some() && cols.len() >= 3 {
            langs += 1;
            continue;
        }
        if from_tag(cols[0]).is_some() && cols.len() >= 3 {
            lang += 1;
            continue;
        }
        if cols.len() >= 3 && looks_like_pos(cols[2]) {
            ime += 1;
        } else {
            dict += 1;
        }
    }
    if n == 0 {
        return Format::SanmiDict;
    }
    if langs * 2 >= n {
        return Format::SanmiDictLangs;
    }
    if lang * 2 >= n {
        return Format::LangTagged;
    }
    if ime > dict {
        Format::Ime
    } else {
        Format::SanmiDict
    }
}

/// Parses an import file (any supported format) into words and a report of
/// unreadable lines. Does not yet merge them into the dictionary.
pub fn parse_import(bytes: &[u8]) -> Result<(Vec<Transfer>, ImportReport), String> {
    let text = decode_text(bytes)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let fmt = detect_format(text);
    let mut out = Vec::new();
    let mut report = ImportReport::default();
    if fmt == Format::Native {
        match Entries::from_text(text) {
            Some(d) => {
                for e in d.iter() {
                    push_transfer(&mut out, &mut report, e.lang, &e.reading, &e.word, 0);
                }
            }
            None => return Err("sanmi のユーザー辞書として読めません".into()),
        }
        return Ok((out, report));
    }
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if is_comment_or_blank(line) || is_ime_header(line) {
            continue;
        }
        let n = i + 1;
        let cols: Vec<&str> = line.split('\t').collect();
        if is_ime_header_row(&cols) {
            continue;
        }
        let parsed = match fmt {
            Format::Native => unreachable!(),
            Format::SanmiDictLangs => parse_sanmi_dict_langs(&cols),
            Format::LangTagged => parse_lang_tagged(&cols),
            Format::SanmiDict => parse_sanmi_dict(&cols),
            Format::Ime => parse_ime(&cols),
        };
        match parsed {
            Ok((lang, reading, word)) => {
                push_transfer(&mut out, &mut report, lang, &reading, &word, n);
            }
            Err(msg) => {
                report.errors += 1;
                report.note(format!("{n} 行目: {msg}"));
            }
        }
    }
    Ok((out, report))
}

fn parse_lang_tagged(cols: &[&str]) -> Result<(Language, String, String), String> {
    if cols.len() < 3 {
        return Err("言語 TAB 読み TAB 表記 の形にしてください".into());
    }
    let lang = from_tag(cols[0]).ok_or_else(|| format!("言語がわかりません: {}", cols[0]))?;
    Ok((lang, cols[1].to_string(), cols[2].to_string()))
}

fn check_cost(cost: &str) -> Result<(), String> {
    let cost = cost.trim();
    if cost.is_empty() {
        return Ok(());
    }
    match cost.parse::<i16>() {
        Ok(c) if c >= 0 => Ok(()),
        _ => Err(format!(
            "コストは 0 から 32767 の整数にしてください: {cost}"
        )),
    }
}

fn parse_sanmi_dict_langs(cols: &[&str]) -> Result<(Language, String, String), String> {
    if cols.len() < 3 || cols.len() > 5 {
        return Err("言語 TAB 読み TAB 表記 [TAB コスト [TAB メモ]] の形にしてください".into());
    }
    let lang =
        from_code(cols[0]).ok_or_else(|| format!("言語は ja / zh / en です: {}", cols[0]))?;
    if cols.len() >= 4 {
        check_cost(cols[3])?;
    }
    Ok((lang, cols[1].to_string(), cols[2].to_string()))
}

fn parse_sanmi_dict(cols: &[&str]) -> Result<(Language, String, String), String> {
    if cols.len() < 2 || cols.len() > 4 {
        return Err("読み TAB 表記 [TAB コスト [TAB メモ]] の形にしてください".into());
    }
    if cols.len() >= 3 {
        check_cost(cols[2])?;
    }
    Ok((Language::Japanese, cols[0].to_string(), cols[1].to_string()))
}

fn parse_ime(cols: &[&str]) -> Result<(Language, String, String), String> {
    if cols.len() < 2 {
        return Err("読み TAB 単語 の形にしてください".into());
    }
    Ok((Language::Japanese, cols[0].to_string(), cols[1].to_string()))
}

fn push_transfer(
    out: &mut Vec<Transfer>,
    report: &mut ImportReport,
    lang: Language,
    reading: &str,
    word: &str,
    line: usize,
) {
    let word = word.trim();
    let reading = reading.trim();
    if word.is_empty() {
        report.errors += 1;
        report.note(format_line(line, "表記が空です"));
        return;
    }
    let reading = match lang {
        Language::Japanese => match ja_reading_for_dict(reading) {
            Some(r) => r,
            None => {
                report.errors += 1;
                report.note(format_line(
                    line,
                    &format!("読みはひらがなにしてください: {reading}"),
                ));
                return;
            }
        },
        Language::Chinese => reading
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_lowercase())
            .collect(),
        Language::English => reading.to_lowercase(),
    };
    if !userdict::storable(lang, &userdict::normalize_reading(lang, &reading), word) {
        report.errors += 1;
        report.note(format_line(line, "読みか表記が登録できません"));
        return;
    }
    // Keep the first occurrence of a (lang, reading, word) in this file.
    if out
        .iter()
        .any(|t| t.lang == lang && t.reading == reading && t.word == word)
    {
        return;
    }
    out.push(Transfer {
        lang,
        reading,
        word: word.to_string(),
    });
}

fn format_line(line: usize, msg: &str) -> String {
    if line == 0 {
        msg.to_string()
    } else {
        format!("{line} 行目: {msg}")
    }
}

/// Applies parsed words to an in-memory dictionary. Duplicates already in
/// `entries` are skipped (the existing registration time is kept).
pub fn merge_import(
    entries: &mut Entries,
    words: &[Transfer],
    now: u64,
    report: &mut ImportReport,
) {
    for w in words {
        let known = match w.lang {
            // English readings are keys typed in any case.
            Language::English => entries.iter().any(|e| {
                e.lang == w.lang && e.reading.to_lowercase() == w.reading && e.word == w.word
            }),
            _ => entries.contains(w.lang, &w.reading, &w.word),
        };
        if known {
            report.skipped += 1;
            continue;
        }
        if entries.add(w.lang, &w.reading, &w.word, now) {
            report.added += 1;
        } else {
            report.errors += 1;
            report.note(format!("登録できません: {}\t{}", w.reading, w.word));
        }
    }
}

/// Reads `bytes`, merges new words into the user-dictionary file, and
/// returns the report. `None` if the file could not be locked or written.
pub fn import_into_file(
    path: &std::path::Path,
    bytes: &[u8],
) -> Result<Option<ImportReport>, String> {
    let (words, mut report) = parse_import(bytes)?;
    let now = now_secs();
    let written = userdict::update_file(path, |d| {
        merge_import(d, &words, now, &mut report);
    });
    Ok(written.map(|_| report))
}

/// Applies an in-memory export/import round-trip helper used by tests.
pub fn import_into_entries(
    entries: &mut Entries,
    bytes: &[u8],
    now: u64,
) -> Result<ImportReport, String> {
    let (words, mut report) = parse_import(bytes)?;
    merge_import(entries, &words, now, &mut report);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::userdict::Entries;
    use Language::{Chinese, English, Japanese};

    fn entries(rows: &[(Language, &str, &str)]) -> Entries {
        let mut d = Entries::default();
        for (i, (lang, r, w)) in rows.iter().enumerate() {
            assert!(d.add(*lang, r, w, 1_700_000_000 + i as u64));
        }
        d
    }

    #[test]
    fn export_is_one_sorted_lf_utf8_file_without_cost() {
        let d = entries(&[
            (Japanese, "なとりさな", "名取さな"),
            (Japanese, "つきのみと", "月ノ美兎"),
            (Japanese, "サンミ", "sanmi"), // katakana reading -> hiragana
            (Chinese, "NiHao", "你好"),
            (English, "Nagato", "Nagato"), // reading lowercased
            (English, "btw", "by the way"),
        ]);
        let x = export_from_entries(&d);
        assert!(!x.text.contains('\r'));
        assert!(!x.text.starts_with('\u{feff}'));
        assert_eq!((x.ja_count, x.zh_count, x.en_count), (3, 1, 2));
        assert_eq!(x.count(), 6);
        assert_eq!(x.counts_ja(), "6 語 (日本語 3, 中国語 1, 英語 2)");
        assert_eq!(x.skipped, 0);
        // Sorted by (lang, reading, word): en < ja < zh.
        assert_eq!(
            x.lines,
            "en\tbtw\tby the way\nen\tnagato\tNagato\n\
             ja\tさんみ\tsanmi\nja\tつきのみと\t月ノ美兎\nja\tなとりさな\t名取さな\n\
             zh\tnihao\t你好\n"
        );
        // Cost is omitted (sanmi-dict default 5000); the file is the
        // comment header and the lines, nothing else.
        for line in x.lines.lines() {
            assert_eq!(line.split('\t').count(), 3);
        }
        assert!(x.text.ends_with(&x.lines));
        assert!(x.text.lines().take_while(|l| l.starts_with('#')).count() >= 2);
        assert!(x
            .text
            .lines()
            .skip_while(|l| l.starts_with('#'))
            .eq(x.lines.lines()));
    }

    #[test]
    fn export_skips_what_sanmi_dict_cannot_hold() {
        let d = entries(&[
            (Japanese, "sanmi", "sanmi"),
            (Japanese, "あ", "亜"),
            (English, "by the way", "btw"),
        ]);
        let x = export_from_entries(&d);
        assert_eq!(x.count(), 1);
        assert_eq!(x.skipped, 2);
        assert_eq!(x.lines, "ja\tあ\t亜\n");
    }

    #[test]
    fn import_sanmi_dict_comments_costs_and_katakana() {
        let text =
            "# comment\n\nドッカー\tDocker\t3000\tコンテナ\nらすと\tRust\nふぉー\tFoo\t\tメモ\n";
        let (words, report) = parse_import(text.as_bytes()).unwrap();
        assert_eq!(report.errors, 0);
        assert_eq!(words.len(), 3);
        assert_eq!(words[0].reading, "どっかー");
        assert_eq!(words[0].word, "Docker");
        assert_eq!(words[0].lang, Japanese);
        assert_eq!(words[1].reading, "らすと");
        assert_eq!(words[2].word, "Foo");
    }

    #[test]
    fn import_rejects_bad_sanmi_dict_lines() {
        let text = "あ\t亜\nどっかー\nあ\t 亜\nbad\tword\n";
        let (words, report) = parse_import(text.as_bytes()).unwrap();
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].word, "亜");
        assert!(report.errors >= 2);
    }

    #[test]
    fn import_mozc_and_google_tsv() {
        let text = "よみ\t単語\t品詞\tコメント\nつきのみと\t月ノ美兎\t名詞\t\nなとりさな\t名取さな\t固有名詞\tVTuber\n";
        let (words, report) = parse_import(text.as_bytes()).unwrap();
        assert_eq!(report.errors, 0);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].reading, "つきのみと");
        assert_eq!(words[1].word, "名取さな");
        assert_eq!(words[0].lang, Japanese);
    }

    #[test]
    fn import_msime_utf16le() {
        let text = "!Microsoft IME Dictionary Tool\r\nつきのみと\t月ノ美兎\t名詞\t\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let (words, report) = parse_import(&bytes).unwrap();
        assert_eq!(report.errors, 0);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].reading, "つきのみと");
        assert_eq!(words[0].word, "月ノ美兎");
    }

    #[test]
    fn import_native_user_dict() {
        let text = "sanmi-user-dict\t1\nj\tあ\t亜\t1\nz\tnihao\t你好\t2\ne\tNagato\tNagato\t3\n";
        let (words, report) = parse_import(text.as_bytes()).unwrap();
        assert_eq!(report.errors, 0);
        assert_eq!(words.len(), 3);
        assert_eq!(words[1].lang, Chinese);
        assert_eq!(words[2].lang, English);
    }

    #[test]
    fn import_lang_tagged_other_file() {
        let text = "# other\nz\tNIHAO\t你好\ne\tNagato\tNagato\n";
        let (words, report) = parse_import(text.as_bytes()).unwrap();
        assert_eq!(report.errors, 0);
        assert_eq!(words[0].reading, "nihao");
        assert_eq!(words[1].lang, English);
    }

    #[test]
    fn merge_skips_exact_duplicates() {
        let mut d = entries(&[(Japanese, "あ", "亜")]);
        let report = import_into_entries(&mut d, "あ\t亜\nい\t伊\n".as_bytes(), 99).unwrap();
        assert_eq!(report.added, 1);
        assert_eq!(report.skipped, 1);
        assert_eq!(d.len(), 2);
        assert!(d.contains(Japanese, "い", "伊"));
    }

    #[test]
    fn export_import_round_trip_all_languages_in_one_file() {
        let src = entries(&[
            (Japanese, "つきのみと", "月ノ美兎"),
            (Japanese, "なとりさな", "名取さな"),
            (Chinese, "nihao", "你好"),
            (English, "btw", "by the way"),
            (English, "nagato", "Nagato"),
        ]);
        let x = export_from_entries(&src);
        let mut dst = Entries::default();
        let a = import_into_entries(&mut dst, x.text.as_bytes(), 10).unwrap();
        assert_eq!((a.added, a.skipped, a.errors), (5, 0, 0));
        assert!(dst.contains(Japanese, "つきのみと", "月ノ美兎"));
        assert!(dst.contains(Japanese, "なとりさな", "名取さな"));
        assert!(dst.contains(Chinese, "nihao", "你好"));
        assert!(dst.contains(English, "btw", "by the way"));
        assert!(dst.contains(English, "nagato", "Nagato"));

        // Importing again is a no-op.
        let c = import_into_entries(&mut dst, x.text.as_bytes(), 12).unwrap();
        assert_eq!((c.added, c.skipped), (0, 5));
        assert_eq!(dst.len(), 5);

        // The data lines alone (the clipboard) import the same way, and
        // the export of dst is the same file.
        let mut dst2 = Entries::default();
        let d = import_into_entries(&mut dst2, x.lines.as_bytes(), 13).unwrap();
        assert_eq!(d.added, 5);
        assert_eq!(export_from_entries(&dst), x);
        assert_eq!(export_from_entries(&dst2), x);
    }

    #[test]
    fn import_new_format_with_costs_memos_and_all_languages() {
        let text = "# c\nja\tドッカー\tDocker\t3000\tコンテナ\nzh\tZhongGuo\t中国\t100\nen\tBTW\tby the way\t\tmemo\nen\tnagato\tNagato\n";
        let (words, report) = parse_import(text.as_bytes()).unwrap();
        assert_eq!(report.errors, 0, "{report:?}");
        assert_eq!(words.len(), 4);
        assert_eq!(
            (words[0].lang, words[0].reading.as_str()),
            (Japanese, "どっかー")
        );
        assert_eq!(
            (words[1].lang, words[1].reading.as_str()),
            (Chinese, "zhongguo")
        );
        assert_eq!((words[2].lang, words[2].reading.as_str()), (English, "btw"));
        assert_eq!(words[3].word, "Nagato");
    }

    #[test]
    fn import_new_format_rejects_bad_lines() {
        let text = "ja\tabc\tx\nja\tあ\t亜\tabc\nzh\t123\t中\nja\tあ\nja\tい\t伊\n";
        let (words, report) = parse_import(text.as_bytes()).unwrap();
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].word, "伊");
        assert!(report.errors >= 3, "{report:?}");
    }

    #[test]
    fn english_duplicates_ignore_the_case_of_the_reading() {
        let mut d = entries(&[(English, "Nagato", "Nagato")]);
        let report = import_into_entries(
            &mut d,
            "en\tnagato\tNagato\nen\tbtw\tby the way\n".as_bytes(),
            9,
        )
        .unwrap();
        assert_eq!((report.added, report.skipped), (1, 1));
        assert_eq!(d.len(), 2);
    }

    #[test]
    fn the_previous_japanese_only_words_tsv_still_imports() {
        // 2-4 columns, with and without cost / memo: what v0.6.0 wrote.
        let text = "# sanmi ユーザー辞書からの書き出し (日本語).\nさんみ\tsanmi\nつきのみと\t月ノ美兎\t3000\tメモ\n";
        assert_eq!(detect_format(text), Format::SanmiDict);
        let (words, report) = parse_import(text.as_bytes()).unwrap();
        assert_eq!(report.errors, 0);
        assert_eq!(words.len(), 2);
        assert!(words.iter().all(|w| w.lang == Japanese));
    }

    #[test]
    fn detect_does_not_treat_cost_as_pos() {
        assert_eq!(detect_format("あ\t亜\t5000\n"), Format::SanmiDict);
        assert_eq!(detect_format("あ\t亜\t名詞\n"), Format::Ime);
        assert_eq!(
            detect_format("sanmi-user-dict\t1\nj\tあ\t亜\t1\n"),
            Format::Native
        );
        assert_eq!(detect_format("z\tnihao\t你好\n"), Format::LangTagged);
        assert_eq!(
            detect_format("ja\tあ\t亜\nzh\tnihao\t你好\nen\tbtw\tx\n"),
            Format::SanmiDictLangs
        );
    }

    #[test]
    fn summary_mentions_counts() {
        let r = ImportReport {
            added: 3,
            skipped: 2,
            errors: 1,
            notes: vec!["4 行目: 読みはひらがなにしてください: abc".into()],
        };
        let s = r.summary_ja();
        assert!(s.contains("3 語を追加"));
        assert!(s.contains("2 語は既にあり"));
        assert!(s.contains("1 行は読み込めませんでした"));
        assert!(s.contains("4 行目"));
    }
}
