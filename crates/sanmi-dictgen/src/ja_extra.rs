//! Builds `sanmi-ja-extra.dict`: SudachiDict words the Mozc dictionary
//! lacks (recent words, works, products, people), with the POS ids of
//! `sanmi.dict` and costs somewhat above Mozc's.
//!
//! Input: a directory with the SudachiDict V1 lexicon sources
//! (`small_lex.csv`, `core_lex.csv`, `notcore_lex.csv`; the ones present are
//! read), and the Mozc `dictionary_oss` directory (`id.def`,
//! `connection_single_column.txt`, `dictionary00-09.txt`).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;

use sanmi_engine::jaextra::{ExtraBuilder, Meta};

/// Revision of the rules below (filters, POS map, costs). Bump it when they
/// change, so a rebuilt file counts as newer than one from the same
/// SudachiDict release.
pub const RULES_REV: u32 = 1;

/// Lexicon files, in the order read (the cheapest duplicate wins anyway).
const LEXICONS: [&str; 3] = ["small_lex.csv", "core_lex.csv", "notcore_lex.csv"];

const MAX_SURFACE_CHARS: usize = 12;
const MAX_READING_CHARS: usize = 20;
const MIN_READING_CHARS: usize = 2;
/// Names (full names, surnames, given names) are kept only below this
/// SudachiDict cost: most have the default 10,000 or more.
const NAME_MAX_SUDACHI_COST: i32 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Common,
    Proper,
    FullName,
    NamePart,
    Place,
    Other,
}

/// Sudachi POS (first four fields) -> (Mozc POS prefix, kind).
fn map_pos(p: &[&str]) -> Option<(&'static str, Kind)> {
    Some(match (p[0], p[1], p[2], p[3]) {
        ("名詞", "普通名詞", "一般", _) => ("名詞,一般,*,*,*,*,*", Kind::Common),
        ("名詞", "普通名詞", "サ変可能" | "サ変形状詞可能", _) => {
            ("名詞,サ変接続,*,*,*,*,*", Kind::Common)
        }
        ("名詞", "普通名詞", "形状詞可能", _) => {
            ("名詞,形容動詞語幹,*,*,*,*,*", Kind::Common)
        }
        ("名詞", "普通名詞", "副詞可能", _) => ("名詞,副詞可能,*,*,*,*,*", Kind::Common),
        ("名詞", "固有名詞", "一般", _) => ("名詞,固有名詞,一般,*,*,*,*", Kind::Proper),
        ("名詞", "固有名詞", "人名", "一般") => {
            ("名詞,固有名詞,人名,一般,*,*,*", Kind::FullName)
        }
        ("名詞", "固有名詞", "人名", "姓") => {
            ("名詞,固有名詞,人名,姓,*,*,*", Kind::NamePart)
        }
        ("名詞", "固有名詞", "人名", "名") => {
            ("名詞,固有名詞,人名,名,*,*,*", Kind::NamePart)
        }
        ("名詞", "固有名詞", "地名", "国") => ("名詞,固有名詞,地域,国,*,*,*", Kind::Place),
        ("名詞", "固有名詞", "地名", _) => ("名詞,固有名詞,地域,一般,*,*,*", Kind::Place),
        ("形状詞", "一般", _, _) => ("名詞,形容動詞語幹,*,*,*,*,*", Kind::Other),
        _ => return None,
    })
}

/// Cost of a kept word: a base near the Mozc noun median (about 7,000-8,000)
/// plus up to 2,000 for words SudachiDict finds rare (its default 10,000 gives
/// +1,000, so a typical new word costs 8,000-9,000: above most Mozc nouns),
/// and more for short readings
/// (they could otherwise split common two-word readings).
fn cost_of(kind: Kind, sudachi_cost: i32, reading_chars: usize) -> i16 {
    let base = match kind {
        Kind::Common | Kind::Proper | Kind::FullName => 7_000,
        Kind::Place | Kind::Other => 7_500,
        Kind::NamePart => 8_500,
    };
    let rarity = sudachi_cost.clamp(0, 20_000) / 10;
    let short = 800 * (5usize.saturating_sub(reading_chars)) as i32;
    (base + rarity + short).clamp(0, i16::MAX as i32) as i16
}

fn is_hiragana(c: char) -> bool {
    ('\u{3041}'..='\u{3096}').contains(&c) || c == 'ー'
}

fn is_katakana(c: char) -> bool {
    ('\u{30A1}'..='\u{30FA}').contains(&c) || c == 'ー'
}

