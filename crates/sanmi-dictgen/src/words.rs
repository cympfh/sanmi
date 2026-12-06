//! Builds the sanmi-dict files from the word list (the `sanmi-dict`
//! repository, `words.tsv`).
//!
//! Input: a TSV file, or a directory of `*.tsv` files, with
//! `lang TAB reading TAB surface [TAB cost [TAB note]]` per line (`#` starts
//! a comment line). `lang` is `ja`, `zh` or `en`:
//!
//! - `ja`: the reading is hiragana;
//! - `zh`: the reading is toneless pinyin, lowercase, without spaces
//!   (`zhongguo`);
//! - `en`: the reading is the typed keys, lowercase (`btw` for `by the way`).
//!
//! The cost is an integer from 0 to 32767 in the scale of the main
//! dictionary (smaller is preferred); without one the word costs
//! [`DEFAULT_COST`]. Lines of the older layout, `reading TAB surface [TAB cost
//! [TAB note]]` (always Japanese), are still read.
//!
//! Output, next to `-o`:
//!
//! - `sanmi-dict.dict`: the Japanese words. `--main sanmi.dict` gives the POS
//!   id count and the POS id of a common noun, which every word gets;
//! - `sanmi-dict-zh.dict`, `sanmi-dict-en.dict`: the Chinese and English
//!   words (no POS ids are used).
//!
//! All use the layout of `sanmi-ja-extra.dict` (`SANMIJEX`); the engine merges
//! the words with its other dictionaries by cost.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sanmi_engine::jaextra::{ExtraBuilder, Meta, WORDS_EN_FILE_NAME, WORDS_ZH_FILE_NAME};

/// Revision of the build rules (bump when the POS choice, the default
/// cost or the set of output files changes).
pub const RULES_REV: u32 = 2;

/// Cost of a word whose line has none.
pub const DEFAULT_COST: i16 = 5_000;

/// The languages of a line, in file order (the sort is by this code).
pub const LANGS: [&str; 3] = ["en", "ja", "zh"];

/// (lang, reading, surface) -> cost.
pub type Entries = BTreeMap<(String, String, String), i16>;

fn is_hiragana(c: char) -> bool {
    ('\u{3041}'..='\u{3096}').contains(&c) || c == 'ー'
}

/// Why `reading` is not a reading of `lang`, or `None`.
pub fn reading_problem(lang: &str, reading: &str) -> Option<&'static str> {
    let ok = match lang {
        "ja" => !reading.is_empty() && reading.chars().all(is_hiragana),
        "zh" => !reading.is_empty() && reading.bytes().all(|b| b.is_ascii_lowercase()),
        _ => {
            !reading.is_empty()
                && reading.chars().count() <= 64
                && !reading
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c.is_uppercase())
        }
    };
    if ok {
        return None;
    }
    Some(match lang {
        "ja" => "a ja reading must be hiragana",
        "zh" => "a zh reading must be lowercase pinyin letters (a-z) without spaces",
        _ => "an en reading must be the typed keys: lowercase, no spaces, up to 64 characters",
    })
}

fn tsv_files(input: &Path) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    if input.is_file() {
        return Ok(vec![input.to_path_buf()]);
    }
    let mut v: Vec<PathBuf> = std::fs::read_dir(input)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "tsv"))
        .collect();
    v.sort();
    Ok(v)
}

/// Parses the files. A repeated (lang, reading, surface) keeps its first
/// line.
pub fn parse(input: &Path) -> Result<Entries, Box<dyn std::error::Error>> {
    let mut out = Entries::new();
    for path in tsv_files(input)? {
        let text = std::fs::read_to_string(&path)?;
        for (i, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let at = |msg: &str| format!("{}:{}: {msg}", path.display(), i + 1);
            let mut cols: Vec<&str> = line.split('\t').collect();
            let lang = if LANGS.contains(&cols[0]) {
                cols.remove(0)
            } else {
                // The older layout, always Japanese.
                "ja"
            };
            if cols.len() < 2 {
                return Err(at("needs lang TAB reading TAB surface").into());
            }
            let (reading, word) = (cols[0], cols[1]);
            let cost = match cols.get(2).map(|c| c.trim()) {
                None | Some("") => DEFAULT_COST,
                Some(c) => c
                    .parse::<i16>()
                    .ok()
                    .filter(|c| *c >= 0)
                    .ok_or_else(|| at("the cost must be an integer from 0 to 32767"))?,
            };
            if let Some(why) = reading_problem(lang, reading) {
                return Err(at(why).into());
            }
            if word.trim().is_empty() || word != word.trim() {
                return Err(at("the surface is empty or has spaces around it").into());
            }
            if word.len() > 255 {
                return Err(at("the surface is too long").into());
            }
            out.entry((lang.to_string(), reading.to_string(), word.to_string()))
                .or_insert(cost);
        }
    }
    Ok(out)
}

fn base_meta(extra_meta: &[(String, String)], lang: &str, entries: usize) -> Meta {
    let mut meta = Meta::new();
    meta.set("source", "sanmi-dict");
    for (k, v) in extra_meta {
        meta.set(k, v);
    }
    meta.set("lang", lang);
    meta.set("rev", &RULES_REV.to_string());
    meta.set("entries", &entries.to_string());
    meta.set("license", "CC0-1.0 (cympfh/sanmi-dict)");
    meta
}

