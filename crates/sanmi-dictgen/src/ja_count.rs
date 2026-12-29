//! Word bigram counts for Japanese ranking (`--ja-count`).
//!
//! Reads plain-text corpora (one sentence per line, `corpus/*.txt`),
//! segments each sentence with `sanmi.dict` by the best-cost path whose
//! surfaces spell the known text, and writes:
//!
//! ```text
//! U<TAB>word<TAB>count               unigram counts
//! A<TAB>word1<TAB>word2<TAB>count    adjacent pairs seen at least MIN_ADJ times
//! S<TAB>word1<TAB>word2<TAB>count    content-word pairs skipping particles/auxiliaries
//! ```
//!
//! Sentences identical (after normalisation) to a line of `exclude.tsv`
//! (`reading<TAB>expected`, or a plain sentence) are skipped. The output is
//! statistics only; no sentence is stored.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use sanmi_engine::dict::{Builder, Dictionary, Entry, BIGRAM_ADJ, BIGRAM_SKIP, FLAG_ATTACH};

type Err = Box<dyn std::error::Error>;

/// Adjacent pairs seen fewer times than this are not written.
const MIN_ADJ: u32 = 2;
/// Skip-particle pairs are the homophone signal; keep hapax pairs too so a
/// rare but specific collocation (神→祈る) is not dropped. Adjacent pairs
/// stay at [`MIN_ADJ`] to keep the file smaller.
const MIN_SKIP: u32 = 1;
/// Longest dictionary word tried, in characters.
const MAX_WORD_CHARS: usize = 16;
/// Cost of a character no dictionary word covers.
const UNKNOWN_COST: i32 = 12_000;

/// One dictionary word that can spell a surface span.
#[derive(Clone)]
struct Hit {
    chars: usize,
    lid: u16,
    rid: u16,
    cost: i32,
    surface: String,
}

/// Reverse index: dictionary surfaces, keyed by first character.
struct SurfaceIndex {
    by_first: HashMap<char, Vec<Hit>>,
}

impl SurfaceIndex {
    fn build(dict: &Dictionary) -> Self {
        let mut by_surface: HashMap<String, Hit> = HashMap::new();
        for (_reading, e) in dict.all_entries() {
            keep_cheapest(&mut by_surface, e);
        }
        let mut by_first: HashMap<char, Vec<Hit>> = HashMap::new();
        for hit in by_surface.into_values() {
            if let Some(c) = hit.surface.chars().next() {
                by_first.entry(c).or_default().push(hit);
            }
        }
        for v in by_first.values_mut() {
            v.sort_by(|a, b| b.chars.cmp(&a.chars).then(a.cost.cmp(&b.cost)));
        }
        SurfaceIndex { by_first }
    }
}

fn keep_cheapest(map: &mut HashMap<String, Hit>, e: Entry) {
    let chars = e.surface.chars().count();
    if chars == 0 || chars > MAX_WORD_CHARS {
        return;
    }
    match map.get(&e.surface) {
        Some(old) if old.cost <= e.cost as i32 => {}
        _ => {
            map.insert(
                e.surface.clone(),
                Hit {
                    chars,
                    lid: e.lid,
                    rid: e.rid,
                    cost: e.cost as i32,
                    surface: e.surface,
                },
            );
        }
    }
}

fn is_hiragana_word(surface: &str) -> bool {
    !surface.is_empty()
        && surface
            .chars()
            .all(|c| matches!(c, 'ぁ'..='ゖ' | 'ー' | 'ゝ' | 'ゞ'))
}

