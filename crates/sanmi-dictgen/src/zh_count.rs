//! Word bigram counts for the Chinese language model (`--zh-count`).
//!
//! Reads plain-text corpora (one sentence per line, `corpus/*.txt` in the
//! source directory), maps traditional characters to simplified ones with
//! OpenCC's `TSCharacters.txt`, segments each run of Han characters into
//! words of the jieba word list (+ `zh_extra.txt`) by the most probable
//! split (as jieba does without its HMM), and writes:
//!
//! ```text
//! U<TAB>word<TAB>count<TAB>distinct followers   every word seen before another
//! B<TAB>word1<TAB>word2<TAB>count               bigrams seen at least MIN_COUNT times
//! ```
//!
//! Bigrams never span punctuation, digits or Latin letters; the first word
//! of each run of Han characters follows `<s>` ([`BOS`]).

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;

use sanmi_engine::zh::BOS;

type Err = Box<dyn std::error::Error>;

/// Longest word tried, in characters.
const MAX_WORD: usize = 8;
/// Bigrams seen fewer times than this are not written (their mass stays in
/// the `U` lines, so the model's backoff is unaffected).
const MIN_COUNT: u32 = 2;

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{2ffff}')
}

/// `word freq ...` lines (jieba `dict.txt`, `zh_extra.txt`).
fn load_words(path: &Path, words: &mut HashMap<String, u64>) -> Result<(), Err> {
    if !path.is_file() {
        return Ok(());
    }
    for line in std::fs::read_to_string(path)?.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut f = line.split_whitespace();
        if let (Some(w), Some(freq)) = (f.next(), f.next().and_then(|x| x.parse::<u64>().ok())) {
            let e = words.entry(w.to_string()).or_insert(0);
            *e = (*e).max(freq);
        }
    }
    Ok(())
}

/// OpenCC `TSCharacters.txt`: `繁<TAB>简 [简2 ...]` -> first simplified form.
fn load_t2s(path: &Path) -> Result<HashMap<char, char>, Err> {
    let mut map = HashMap::new();
    for line in std::fs::read_to_string(path)?.lines() {
        if line.starts_with('#') {
            continue;
        }
        let Some((t, s)) = line.split_once('\t') else {
            continue;
        };
        let (mut tc, mut sc) = (t.chars(), s.split_whitespace().next().unwrap_or("").chars());
        if let (Some(t), None, Some(s), None) = (tc.next(), tc.next(), sc.next(), sc.next()) {
            map.insert(t, s);
        }
    }
    Ok(map)
}

/// Most probable split of `run` into known words; `None` marks a character
/// no word covers.
fn segment(run: &[char], logp: &HashMap<String, f64>, unknown: f64) -> Vec<Option<String>> {
    let n = run.len();
    let mut best = vec![f64::NEG_INFINITY; n + 1];
    let mut back = vec![(0usize, false); n + 1];
    best[0] = 0.0;
    for i in 0..n {
        if best[i] == f64::NEG_INFINITY {
            continue;
        }
        let mut w = String::new();
        for j in i + 1..=n.min(i + MAX_WORD) {
            w.push(run[j - 1]);
            let (s, known) = match logp.get(&w) {
                Some(&lp) => (best[i] + lp, true),
                None if j == i + 1 => (best[i] + unknown, false),
                None => continue,
            };
            if s > best[j] {
                best[j] = s;
                back[j] = (i, known);
            }
        }
    }
    let mut out = Vec::new();
    let mut j = n;
    while j > 0 {
        let (i, known) = back[j];
        out.push(known.then(|| run[i..j].iter().collect()));
        j = i;
    }
    out.reverse();
    out
}

pub fn run(dir: &Path, output: &Path) -> Result<(), Err> {
    let mut words = HashMap::new();
    load_words(&dir.join("dict.txt"), &mut words)?;
    load_words(&dir.join("zh_extra.txt"), &mut words)?;
    let total: f64 = words.values().map(|&f| f.max(1) as f64).sum();
    let logp: HashMap<String, f64> = words
        .into_iter()
        .map(|(w, f)| (w, (f.max(1) as f64 / total).ln()))
        .collect();
    let unknown = (0.5 / total).ln();
    let t2s = load_t2s(&dir.join("TSCharacters.txt"))?;

    let mut files: Vec<_> = std::fs::read_dir(dir.join("corpus"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect();
    files.sort();
    let mut bigrams: HashMap<(String, String), u32> = HashMap::new();
    let (mut sentences, mut tokens) = (0u64, 0u64);
    for f in &files {
        for line in std::fs::read_to_string(f)?.lines() {
            sentences += 1;
            let line: Vec<char> = line.chars().map(|c| *t2s.get(&c).unwrap_or(&c)).collect();
            for run in line.split(|c| !is_han(*c)).filter(|r| !r.is_empty()) {
                let mut seg = vec![Some(BOS.to_string())];
                seg.extend(segment(run, &logp, unknown));
                tokens += seg.len() as u64 - 1;
                for pair in seg.windows(2) {
                    if let (Some(a), Some(b)) = (&pair[0], &pair[1]) {
                        *bigrams.entry((a.clone(), b.clone())).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    // Per left word: total count and distinct followers (before pruning).
    let mut left: BTreeMap<&str, (u64, u32)> = BTreeMap::new();
    for ((a, _), &c) in &bigrams {
        let e = left.entry(a.as_str()).or_insert((0, 0));
        e.0 += c as u64;
        e.1 += 1;
    }
    let mut kept: Vec<(&(String, String), &u32)> =
        bigrams.iter().filter(|(_, &c)| c >= MIN_COUNT).collect();
    kept.sort();
    let mut out = std::io::BufWriter::new(std::fs::File::create(output)?);
    writeln!(
        out,
        "# sanmi Chinese word bigram counts, generated by tools/build_zh_bigram.sh; see tools/zh_bigram_sources.txt"
    )?;
    for (w, (c, n)) in &left {
        writeln!(out, "U\t{w}\t{c}\t{n}")?;
    }
    for ((a, b), c) in &kept {
        writeln!(out, "B\t{a}\t{b}\t{c}")?;
    }
    out.flush()?;
    println!(
        "wrote {} ({} files, {sentences} sentences, {tokens} words, {} bigram types, {} kept)",
        output.display(),
        files.len(),
        bigrams.len(),
        kept.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_by_probability() {
        let logp: HashMap<String, f64> = [
            ("今天", -5.0),
            ("天气", -5.0),
            ("今", -9.0),
            ("天", -7.0),
            ("很", -6.0),
            ("好", -6.0),
        ]
        .into_iter()
        .map(|(w, p)| (w.to_string(), p))
        .collect();
        let run: Vec<char> = "今天天气很好啊".chars().collect();
        let seg = segment(&run, &logp, -20.0);
        let s: Vec<&str> = seg.iter().map(|w| w.as_deref().unwrap_or("?")).collect();
        assert_eq!(s, ["今天", "天气", "很", "好", "?"]);
    }
}
