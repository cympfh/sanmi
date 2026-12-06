//! Builds `sanmi-dict.dict`: the user's own word list (the `sanmi-dict`
//! repository, `words.tsv`) for words that neither the Mozc dictionary nor
//! `sanmi-ja-extra.dict` covers.
//!
//! Input: a TSV file, or a directory of `*.tsv` files, with
//! `reading TAB word [TAB note]` per line (`#` starts a comment line; the
//! reading is hiragana). The Mozc `dictionary_oss` directory gives the POS
//! ids and the id count of `sanmi.dict`. The file uses the same layout as
//! `sanmi-ja-extra.dict` (`SANMIJEX`), with a flat cost: at run time the
//! engine ranks these words below every other candidate of the reading.
//!
//! `check` lists the entries that `sanmi.dict` or `sanmi-ja-extra.dict`
//! already has (same reading and word), so the list stays gaps only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sanmi_engine::jaextra::{ExtraBuilder, ExtraDictionary, Meta};

/// Revision of the build rules (bump when the cost or POS choice changes).
pub const RULES_REV: u32 = 1;

/// Flat cost of every entry. The engine ranks the words below the other
/// candidates of the reading anyway (`convert::WORDS_MARGIN`); this only
/// orders them among themselves and against unknown nodes.
const COST: i16 = 9_000;

/// The POS of every word: a common noun.
const POS: &str = "名詞,一般,*,*,*,*,*";

pub type Entries = BTreeMap<(String, String), String>;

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

/// Parses the files into (reading, word) -> note.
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
            let note = cols.next().unwrap_or("");
            if reading.is_empty() || !reading.chars().all(is_hiragana) {
                return Err(at("the reading must be hiragana").into());
            }
            if word.trim().is_empty() || word != word.trim() {
                return Err(at("the word is empty or has spaces around it").into());
            }
            out.entry((reading.to_string(), word.to_string()))
                .or_insert_with(|| note.to_string());
        }
    }
    Ok(out)
}

/// Entries already in `main` (or `extra`): `(reading, word, "mozc" | "ja-extra")`.
pub fn covered(
    entries: &Entries,
    main: &sanmi_engine::Dictionary,
    extra: Option<&ExtraDictionary>,
) -> Vec<(String, String, &'static str)> {
    let mut out = Vec::new();
    for (reading, word) in entries.keys() {
        if main.lookup(reading).iter().any(|e| &e.surface == word) {
            out.push((reading.clone(), word.clone(), "mozc"));
        } else if extra.is_some_and(|x| x.lookup(reading).iter().any(|e| &e.surface == word)) {
            out.push((reading.clone(), word.clone(), "ja-extra"));
        }
    }
    out
}

/// POS id of the nouns and the id count, from the Mozc sources.
fn mozc_ids(mozc: &Path) -> Result<(usize, u16), Box<dyn std::error::Error>> {
    use std::io::BufRead;
    let f = std::io::BufReader::new(std::fs::File::open(
        mozc.join("connection_single_column.txt"),
    )?);
    let ids: usize = f
        .lines()
        .next()
        .ok_or("empty connection file")??
        .trim()
        .parse()?;
    for line in std::fs::read_to_string(mozc.join("id.def"))?.lines() {
        if let Some((id, pos)) = line.split_once(' ') {
            if pos == POS {
                return Ok((ids, id.parse()?));
            }
        }
    }
    Err(format!("Mozc id.def has no {POS}").into())
}

pub fn run(
    input: &Path,
    mozc: &Path,
    main: Option<&Path>,
    output: &Path,
    extra_meta: &[(String, String)],
) -> Result<(), Box<dyn std::error::Error>> {
    let entries = parse(input)?;
    let (ids, lid) = mozc_ids(mozc)?;
    if let Some(p) = main {
        let d = sanmi_engine::Dictionary::open(p)?;
        if d.ids() != ids {
            return Err(format!(
                "{} has {} POS ids, the Mozc sources {ids}",
                p.display(),
                d.ids()
            )
            .into());
        }
    }
    let mut meta = Meta::new();
    meta.set("source", "sanmi-dict");
    for (k, v) in extra_meta {
        meta.set(k, v);
    }
    meta.set("rev", &RULES_REV.to_string());
    meta.set("entries", &entries.len().to_string());
    meta.set("license", "CC0-1.0 (cympfh/sanmi-dict)");
    let mut b = ExtraBuilder::new(ids, meta);
    for (reading, word) in entries.keys() {
        b.add(reading, lid, lid, COST, word);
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

/// Prints `reading TAB word TAB where` for every covered entry.
/// With `strict`, covered entries are an error.
pub fn check(
    input: &Path,
    main: &Path,
    extra: Option<&Path>,
    strict: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let entries = parse(input)?;
    let d = sanmi_engine::Dictionary::open(main)?;
    let x = match extra {
        Some(p) => Some(ExtraDictionary::open(p)?),
        None => None,
    };
    let c = covered(&entries, &d, x.as_ref());
    for (r, w, whence) in &c {
        println!("{r}\t{w}\t{whence}");
    }
    eprintln!(
        "{} entries, {} already covered by Mozc / SudachiDict",
        entries.len(),
        c.len()
    );
    if strict && !c.is_empty() {
        return Err("entries already covered (remove them)".into());
    }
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
    fn parses_comments_notes_and_duplicates() {
        let p = write(
            "ok",
            "# comment\n\nどっかー\tDocker\tコンテナ\nどっかー\tDocker\nらすと\tRust\n",
        );
        let e = parse(&p).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(
            e[&("どっかー".to_string(), "Docker".to_string())],
            "コンテナ"
        );
    }

    #[test]
    fn rejects_bad_lines() {
        assert!(parse(&write("kata", "ドッカー\tDocker\n")).is_err());
        assert!(parse(&write("one", "どっかー\n")).is_err());
        assert!(parse(&write("sp", "どっかー\t Docker\n")).is_err());
    }
}