/// Best-cost path whose surfaces concatenate to `text`.
fn segment(dict: &Dictionary, index: &SurfaceIndex, text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    if n == 0 {
        return Vec::new();
    }
    let mut best = vec![i32::MAX / 4; n + 1];
    let mut back: Vec<Option<(usize, Hit)>> = vec![None; n + 1];
    best[0] = 0;
    for i in 0..n {
        if best[i] >= i32::MAX / 4 {
            continue;
        }
        let prev_rid = back[i].as_ref().map(|(_, h)| h.rid).unwrap_or(0);
        if let Some(cands) = index.by_first.get(&chars[i]) {
            for hit in cands {
                let j = i + hit.chars;
                if j > n {
                    continue;
                }
                if chars[i..j].iter().copied().ne(hit.surface.chars()) {
                    continue;
                }
                let c = best[i]
                    .saturating_add(dict.conn(prev_rid, hit.lid))
                    .saturating_add(hit.cost);
                if c < best[j] {
                    best[j] = c;
                    back[j] = Some((i, hit.clone()));
                }
            }
        }
        // Always allow a one-character unknown so every sentence is covered.
        let unk = Hit {
            chars: 1,
            lid: dict.unknown_id(),
            rid: dict.unknown_id(),
            cost: UNKNOWN_COST,
            surface: chars[i].to_string(),
        };
        let c = best[i]
            .saturating_add(dict.conn(prev_rid, unk.lid))
            .saturating_add(unk.cost);
        if c < best[i + 1] {
            best[i + 1] = c;
            back[i + 1] = Some((i, unk));
        }
    }
    let mut out = Vec::new();
    let mut j = n;
    while j > 0 {
        let Some((i, hit)) = back[j].clone() else {
            break;
        };
        out.push(hit.surface);
        j = i;
    }
    out.reverse();
    out
}

fn is_punct(surface: &str) -> bool {
    !surface.is_empty()
        && surface.chars().all(|c| {
            c.is_whitespace()
                || c.is_ascii_punctuation()
                || matches!(
                    c,
                    '。' | '、'
                        | '．'
                        | '，'
                        | '！'
                        | '？'
                        | '「'
                        | '」'
                        | '『'
                        | '』'
                        | '（'
                        | '）'
                        | '・'
                        | '…'
                        | '‥'
                        | '〜'
                        | 'ー'
                )
        })
}

fn is_skip(dict: &Dictionary, surface: &str, index: &SurfaceIndex) -> bool {
    if is_punct(surface) {
        return true;
    }
    let Some(c) = surface.chars().next() else {
        return true;
    };
    // Particles and auxiliaries are hiragana. A cheap kanji suffix such as
    // 神 (名詞,接尾) must stay a content word so 神→祈る is counted.
    is_hiragana_word(surface)
        && index
            .by_first
            .get(&c)
            .and_then(|v| v.iter().find(|h| h.surface == surface))
            .is_some_and(|h| dict.flags(h.lid) & FLAG_ATTACH != 0)
}

/// Strip whitespace and surrounding punctuation so corpus lines match.
pub fn normalize_sentence(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    t.trim_matches(|c: char| {
        matches!(
            c,
            '。' | '．'
                | '.'
                | '！'
                | '!'
                | '？'
                | '?'
                | '、'
                | ','
                | '「'
                | '」'
                | '『'
                | '』'
                | '"'
                | '\''
                | '（'
                | '）'
                | '('
                | ')'
        )
    })
    .to_string()
}

fn load_exclude(path: &Path) -> Result<HashSet<String>, Err> {
    let mut set = HashSet::new();
    if !path.is_file() {
        return Ok(set);
    }
    for line in std::fs::read_to_string(path)?.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let expected = line.split_once('\t').map(|(_, e)| e).unwrap_or(line);
        let n = normalize_sentence(expected);
        if !n.is_empty() {
            set.insert(n);
        }
        // Also exclude the reading itself, in case a corpus stored kana.
        if let Some((reading, _)) = line.split_once('\t') {
            let n = normalize_sentence(reading);
            if !n.is_empty() {
                set.insert(n);
            }
        }
    }
    Ok(set)
}

fn bump(map: &mut HashMap<(String, String), u32>, a: &str, b: &str) {
    if a.is_empty() || b.is_empty() {
        return;
    }
    *map.entry((a.to_string(), b.to_string())).or_insert(0) += 1;
}

