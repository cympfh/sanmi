//! Builds `sanmi-dict.dict`: the user's own word list (the `sanmi-dict`
//! repository, `words.tsv`).
//!
//! Input: a TSV file, or a directory of `*.tsv` files, with
//! `reading TAB word [TAB cost [TAB note]]` per line (`#` starts a comment
//! line; the reading is hiragana). The cost is an integer in the scale of
//! the main dictionary (smaller is preferred); without one the word costs
//! [`DEFAULT_COST`]. `--main sanmi.dict` gives the POS id count and the
//! POS id of a common noun, which every word gets. The file uses the same
//! layout as `sanmi-ja-extra.dict` (`SANMIJEX`); the engine merges its
//! words with the other dictionaries by cost.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sanmi_engine::jaextra::{ExtraBuilder, Meta};

/// Revision of the build rules (bump when the POS choice or the default
/// cost changes).
pub const RULES_REV: u32 = 1;

/// Cost of a word whose line has none.
pub const DEFAULT_COST: i16 = 5_000;

/// (reading, word) -> cost.
pub type Entries = BTreeMap<(String, String), i16>;

fn is_hiragana(c: char) -> bool {
    ('\u{3041}'..='\u{3096}').contains(&c) || c == 'ー'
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

/// Parses the files. A repeated (reading, word) keeps its first line.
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
            let mut cols = line.split('\t');
            let reading = cols.next().unwrap_or("");
            let word = cols.next().ok_or_else(|| at("needs reading TAB word"))?;
            let cost = match cols.next().map(str::trim) {
                None | Some("") => DEFAULT_COST,
                Some(c) => c
                    .parse::<i16>()
                    .ok()
                    .filter(|c| *c >= 0)
                    .ok_or_else(|| at("the cost must be an integer from 0 to 32767"))?,
            };
            if reading.is_empty() || !reading.chars().all(is_hiragana) {
                return Err(at("the reading must be hiragana").into());
            }
            if word.trim().is_empty() || word != word.trim() {
                return Err(at("the word is empty or has spaces around it").into());
            }
            out.entry((reading.to_string(), word.to_string()))
                .or_insert(cost);
        }
    }
    Ok(out)
}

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
    let mut meta = Meta::new();
    meta.set("source", "sanmi-dict");
    for (k, v) in extra_meta {
        meta.set(k, v);
    }
    meta.set("rev", &RULES_REV.to_string());
    meta.set("entries", &entries.len().to_string());
    meta.set("license", "CC0-1.0 (cympfh/sanmi-dict)");
    let mut b = ExtraBuilder::new(ids, meta);
    for ((reading, word), cost) in &entries {
        b.add(reading, lid, lid, *cost, word);
    }
    let bytes = b.build()?;
    std::fs::write(output, &bytes)?;
    println!(
        "wrote {} ({} entries, {:.1} KB, {ids} ids)",
        output.display(),
        entries.len(),
        bytes.len() as f64 / 1e3
    );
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

    #[test]
    fn parses_comments_costs_notes_and_duplicates() {
        let p = write(
            "ok",
            "# comment\n\nどっかー\tDocker\t3000\tコンテナ\nどっかー\tDocker\t9\nらすと\tRust\nふぉー\tFoo\t\tメモ\n",
        );
        let e = parse(&p).unwrap();
        assert_eq!(e.len(), 3);
        let k = |r: &str, w: &str| (r.to_string(), w.to_string());
        assert_eq!(e[&k("どっかー", "Docker")], 3000);
        assert_eq!(e[&k("らすと", "Rust")], DEFAULT_COST);
        assert_eq!(e[&k("ふぉー", "Foo")], DEFAULT_COST);
    }

    #[test]
    fn rejects_bad_lines() {
        assert!(parse(&write("kata", "ドッカー\tDocker\n")).is_err());
        assert!(parse(&write("one", "どっかー\n")).is_err());
        assert!(parse(&write("sp", "どっかー\t Docker\n")).is_err());
        assert!(parse(&write("cost", "どっかー\tDocker\tabc\n")).is_err());
        assert!(parse(&write("neg", "どっかー\tDocker\t-1\n")).is_err());
    }
}