fn write_one(
    output: &Path,
    lang: &str,
    entries: &Entries,
    ids: usize,
    lid: u16,
    extra_meta: &[(String, String)],
) -> Result<(), Box<dyn std::error::Error>> {
    let n = entries.keys().filter(|k| k.0 == lang).count();
    let mut b = ExtraBuilder::new(ids, base_meta(extra_meta, lang, n));
    for ((l, reading, word), cost) in entries {
        if l == lang {
            b.add(reading, lid, lid, *cost, word);
        }
    }
    let bytes = b.build()?;
    std::fs::write(output, &bytes)?;
    println!(
        "wrote {} ({n} {lang} entries, {:.1} KB)",
        output.display(),
        bytes.len() as f64 / 1e3
    );
    Ok(())
}

/// Writes the Japanese words to `output` (`sanmi-dict.dict` in the release
/// build) and the Chinese and English words beside it.
pub fn run(
    input: &Path,
    main: &Path,
    output: &Path,
    extra_meta: &[(String, String)],
) -> Result<(), Box<dyn std::error::Error>> {
    let entries = parse(input)?;
    let d = sanmi_engine::Dictionary::open(main)?;
    // `unknown_id` is the first common-noun POS id of the main dictionary.
    let (ids, lid) = (d.ids(), d.unknown_id());
    write_one(output, "ja", &entries, ids, lid, extra_meta)?;
    // The zh and en files do not use POS ids (and fit any main dictionary).
    let beside = |name: &str| output.with_file_name(name);
    write_one(
        &beside(WORDS_ZH_FILE_NAME),
        "zh",
        &entries,
        1,
        0,
        extra_meta,
    )?;
    write_one(
        &beside(WORDS_EN_FILE_NAME),
        "en",
        &entries,
        1,
        0,
        extra_meta,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sanmi-words-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("words.tsv");
        std::fs::write(&p, text).unwrap();
        p
    }

    fn k(l: &str, r: &str, w: &str) -> (String, String, String) {
        (l.to_string(), r.to_string(), w.to_string())
    }

    #[test]
    fn parses_comments_costs_notes_and_duplicates() {
        let p = write(
            "ok",
            "# comment\n\nja\tどっかー\tDocker\t3000\tコンテナ\nja\tどっかー\tDocker\t9\nja\tらすと\tRust\nja\tふぉー\tFoo\t\tメモ\n",
        );
        let e = parse(&p).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!(e[&k("ja", "どっかー", "Docker")], 3000);
        assert_eq!(e[&k("ja", "らすと", "Rust")], DEFAULT_COST);
        assert_eq!(e[&k("ja", "ふぉー", "Foo")], DEFAULT_COST);
    }

    #[test]
    fn parses_all_languages_and_the_older_layout() {
        let p = write(
            "langs",
            "ja\tさんみ\tsanmi\nzh\tzhongguo\t中国\t100\nen\tbtw\tby the way\t3000\tnote\nどっかー\tDocker\t3000\n",
        );
        let e = parse(&p).unwrap();
        assert_eq!(e.len(), 4);
        assert_eq!(e[&k("zh", "zhongguo", "中国")], 100);
        assert_eq!(e[&k("en", "btw", "by the way")], 3000);
        assert_eq!(e[&k("ja", "どっかー", "Docker")], 3000);
        // en < ja < zh
        let langs: Vec<_> = e.keys().map(|k| k.0.as_str()).collect();
        assert_eq!(langs, ["en", "ja", "ja", "zh"]);
    }

    #[test]
    fn rejects_bad_lines() {
        assert!(parse(&write("kata", "ja\tドッカー\tDocker\n")).is_err());
        assert!(parse(&write("one", "ja\tどっかー\n")).is_err());
        assert!(parse(&write("sp", "ja\tどっかー\t Docker\n")).is_err());
        assert!(parse(&write("cost", "ja\tどっかー\tDocker\tabc\n")).is_err());
        assert!(parse(&write("neg", "ja\tどっかー\tDocker\t-1\n")).is_err());
        assert!(parse(&write("zhtone", "zh\tzhōngguó\t中国\n")).is_err());
        assert!(parse(&write("zhsp", "zh\tzhong guo\t中国\n")).is_err());
        assert!(parse(&write("zhup", "zh\tZhongguo\t中国\n")).is_err());
        assert!(parse(&write("enup", "en\tBTW\tby the way\n")).is_err());
        assert!(parse(&write("ensp", "en\tby the way\tbtw\n")).is_err());
        assert!(parse(&write("jaen", "ja\tbtw\tx\n")).is_err());
    }

    #[test]
    fn readings_by_language() {
        assert!(reading_problem("ja", "どっかー").is_none());
        assert!(reading_problem("zh", "nihao").is_none());
        assert!(reading_problem("en", "don't").is_none());
        assert!(reading_problem("en", "c++").is_none());
        assert!(reading_problem("zh", "").is_some());
    }
}