fn is_kanji(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
        || ('\u{3400}'..='\u{4DBF}').contains(&c)
        || matches!(c, '々' | '〆' | 'ヶ')
}

/// Katakana reading -> hiragana, or None if it has anything else.
fn reading_to_hiragana(r: &str) -> Option<String> {
    let mut out = String::with_capacity(r.len());
    for c in r.chars() {
        match c {
            'ー' => out.push(c),
            '\u{30A1}'..='\u{30F6}' => out.push(char::from_u32(c as u32 - 0x60)?),
            _ => return None,
        }
    }
    Some(out)
}

/// Why a candidate entry is dropped (or None to keep it).
fn reject_surface(surface: &str, kind: Kind) -> Option<&'static str> {
    let n = surface.chars().count();
    if n == 0 || n > MAX_SURFACE_CHARS {
        return Some("length");
    }
    let mut latin = 0;
    let mut japanese = 0;
    let mut kanji_or_hira = 0;
    for c in surface.chars() {
        if c.is_ascii_alphabetic() {
            latin += 1;
        } else if is_kanji(c) || is_hiragana(c) {
            japanese += 1;
            kanji_or_hira += 1;
        } else if is_katakana(c) {
            japanese += 1;
        } else if c == '・' && kind != Kind::FullName {
            // Titles and products ("ウマ娘・..."); foreign full names are dropped.
        } else {
            return Some("characters");
        }
    }
    if japanese == 0 {
        return Some("latin only");
    }
    if latin > 0 && latin * 2 > n {
        return Some("mostly latin");
    }
    if kind == Kind::FullName && kanji_or_hira == 0 {
        // Foreign names in katakana: the katakana candidate covers them.
        return Some("katakana name");
    }
    if kind == Kind::Place {
        // Addresses ("三条市芹山"): an administrative unit before the end.
        let chars: Vec<char> = surface.chars().collect();
        if chars[..chars.len() - 1]
            .iter()
            .skip(1)
            .any(|c| "都道府県郡市区町村".contains(*c))
        {
            return Some("address");
        }
    }
    None
}

/// Splits one CSV record (RFC 4180 quoting) into fields.
fn split_csv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            quoted = true;
        } else if c == ',' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// Sudachi escapes (`\u002c`) -> characters.
