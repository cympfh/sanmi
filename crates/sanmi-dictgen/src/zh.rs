//! `sanmi-zh.dict` from jieba + pinyin-data + phrase-pinyin-data.

use std::collections::HashMap;
use std::path::Path;

use sanmi_engine::zh::{strip_tones, ZhBuilder, BOS};

/// Extra cost of a non-primary reading of a character.
const SECONDARY_READING_COST: u32 = 300;
/// Extra cost of a reading only found in kHanyuPinyin (mostly archaic).
const ARCHAIC_READING_COST: u32 = 900;
/// Cost of a phrase-pinyin-data phrase missing from jieba, relative to its
/// best split into jieba words (so 中国人 beats 中国+人).
const PHRASE_ONLY_FACTOR: f64 = 0.85;
/// Most readings generated for one word from per-character readings.
const MAX_COMBOS: usize = 16;
/// Absolute discount of the bigram model (interpolated with the word costs).
const DISCOUNT: f64 = 0.75;
/// Bigrams whose cost is within this of the backoff are not stored.
const MIN_BIGRAM_GAIN: f64 = 20.0;

type Err = Box<dyn std::error::Error>;

/// Toneless syllables of a pinyin-data reading; drops vowel-less
/// interjections (`n`, `m`, `hm`, `ng`), which would clash with 简拼.
fn syllable(s: &str) -> Option<String> {
    let t = strip_tones(s.trim())?;
    t.bytes().any(|c| b"aeiouv".contains(&c)).then_some(t)
}

/// `U+4E2D: zhōng,zhòng  # 中` -> per-character readings.
fn load_chars(
    path: &Path,
    map: &mut HashMap<char, Vec<(String, u32)>>,
    extra: u32,
    only_new_chars: bool,
) -> Result<(), Err> {
    for line in std::fs::read_to_string(path)?.lines() {
        let line = line.split('#').next().unwrap_or("");
        let Some((cp, py)) = line.split_once(':') else {
            continue;
        };
        let Some(hex) = cp.trim().strip_prefix("U+") else {
            continue;
        };
        let Some(c) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) else {
            continue;
        };
        if only_new_chars && map.get(&c).is_some_and(|v| !v.is_empty()) {
            continue;
        }
        let v = map.entry(c).or_default();
        for r in py.split(',').filter_map(syllable) {
            if !v.iter().any(|(x, _)| *x == r) {
                // The first reading of the first file is the primary one.
                let cost = if v.is_empty() && extra == 0 {
                    0
                } else {
                    extra.max(SECONDARY_READING_COST)
                };
                v.push((r, cost));
            }
        }
    }
    Ok(())
}

/// `中国: zhōng guó` -> phrase readings (several lines per phrase allowed).
fn load_phrases(path: &Path) -> Result<HashMap<String, Vec<Vec<String>>>, Err> {
    let mut map: HashMap<String, Vec<Vec<String>>> = HashMap::new();
    for line in std::fs::read_to_string(path)?.lines() {
        let line = line.split('#').next().unwrap_or("");
        let Some((w, py)) = line.split_once(':') else {
            continue;
        };
        let syl: Option<Vec<String>> = py.split_whitespace().map(syllable).collect();
        let Some(syl) = syl else { continue };
        if syl.len() != w.trim().chars().count() {
            continue;
        }
        let v = map.entry(w.trim().to_string()).or_default();
        if !v.contains(&syl) {
            v.push(syl);
        }
    }
    Ok(map)
}

/// Readings of a word from per-character readings, with their extra cost.
fn combos(word: &str, chars: &HashMap<char, Vec<(String, u32)>>) -> Vec<(Vec<String>, u32)> {
    let mut out: Vec<(Vec<String>, u32)> = vec![(Vec::new(), 0)];
    for c in word.chars() {
        let Some(rs) = chars.get(&c).filter(|r| !r.is_empty()) else {
            return Vec::new();
        };
        let mut next = Vec::new();
        for (syl, cost) in &out {
            for (r, extra) in rs {
                let mut s = syl.clone();
                s.push(r.clone());
                next.push((s, cost + extra));
            }
        }
        next.sort_by_key(|x| x.1);
        next.truncate(MAX_COMBOS);
        out = next;
    }
    out
}