pub fn run(dir: &Path, output: &Path) -> Result<(), Err> {
    let dict_path = dir.join("sanmi.dict");
    let dict = Dictionary::open(&dict_path).map_err(|e| format!("{}: {e}", dict_path.display()))?;
    let index = SurfaceIndex::build(&dict);
    let exclude = load_exclude(&dir.join("exclude.tsv"))?;

    let mut files: Vec<_> = std::fs::read_dir(dir.join("corpus"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect();
    files.sort();

    let mut adj: HashMap<(String, String), u32> = HashMap::new();
    let mut skip: HashMap<(String, String), u32> = HashMap::new();
    let mut uni: HashMap<String, u32> = HashMap::new();
    let (mut sentences, mut removed, mut tokens) = (0u64, 0u64, 0u64);
    let (mut adj_events, mut skip_events) = (0u64, 0u64);
    for f in &files {
        for line in std::fs::read_to_string(f)?.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            sentences += 1;
            if exclude.contains(&normalize_sentence(line)) {
                removed += 1;
                continue;
            }
            let words = segment(&dict, &index, line);
            tokens += words.len() as u64;
            for w in &words {
                if !w.is_empty() && !is_punct(w) {
                    *uni.entry(w.clone()).or_insert(0) += 1;
                }
            }
            for pair in words.windows(2) {
                if pair[0].is_empty()
                    || pair[1].is_empty()
                    || is_punct(&pair[0])
                    || is_punct(&pair[1])
                {
                    continue;
                }
                bump(&mut adj, &pair[0], &pair[1]);
                adj_events += 1;
            }
            let mut last_content: Option<&str> = None;
            let mut skipped = false;
            for w in &words {
                if is_skip(&dict, w, &index) {
                    skipped = last_content.is_some();
                    continue;
                }
                if let Some(prev) = last_content {
                    if skipped {
                        bump(&mut skip, prev, w);
                        skip_events += 1;
                    }
                }
                last_content = Some(w);
                skipped = false;
            }
        }
    }

    let write_pairs = |out: &mut std::io::BufWriter<std::fs::File>,
                       kind: &str,
                       map: &HashMap<(String, String), u32>,
                       min: u32|
     -> Result<usize, Err> {
        let mut kept: Vec<_> = map.iter().filter(|(_, &c)| c >= min).collect();
        kept.sort();
        for ((a, b), c) in &kept {
            writeln!(out, "{kind}\t{a}\t{b}\t{c}")?;
        }
        Ok(kept.len())
    };

    let mut out = std::io::BufWriter::new(std::fs::File::create(output)?);
    writeln!(
        out,
        "# sanmi Japanese word bigram counts, generated by tools/build_ja_bigram.sh; see tools/ja_bigram_sources.txt"
    )?;
    writeln!(
        out,
        "# excluded {removed} sentences identical to the evaluation corpus after normalisation"
    )?;
    writeln!(out, "N\tA\t{adj_events}")?;
    writeln!(out, "N\tS\t{skip_events}")?;
    let mut unis: Vec<_> = uni.iter().collect();
    unis.sort();
    for (w, c) in unis {
        writeln!(out, "U\t{w}\t{c}")?;
    }
    let adj_kept = write_pairs(&mut out, "A", &adj, MIN_ADJ)?;
    let skip_kept = write_pairs(&mut out, "S", &skip, MIN_SKIP)?;
    out.flush()?;
    println!(
        "wrote {} ({} files, {sentences} sentences, {removed} excluded, {tokens} words, adj {}/{}, skip {}/{})",
        output.display(),
        files.len(),
        adj.len(),
        adj_kept,
        skip.len(),
        skip_kept
    );
    Ok(())
}

/// Adjacent-pair PMI scale, tuned with `sanmi-eval ja`.
pub const ADJ_WEIGHT: f64 = 220.0;
/// Skip-particle PMI scale; the main homophone signal.
pub const SKIP_WEIGHT: f64 = 780.0;
/// Strongest bonus a single pair may apply.
const MAX_BONUS: i16 = 6000;
/// PMI below this is treated as no information (cost 0).
const MIN_PMI: f64 = 0.4;

fn pmi_cost(count: u32, left: u32, right: u32, events: u64, weight: f64) -> Option<i16> {
    if count == 0 || left == 0 || right == 0 || events == 0 {
        return None;
    }
    let pmi = ((count as f64) * (events as f64) / ((left as f64) * (right as f64))).ln();
    if pmi < MIN_PMI {
        return None;
    }
    let v = (weight * pmi).round() as i32;
    Some(-(v.clamp(1, MAX_BONUS as i32) as i16))
}

/// Compile `ja_bigram.tsv` counts into extra Viterbi costs on `b`.
/// Unseen pairs are omitted, so ranking keeps today's cost.
pub fn add_to_builder(b: &mut Builder, tsv: &str) {
    let mut uni: HashMap<String, u32> = HashMap::new();
    let mut adj_n = 0u64;
    let mut skip_n = 0u64;
    for line in tsv.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[..] {
            ["U", w, c] => {
                if let Ok(c) = c.parse::<u32>() {
                    uni.insert(w.to_string(), c);
                }
            }
            ["N", "A", c] => adj_n = c.parse().unwrap_or(0),
            ["N", "S", c] => skip_n = c.parse().unwrap_or(0),
            _ => {}
        }
    }
    for line in tsv.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let [kind, w1, w2, c] = f[..] else {
            continue;
        };
        let Ok(count) = c.parse::<u32>() else {
            continue;
        };
        let (events, weight, tag) = match kind {
            "A" => (adj_n, ADJ_WEIGHT, BIGRAM_ADJ),
            "S" => (skip_n, SKIP_WEIGHT, BIGRAM_SKIP),
            _ => continue,
        };
        let left = uni.get(w1).copied().unwrap_or(0);
        let right = uni.get(w2).copied().unwrap_or(0);
        if let Some(cost) = pmi_cost(count, left, right, events, weight) {
            b.add_bigram(tag, w1, w2, cost);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sanmi_engine::dict::Builder;

    #[test]
    fn normalize_strips_punct_and_space() {
        assert_eq!(normalize_sentence(" 神に祈る。 "), "神に祈る");
        assert_eq!(normalize_sentence("雨が降る"), "雨が降る");
    }

    #[test]
    fn segments_known_surface() {
        let n = 4;
        let mut m = vec![100i16; n * n];
        m[0] = 0;
        let mut b = Builder::new(n, m, 3);
        b.set_flags(2, FLAG_ATTACH);
        b.add("は", 1, 1, 100, "歯");
        b.add("を", 2, 2, 50, "を");
        b.add("みがく", 1, 1, 100, "磨く");
        let d = Dictionary::from_bytes(b.build().unwrap()).unwrap();
        let index = SurfaceIndex::build(&d);
        assert_eq!(segment(&d, &index, "歯を磨く"), ["歯", "を", "磨く"]);
    }

    #[test]
    fn prefers_independent_homograph_for_skip() {
        let n = 5;
        let m = vec![100i16; n * n];
        let mut b = Builder::new(n, m, 4);
        b.set_flags(2, FLAG_ATTACH);
        b.set_flags(3, FLAG_ATTACH);
        // Cheaper suffix 神 must not hide the noun: skip detection ignores
        // kanji attaching words.
        b.add("しん", 3, 3, 10, "神");
        b.add("かみ", 1, 1, 100, "神");
        b.add("に", 2, 2, 10, "に");
        b.add("いのる", 1, 1, 100, "祈る");
        let d = Dictionary::from_bytes(b.build().unwrap()).unwrap();
        let index = SurfaceIndex::build(&d);
        assert!(!is_skip(&d, "神", &index));
        assert!(is_skip(&d, "に", &index));
        assert_eq!(segment(&d, &index, "神に祈る"), ["神", "に", "祈る"]);
    }

    #[test]
    fn real_dict_segments_homophone_sentences() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/dict/sanmi-ja-count.dict");
        if !path.is_file() {
            return;
        }
        let d = Dictionary::open(&path).unwrap();
        let index = SurfaceIndex::build(&d);
        assert_eq!(segment(&d, &index, "神に祈る"), ["神", "に", "祈る"]);
        assert_eq!(segment(&d, &index, "雨が降る"), ["雨", "が", "降る"]);
        assert_eq!(segment(&d, &index, "歯を磨く"), ["歯", "を", "磨く"]);
        assert!(!is_skip(&d, "神", &index));
        assert!(!is_skip(&d, "雨", &index));
        assert!(is_skip(&d, "に", &index));
        assert!(is_skip(&d, "が", &index));
        assert!(is_skip(&d, "を", &index));
    }
}