fn unescape(s: &str) -> String {
    if !s.contains("\\u") {
        return s.to_string();
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("\\u") {
        out.push_str(&rest[..i]);
        let hex = rest.get(i + 2..i + 6).unwrap_or("");
        match u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
            Some(c) if hex.len() == 4 => {
                out.push(c);
                rest = &rest[i + 6..];
            }
            _ => {
                out.push_str("\\u");
                rest = &rest[i + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct MozcInfo {
    ids: usize,
    pos_ids: HashMap<&'static str, u16>,
    surfaces: HashSet<String>,
}

fn load_mozc(dir: &Path, wanted: &[&'static str]) -> Result<MozcInfo, Box<dyn std::error::Error>> {
    let f = BufReader::new(std::fs::File::open(
        dir.join("connection_single_column.txt"),
    )?);
    let ids: usize = f
        .lines()
        .next()
        .ok_or("empty connection file")??
        .trim()
        .parse()?;
    let mut pos_ids = HashMap::new();
    for line in std::fs::read_to_string(dir.join("id.def"))?.lines() {
        let Some((id, pos)) = line.split_once(' ') else {
            continue;
        };
        for w in wanted {
            if pos == *w && !pos_ids.contains_key(w) {
                pos_ids.insert(*w, id.parse::<u16>()?);
            }
        }
    }
    for w in wanted {
        if !pos_ids.contains_key(w) {
            return Err(format!("Mozc id.def has no {w}").into());
        }
    }
    let mut surfaces = HashSet::new();
    for k in 0..10 {
        let f = BufReader::new(std::fs::File::open(
            dir.join(format!("dictionary{k:02}.txt")),
        )?);
        for line in f.lines() {
            let line = line?;
            if let Some(s) = line.split('\t').nth(4) {
                surfaces.insert(s.to_string());
            }
        }
    }
    Ok(MozcInfo {
        ids,
        pos_ids,
        surfaces,
    })
}

/// Entries whose reading the main dictionary alone already converts to
/// the word (best candidate): they would add nothing. Runs on all cores.
fn redundant(
    main: &sanmi_engine::Dictionary,
    words: &HashMap<(String, String), (i16, u16)>,
) -> HashSet<(String, String)> {
    use sanmi_engine::convert::{convert, InputGraph};
    use sanmi_engine::{KanaPiece, KanaView};
    let mut readings: Vec<&String> = words.keys().map(|(r, _)| r).collect();
    readings.sort();
    readings.dedup();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = readings.len().div_ceil(threads).max(1);
    let best: Vec<(String, String)> = std::thread::scope(|s| {
        let handles: Vec<_> = readings
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .filter_map(|r| {
                            let view = KanaView {
                                pieces: vec![KanaPiece::Kana((*r).clone())],
                            };
                            let g = InputGraph::new(&view, None);
                            convert(main, &g, 1)
                                .into_iter()
                                .next()
                                .map(|c| ((*r).clone(), c.text))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    best.into_iter().filter(|k| words.contains_key(k)).collect()
}

pub fn run(
    input: &Path,
    mozc: &Path,
    main: Option<&Path>,
    output: &Path,
    extra_meta: &[(String, String)],
) -> Result<(), Box<dyn std::error::Error>> {
    let wanted: Vec<&'static str> = {
        let mut v: Vec<&'static str> = [
            ["名詞", "普通名詞", "一般", "*"],
            ["名詞", "普通名詞", "サ変可能", "*"],
            ["名詞", "普通名詞", "形状詞可能", "*"],
            ["名詞", "普通名詞", "副詞可能", "*"],
            ["名詞", "固有名詞", "一般", "*"],
            ["名詞", "固有名詞", "人名", "一般"],
            ["名詞", "固有名詞", "人名", "姓"],
            ["名詞", "固有名詞", "人名", "名"],
            ["名詞", "固有名詞", "地名", "国"],
            ["名詞", "固有名詞", "地名", "一般"],
            ["形状詞", "一般", "*", "*"],
        ]
        .iter()
        .filter_map(|p| map_pos(p).map(|(m, _)| m))
        .collect();
        v.sort();
        v.dedup();
        v
    };
    let info = load_mozc(mozc, &wanted)?;

    // (reading, surface) -> (cost, lid)
    let mut best: HashMap<(String, String), (i16, u16)> = HashMap::new();
    let mut stats: HashMap<&'static str, usize> = HashMap::new();
    let mut kinds: HashMap<Kind, usize> = HashMap::new();
    let mut read_files = Vec::new();
    for name in LEXICONS {
        let path = input.join(name);
        if !path.is_file() {
            continue;
        }
        read_files.push(name.trim_end_matches("_lex.csv"));
        let f = BufReader::new(std::fs::File::open(&path)?);
        for (i, line) in f.lines().enumerate() {
            let line = line?;
            if i == 0 && line.starts_with("IndexForm") {
                continue;
            }
            let cols = split_csv(&line);
            if cols.len() < 13 {
                *stats.entry("malformed").or_default() += 1;
                continue;
            }
            let pos: Vec<&str> = cols[5..9].iter().map(String::as_str).collect();
            let Some((mozc_pos, kind)) = map_pos(&pos) else {
                *stats.entry("pos").or_default() += 1;
                continue;
            };
            let surface = unescape(if cols[4].is_empty() {
                &cols[0]
            } else {
                &cols[4]
            });
            // Spelling variants point at their normalized word.
            let normalized = cols[12].split(',').next().unwrap_or("");
            if !normalized.is_empty() && unescape(normalized) != surface {
                *stats.entry("variant").or_default() += 1;
                continue;
            }
            if let Some(why) = reject_surface(&surface, kind) {
                *stats.entry(why).or_default() += 1;
                continue;
            }
            let Some(reading) = reading_to_hiragana(&unescape(&cols[11])) else {
                *stats.entry("reading").or_default() += 1;
                continue;
            };
            let rn = reading.chars().count();
            if !(MIN_READING_CHARS..=MAX_READING_CHARS).contains(&rn) {
                *stats.entry("reading length").or_default() += 1;
                continue;
            }
            if surface == reading && kind != Kind::Proper {
                // Plain hiragana is a candidate anyway.
                *stats.entry("plain kana").or_default() += 1;
                continue;
            }
            if info.surfaces.contains(&surface) {
                *stats.entry("in mozc").or_default() += 1;
                continue;
            }
            let Ok(sc) = cols[3].trim().parse::<i32>() else {
                *stats.entry("malformed").or_default() += 1;
                continue;
            };
            if matches!(kind, Kind::FullName | Kind::NamePart) && sc >= NAME_MAX_SUDACHI_COST {
                // Mozc already composes well-known full names (大谷翔平,
                // 藤井聡太); the rest are rare people and rare name
                // spellings, better registered by the user who needs them.
                *stats.entry("rare name").or_default() += 1;
                continue;
            }
            let cost = cost_of(kind, sc, rn);
            let lid = info.pos_ids[mozc_pos];
            let key = (reading, surface);
            match best.get(&key) {
                Some((c, _)) if *c <= cost => {}
                _ => {
                    if best.insert(key, (cost, lid)).is_none() {
                        *kinds.entry(kind).or_default() += 1;
                    }
                }
            }
        }
    }
    if read_files.is_empty() {
        return Err(format!("no SudachiDict lexicon (*_lex.csv) in {}", input.display()).into());
    }
    if let Some(p) = main {
        let d = sanmi_engine::Dictionary::open(p)?;
        if d.ids() != info.ids {
            return Err(format!(
                "{} has {} POS ids, the Mozc sources {}",
                p.display(),
                d.ids(),
                info.ids
            )
            .into());
        }
        let r = redundant(&d, &best);
        *stats.entry("mozc converts").or_default() += r.len();
        best.retain(|k, _| !r.contains(k));
    }

    let mut meta = Meta::new();
    meta.set("source", "SudachiDict");
    for (k, v) in extra_meta {
        meta.set(k, v);
    }
    if meta.get("edition").is_none() {
        meta.set("edition", &read_files.join("+"));
    }
    meta.set("rev", &RULES_REV.to_string());
    meta.set("entries", &best.len().to_string());
    meta.set(
        "license",
        "Apache-2.0 (SudachiDict, Works Applications Co., Ltd.)",
    );
    let mut b = ExtraBuilder::new(info.ids, meta);
    let mut keys: Vec<_> = best.into_iter().collect();
    keys.sort();
    for ((reading, surface), (cost, lid)) in &keys {
        b.add(reading, *lid, *lid, *cost, surface);
    }
    if let Ok(dump) = std::env::var("SANMI_JA_EXTRA_DUMP") {
        // Review aid: reading, surface, cost, POS id per line.
        let mut t = String::new();
        for ((r, w), (c, id)) in &keys {
            t.push_str(&format!("{r}\t{w}\t{c}\t{id}\n"));
        }
        std::fs::write(dump, t)?;
    }
    let bytes = b.build()?;
    std::fs::write(output, &bytes)?;
    let mut st: Vec<_> = stats.into_iter().collect();
    st.sort_by_key(|x| std::cmp::Reverse(x.1));
    let mut kd: Vec<_> = kinds.into_iter().collect();
    kd.sort_by_key(|x| std::cmp::Reverse(x.1));
    println!(
        "wrote {} ({} entries, {:.1} MB, {} ids); kept {:?}; dropped {:?}",
        output.display(),
        keys.len(),
        bytes.len() as f64 / 1e6,
        info.ids,
        kd,
        st
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_and_escapes() {
        let f = split_csv(r#"a,"b,c",,"d""e""#);
        assert_eq!(f, vec!["a", "b,c", "", "d\"e"]);
        assert_eq!(unescape(r"& Co.\u002c Ltd."), "& Co., Ltd.");
        assert_eq!(unescape(r"\u00"), r"\u00");
    }

    #[test]
    fn readings() {
        assert_eq!(
            reading_to_hiragana("キメツノヤイバ").unwrap(),
            "きめつのやいば"
        );
        assert_eq!(reading_to_hiragana("ホロライブ").unwrap(), "ほろらいぶ");
        assert!(reading_to_hiragana("キゴウ!").is_none());
    }

    #[test]
    fn surfaces() {
        assert_eq!(reject_surface("鬼滅の刃", Kind::Proper), None);
        assert_eq!(reject_surface("生成AI", Kind::Common), None);
        assert_eq!(reject_surface("大谷翔平", Kind::FullName), None);
        assert!(reject_surface("YOASOBI", Kind::FullName).is_some());
        assert!(reject_surface("アドルフォ・バウティスタ", Kind::FullName).is_some());
        assert!(reject_surface("三条市芹山", Kind::Place).is_some());
        assert_eq!(reject_surface("向洋町", Kind::Place), None);
        assert!(reject_surface("第3回", Kind::Common).is_some());
        assert!(reject_surface("あいうえおかきくけこさしす", Kind::Common).is_some());
    }

    #[test]
    fn costs_above_mozc_and_short_dearer() {
        assert!(cost_of(Kind::Common, 10_000, 6) >= 8_000);
        assert!(cost_of(Kind::Common, 5_000, 2) > cost_of(Kind::Common, 5_000, 6));
        assert!(cost_of(Kind::NamePart, 10_000, 3) > cost_of(Kind::Proper, 10_000, 3));
    }
}