pub fn run(dir: &Path, output: &Path) -> Result<(), Err> {
    // kMandarin first: its reading is the primary (cheapest) one.
    let mut chars = HashMap::new();
    load_chars(&dir.join("kMandarin.txt"), &mut chars, 0, false)?;
    for f in ["kTGHZ2013.txt", "kXHC1983.txt"] {
        load_chars(&dir.join(f), &mut chars, SECONDARY_READING_COST, false)?;
    }
    load_chars(
        &dir.join("kHanyuPinyin.txt"),
        &mut chars,
        ARCHAIC_READING_COST,
        true,
    )?;
    let phrases = load_phrases(&dir.join("phrase_pinyin.txt"))?;

    let mut words: Vec<(String, u64)> = Vec::new();
    let mut total: u64 = 0;
    for line in std::fs::read_to_string(dir.join("dict.txt"))?.lines() {
        let mut f = line.split_whitespace();
        let (Some(w), Some(freq)) = (f.next(), f.next().and_then(|x| x.parse::<u64>().ok())) else {
            continue;
        };
        total += freq;
        words.push((w.to_string(), freq));
    }
    // sanmi's own additions (tools/zh_extra.txt): everyday words that the
    // news-heavy jieba counts too low, as `word freq`. Raises the frequency.
    let extra_path = dir.join("zh_extra.txt");
    if extra_path.is_file() {
        for line in std::fs::read_to_string(&extra_path)?.lines() {
            let line = line.split('#').next().unwrap_or("");
            let mut f = line.split_whitespace();
            let (Some(w), Some(freq)) = (f.next(), f.next().and_then(|x| x.parse::<u64>().ok()))
            else {
                continue;
            };
            match words.iter_mut().find(|(x, _)| x == w) {
                Some(e) => e.1 = e.1.max(freq),
                None => words.push((w.to_string(), freq)),
            }
        }
    }
    let total = total.max(1) as f64;
    let cost_of = |freq: u64| (-(freq.max(1) as f64 / total).ln() * 100.0).round() as u32;

    // Phrases with known readings that jieba lacks: cost from their best
    // split into jieba words.
    let known: HashMap<&str, u32> = words
        .iter()
        .map(|(w, f)| (w.as_str(), cost_of(*f)))
        .collect();
    let mut phrase_only: Vec<(String, u32)> = Vec::new();
    for w in phrases.keys() {
        if known.contains_key(w.as_str()) || w.chars().count() < 2 {
            continue;
        }
        let cs: Vec<char> = w.chars().collect();
        let mut best = vec![u32::MAX; cs.len() + 1];
        best[0] = 0;
        for i in 0..cs.len() {
            if best[i] == u32::MAX {
                continue;
            }
            for j in i + 1..=cs.len().min(i + 8) {
                let sub: String = cs[i..j].iter().collect();
                if (i, j) == (0, cs.len()) {
                    continue;
                }
                if let Some(c) = known.get(sub.as_str()) {
                    best[j] = best[j].min(best[i] + c);
                }
            }
        }
        if best[cs.len()] != u32::MAX {
            phrase_only.push((
                w.clone(),
                (best[cs.len()] as f64 * PHRASE_ONLY_FACTOR) as u32,
            ));
        }
    }

    let mut b = ZhBuilder::new();
    let bigram_path = dir.join("zh_bigram.tsv");
    if bigram_path.is_file() {
        let mut uni: HashMap<&str, u32> = known.clone();
        for (w, c) in &phrase_only {
            uni.entry(w.as_str()).or_insert(*c);
        }
        add_bigrams(&mut b, &std::fs::read_to_string(&bigram_path)?, &uni);
    }
    let mut skipped = 0;
    let all = words
        .iter()
        .map(|(w, f)| (w.clone(), cost_of(*f)))
        .chain(phrase_only.iter().cloned());
    for (w, base) in all {
        let readings: Vec<(Vec<String>, u32)> = match phrases.get(&w) {
            Some(rs) if w.chars().count() > 1 => rs.iter().map(|r| (r.clone(), 0)).collect(),
            _ => combos(&w, &chars),
        };
        if readings.is_empty() {
            skipped += 1;
            continue;
        }
        for (syl, extra) in readings {
            let syl: Vec<&str> = syl.iter().map(String::as_str).collect();
            b.add(&syl, (base + extra).min(u16::MAX as u32) as u16, &w);
        }
    }
    let n = b.len();
    let nb = b.bigram_len();
    let bytes = b.build()?;
    std::fs::write(output, &bytes)?;
    println!(
        "wrote {} ({} jieba/extra words, {} phrase-only, {} readings, {} bigrams+backoffs, {} skipped, {:.1} MB)",
        output.display(),
        words.len(),
        phrase_only.len(),
        n,
        nb,
        skipped,
        bytes.len() as f64 / 1e6
    );
    Ok(())
}

/// The bigram model from `zh_bigram.tsv` counts (see `zh_count.rs`):
/// absolute discounting interpolated with the word (unigram) probabilities
/// `p(w) = e^(-cost/100)`:
///
/// `p(b|a) = max(c(a,b) - D, 0) / c(a) + λ(a) p(b)`, `λ(a) = D n(a) / c(a)`
///
/// with `n(a)` distinct followers of `a`. `a` may be [`BOS`], the start of
/// a clause. Stored relative to the word cost:
/// backoff `-100 ln λ(a)` and, for counted pairs, `-100 ln (p(b|a) / p(b))`.
fn add_bigrams(b: &mut ZhBuilder, tsv: &str, uni: &HashMap<&str, u32>) {
    let mut left: HashMap<&str, (f64, f64)> = HashMap::new();
    for line in tsv.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if let ["U", w, c, n] = f[..] {
            if let (Ok(c), Ok(n)) = (c.parse::<f64>(), n.parse::<f64>()) {
                if c > 0.0 && (uni.contains_key(w) || w == BOS) {
                    left.insert(w, (c, n));
                }
            }
        }
    }
    let clamp = |x: f64| x.round().clamp(-30000.0, 30000.0) as i16;
    let mut lambda: HashMap<&str, f64> = HashMap::new();
    for (w, (c, n)) in &left {
        let l = (DISCOUNT * n / c).min(1.0);
        lambda.insert(w, l);
        b.add_backoff(w, clamp(-100.0 * l.ln()));
    }
    for line in tsv.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let ["B", w1, w2, c] = f[..] else {
            continue;
        };
        let (Ok(c), Some(&(c1, _)), Some(&l), Some(&u2)) =
            (c.parse::<f64>(), left.get(w1), lambda.get(w1), uni.get(w2))
        else {
            continue;
        };
        let p2 = (-(u2 as f64) / 100.0).exp();
        let ratio = (c - DISCOUNT).max(0.0) / (c1 * p2) + l;
        let cost = -100.0 * ratio.ln();
        let backoff = -100.0 * l.ln();
        if backoff - cost >= MIN_BIGRAM_GAIN {
            b.add_bigram(w1, w2, clamp(cost));
        }
    }
}
