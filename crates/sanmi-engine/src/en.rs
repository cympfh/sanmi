//! English spelling correction for Ctrl+E.
//!
//! The dictionary (`sanmi-en.dict`) is built by `sanmi-dictgen --en` from a
//! word frequency list and memory-mapped at run time. Corrections are only
//! ever *candidates*: the typed spelling is always the first candidate and
//! the default ([`candidates`]).
//!
//! Layout (little endian):
//! ```text
//! magic "SANMIEN\0" | version u32 | reserved u32 | fst_len u64 | fst
//! fst: lowercase word (a-z and `'`) -> frequency count
//! ```
//!
//! Lookup walks the fst like a trie while keeping the rows of a
//! Damerau-Levenshtein (optimal string alignment) table, pruning branches
//! that are already more than 2 edits away, so no extra index is needed and
//! the file stays small. Hits are re-ranked with a weighted distance
//! (adjacent US-QWERTY keys and transpositions are cheaper) and word
//! frequency, and the capitalization of the typed word is kept
//! (`Teh` -> `The`, `TEH` -> `THE`).

use std::fmt;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use crate::dict::DictError;

const MAGIC: &[u8; 8] = b"SANMIEN\0";
const VERSION: u32 = 1;
const HEADER_LEN: usize = 8 + 4 + 4 + 8;
/// Largest edit distance searched.
const MAX_EDITS: usize = 2;
/// Bound on fst nodes visited per lookup.
const VISIT_BUDGET: usize = 300_000;
/// Weighted distance above which a word is not offered.
const MAX_WEIGHTED: f32 = 2.0;
/// Score penalty (in ln-frequency units) per unit of weighted distance.
const DIST_WEIGHT: f32 = 5.0;
/// Extra penalty when the first letter differs (rarely mistyped).
const FIRST_LETTER_PENALTY: f32 = 1.0;
/// A known word gets alternatives only when they are this much more
/// frequent (`form` -> `from`).
const KNOWN_RATIO: f32 = 10.0;
/// Frequency given to contractions (the source list undercounts them).
pub const CONTRACTION_FREQ: u64 = 60_000_000;

/// The shortest typed word that gets corrections.
const MIN_LEN: usize = 2;

enum Backing {
    Mmap(memmap2::Mmap),
    Owned(Vec<u8>),
}

impl AsRef<[u8]> for Backing {
    fn as_ref(&self) -> &[u8] {
        match self {
            Backing::Mmap(m) => m,
            Backing::Owned(v) => v,
        }
    }
}

#[derive(Clone)]
struct Slice {
    data: Arc<Backing>,
    range: Range<usize>,
}

impl AsRef<[u8]> for Slice {
    fn as_ref(&self) -> &[u8] {
        &self.data.as_ref().as_ref()[self.range.clone()]
    }
}

/// A loaded English word list with frequencies.
pub struct EnDictionary {
    map: fst::Map<Slice>,
}

impl fmt::Debug for EnDictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnDictionary")
            .field("words", &self.map.len())
            .finish()
    }
}

/// A suggested correction.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// Lowercase word.
    pub word: String,
    /// Weighted edit distance from the typed word.
    pub distance: f32,
    pub freq: u64,
    score: f32,
}

/// Serializes `entries` (lowercase words with counts) into dictionary bytes.
/// Words may contain only `a-z` and `'`; others are skipped. Duplicates keep
/// the larger count.
pub fn build(entries: impl IntoIterator<Item = (String, u64)>) -> Result<Vec<u8>, DictError> {
    let mut v: Vec<(String, u64)> = entries
        .into_iter()
        .filter(|(w, c)| {
            !w.is_empty()
                && *c > 0
                && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'')
                && w.bytes().any(|b| b.is_ascii_lowercase())
        })
        .map(|(w, c)| {
            let c = if w.contains('\'') {
                c.max(CONTRACTION_FREQ)
            } else {
                c
            };
            (w, c)
        })
        .collect();
    v.sort();
    v.dedup_by(|b, a| {
        if a.0 == b.0 {
            a.1 = a.1.max(b.1);
            true
        } else {
            false
        }
    });
    let mut builder = fst::MapBuilder::memory();
    for (w, c) in &v {
        builder
            .insert(w.as_bytes(), *c)
            .map_err(|e| DictError(e.to_string()))?;
    }
    let fst = builder.into_inner().map_err(|e| DictError(e.to_string()))?;
    let mut out = Vec::with_capacity(HEADER_LEN + fst.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(fst.len() as u64).to_le_bytes());
    out.extend_from_slice(&fst);
    Ok(out)
}

impl EnDictionary {
    /// Memory-maps a dictionary file.
    pub fn open(path: &Path) -> Result<Self, DictError> {
        let file =
            std::fs::File::open(path).map_err(|e| DictError(format!("{}: {e}", path.display())))?;
        // SAFETY: opened read-only; the installer replaces the file only by
        // renaming, never in place.
        let map = unsafe { memmap2::Mmap::map(&file) }
            .map_err(|e| DictError(format!("{}: {e}", path.display())))?;
        Self::from_backing(Backing::Mmap(map))
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, DictError> {
        Self::from_backing(Backing::Owned(bytes))
    }

    /// Builds a dictionary in memory (tests, tools).
    pub fn from_entries(
        entries: impl IntoIterator<Item = (String, u64)>,
    ) -> Result<Self, DictError> {
        Self::from_bytes(build(entries)?)
    }

    fn from_backing(backing: Backing) -> Result<Self, DictError> {
        let b = backing.as_ref();
        if b.len() < HEADER_LEN || &b[..8] != MAGIC {
            return Err(DictError("not a sanmi-en dictionary".into()));
        }
        let version = u32::from_le_bytes(b[8..12].try_into().unwrap());
        if version != VERSION {
            return Err(DictError(format!("unsupported en version {version}")));
        }
        let len = usize::try_from(u64::from_le_bytes(b[16..24].try_into().unwrap()))
            .map_err(|_| DictError("truncated file".into()))?;
        if HEADER_LEN.checked_add(len).is_none_or(|e| e > b.len()) {
            return Err(DictError("truncated file".into()));
        }
        let map = fst::Map::new(Slice {
            data: Arc::new(backing),
            range: HEADER_LEN..HEADER_LEN + len,
        })
        .map_err(|e| DictError(e.to_string()))?;
        Ok(EnDictionary { map })
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The count of a lowercase word, if it is in the list.
    pub fn freq(&self, word: &str) -> Option<u64> {
        self.map.get(word.as_bytes())
    }

    /// The `limit` most frequent words that start with `prefix` (lowercase),
    /// most frequent first (ties alphabetical).
    pub fn most_frequent_with_prefix(&self, prefix: &str, limit: usize) -> Vec<(String, u64)> {
        use fst::{Automaton, IntoStreamer, Streamer};
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        if limit == 0 {
            return Vec::new();
        }
        let aut = fst::automaton::Str::new(prefix).starts_with();
        let mut stream = self.map.search(aut).into_stream();
        // Min-heap on (freq, Reverse(word)): the worst kept entry on top.
        let mut heap: BinaryHeap<Reverse<(u64, Reverse<Vec<u8>>)>> = BinaryHeap::new();
        while let Some((k, v)) = stream.next() {
            let item = Reverse((v, Reverse(k.to_vec())));
            if heap.len() < limit {
                heap.push(item);
            } else if heap.peek().is_some_and(|top| item < *top) {
                heap.pop();
                heap.push(item);
            }
        }
        let mut out: Vec<(u64, Vec<u8>)> = heap
            .into_iter()
            .map(|Reverse((f, Reverse(k)))| (f, k))
            .collect();
        out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        out.into_iter()
            .filter_map(|(f, k)| String::from_utf8(k).ok().map(|w| (w, f)))
            .collect()
    }

    pub fn contains(&self, word: &str) -> bool {
        self.freq(word).is_some()
    }

    /// Words within [`MAX_EDITS`] edits of `typed` (lowercase), unranked.
    fn near(&self, typed: &[u8]) -> Vec<(String, u64)> {
        let n = typed.len();
        let fst = self.map.as_fst();
        let mut out = Vec::new();
        let mut budget = VISIT_BUDGET;
        struct Frame {
            addr: fst::raw::CompiledAddr,
            out: u64,
            word: Vec<u8>,
            prev2: Vec<usize>,
            prev: Vec<usize>,
        }
        let row0: Vec<usize> = (0..=n).collect();
        let mut stack = vec![Frame {
            addr: fst.root().addr(),
            out: 0,
            word: Vec::new(),
            prev2: Vec::new(),
            prev: row0,
        }];
        while let Some(f) = stack.pop() {
            if budget == 0 {
                break;
            }
            budget -= 1;
            let node = fst.node(f.addr);
            if node.is_final() && f.prev[n] <= MAX_EDITS && !f.word.is_empty() {
                let freq = f.out + node.final_output().value();
                if let Ok(w) = String::from_utf8(f.word.clone()) {
                    out.push((w, freq));
                }
            }
            if f.word.len() >= n + MAX_EDITS {
                continue;
            }
            let d = f.word.len() + 1;
            for t in node.transitions() {
                let c = t.inp;
                let mut row = vec![0usize; n + 1];
                row[0] = d;
                for j in 1..=n {
                    let sub = f.prev[j - 1] + usize::from(c != typed[j - 1]);
                    let mut best = sub.min(f.prev[j] + 1).min(row[j - 1] + 1);
                    if d >= 2 && j >= 2 && c == typed[j - 2] && f.word[d - 2] == typed[j - 1] {
                        best = best.min(f.prev2[j - 2] + 1);
                    }
                    row[j] = best;
                }
                let rmin = *row.iter().min().unwrap();
                let pmin = *f.prev.iter().min().unwrap();
                if rmin > MAX_EDITS && pmin > MAX_EDITS {
                    continue;
                }
                let mut word = f.word.clone();
                word.push(c);
                stack.push(Frame {
                    addr: t.addr,
                    out: f.out + t.out.value(),
                    word,
                    prev2: f.prev.clone(),
                    prev: row,
                });
            }
        }
        out
    }

    /// Corrections for a lowercase word, best first (at most `limit`). The
    /// word itself is never included. Empty for words that are too short.
    pub fn suggest(&self, typed: &str, limit: usize) -> Vec<Suggestion> {
        let typed_b = typed.as_bytes();
        if typed_b.len() < MIN_LEN
            || !typed_b
                .iter()
                .all(|b| b.is_ascii_lowercase() || *b == b'\'')
        {
            return Vec::new();
        }
        let known = self.freq(typed);
        // Short words only tolerate one edit.
        let cap = if typed_b.len() <= 3 {
            1.0
        } else {
            MAX_WEIGHTED
        };
        let mut v: Vec<Suggestion> = self
            .near(typed_b)
            .into_iter()
            .filter(|(w, _)| w != typed)
            .filter_map(|(w, freq)| {
                let distance = weighted_distance(typed_b, w.as_bytes());
                if distance > cap {
                    return None;
                }
                if let Some(k) = known {
                    // A real word: only much more frequent near-misses.
                    if distance > 1.0 || (freq as f32) < k as f32 * KNOWN_RATIO {
                        return None;
                    }
                }
                let mut score = (freq as f32).ln() - DIST_WEIGHT * distance;
                if w.as_bytes()[0] != typed_b[0] {
                    score -= FIRST_LETTER_PENALTY;
                }
                Some(Suggestion {
                    word: w,
                    distance,
                    freq,
                    score,
                })
            })
            .collect();
        v.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.word.cmp(&b.word))
        });
        v.truncate(limit);
        v
    }
}

/// US-QWERTY key position (staggered rows).
fn key_pos(c: u8) -> Option<(f32, f32)> {
    const ROWS: [(&[u8], f32); 3] = [
        (b"qwertyuiop", 0.0),
        (b"asdfghjkl", 0.25),
        (b"zxcvbnm", 0.75),
    ];
    for (y, (row, off)) in ROWS.iter().enumerate() {
        if let Some(x) = row.iter().position(|k| *k == c) {
            return Some((x as f32 + off, y as f32));
        }
    }
    None
}

fn adjacent(a: u8, b: u8) -> bool {
    match (key_pos(a), key_pos(b)) {
        (Some((ax, ay)), Some((bx, by))) => {
            let d = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt();
            a != b && d < 1.3
        }
        _ => false,
    }
}

const SUB_ADJACENT: f32 = 0.6;
const TRANSPOSE: f32 = 0.7;
const APOSTROPHE: f32 = 0.3;

fn indel_cost(c: u8) -> f32 {
    if c == b'\'' {
        APOSTROPHE
    } else {
        1.0
    }
}

/// Weighted optimal-string-alignment distance: substitutions of adjacent
/// keys, transpositions and a missing or extra apostrophe are cheaper than
/// other edits.
pub fn weighted_distance(a: &[u8], b: &[u8]) -> f32 {
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0f32; m + 1]; n + 1];
    for i in 1..=n {
        d[i][0] = d[i - 1][0] + indel_cost(a[i - 1]);
    }
    for j in 1..=m {
        d[0][j] = d[0][j - 1] + indel_cost(b[j - 1]);
    }
    for i in 1..=n {
        for j in 1..=m {
            let sub = if a[i - 1] == b[j - 1] {
                0.0
            } else if adjacent(a[i - 1], b[j - 1]) {
                SUB_ADJACENT
            } else {
                1.0
            };
            let mut best = (d[i - 1][j - 1] + sub)
                .min(d[i - 1][j] + indel_cost(a[i - 1]))
                .min(d[i][j - 1] + indel_cost(b[j - 1]));
            if i >= 2 && j >= 2 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(d[i - 2][j - 2] + TRANSPOSE);
            }
            d[i][j] = best;
        }
    }
    d[n][m]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Lower,
    /// `Teh`
    Title,
    /// `TEH`
    Upper,
    /// `tEh`, `iPhone`: left alone.
    Mixed,
}

fn case_of(s: &str) -> Case {
    let letters: Vec<char> = s.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    let upper = letters.iter().filter(|c| c.is_ascii_uppercase()).count();
    if upper == 0 {
        Case::Lower
    } else if upper == letters.len() && letters.len() >= 2 {
        Case::Upper
    } else if upper == 1 && letters[0].is_ascii_uppercase() {
        Case::Title
    } else if upper == letters.len() {
        // A lone capital (`I`): treat as a title-case word.
        Case::Title
    } else {
        Case::Mixed
    }
}

fn apply_case(word: &str, case: Case) -> String {
    match case {
        Case::Lower | Case::Mixed => word.to_string(),
        Case::Upper => word.to_ascii_uppercase(),
        Case::Title => {
            let mut c = word.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Alternatives for one word (no affixes): the best corrections, in the
/// typed capitalization. Empty if the word is fine, unknown to the
/// dictionary with nothing close, or not a plain word.
fn word_suggestions(dict: &EnDictionary, word: &str, limit: usize) -> Vec<String> {
    let case = case_of(word);
    if case == Case::Mixed {
        return Vec::new();
    }
    let lower = word.to_ascii_lowercase();
    dict.suggest(&lower, limit)
        .into_iter()
        .map(|s| apply_case(&s.word, case))
        .collect()
}

/// Candidates for Ctrl+E on the typed run `raw`. The typed spelling is
/// always first (and the default); corrections follow, best first. Leading
/// and trailing punctuation and digits are kept as typed, and each
/// hyphen-separated part of a word is checked on its own (`well-knwon` ->
/// `well-known`). Without a dictionary, or when nothing needs correcting,
/// only the typed spelling is offered.
pub fn candidates(dict: Option<&EnDictionary>, raw: &str, limit: usize) -> Vec<String> {
    let mut out = vec![raw.to_string()];
    let Some(dict) = dict else { return out };
    let is_core = |c: char| c.is_ascii_alphabetic() || c == '\'' || c == '-';
    let start = raw
        .char_indices()
        .find(|(_, c)| c.is_ascii_alphabetic())
        .map(|(i, _)| i);
    let end = raw
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_ascii_alphabetic())
        .map(|(i, c)| i + c.len_utf8());
    let (Some(start), Some(end)) = (start, end) else {
        return out;
    };
    let (prefix, core, suffix) = (&raw[..start], &raw[start..end], &raw[end..]);
    if !core.chars().all(is_core) || core.contains("--") {
        return out;
    }
    let parts: Vec<&str> = core.split('-').collect();
    // Per part: alternatives (the part itself first).
    let alts: Vec<Vec<String>> = parts
        .iter()
        .map(|p| {
            let mut v = vec![p.to_string()];
            if !p.is_empty() {
                v.extend(word_suggestions(dict, p, limit));
            }
            v
        })
        .collect();
    // Vary the first part that has alternatives; the others use theirs
    // best (or stay as typed).
    let Some(vary) = alts.iter().position(|a| a.len() > 1) else {
        return out;
    };
    let mut seen = std::collections::HashSet::new();
    seen.insert(raw.to_string());
    for k in 1..alts[vary].len() {
        let joined = alts
            .iter()
            .enumerate()
            .map(|(i, a)| {
                if i == vary {
                    a[k].as_str()
                } else {
                    a.get(1).unwrap_or(&a[0]).as_str()
                }
            })
            .collect::<Vec<_>>()
            .join("-");
        let full = format!("{prefix}{joined}{suffix}");
        if seen.insert(full.clone()) {
            out.push(full);
        }
        if out.len() >= limit {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict() -> EnDictionary {
        let words: &[(&str, u64)] = &[
            ("the", 23_000_000_000),
            ("then", 900_000_000),
            ("they", 1_000_000_000),
            ("them", 800_000_000),
            ("ten", 300_000_000),
            ("tea", 100_000_000),
            ("receive", 88_000_000),
            ("received", 100_000_000),
            ("believe", 90_000_000),
            ("definitely", 50_000_000),
            ("separate", 60_000_000),
            ("known", 200_000_000),
            ("well", 900_000_000),
            ("from", 1_200_000_000),
            ("form", 100_000_000),
            ("hello", 33_000_000),
            ("world", 800_000_000),
            ("don't", 300_000),
            ("can't", 300_000),
            ("because", 700_000_000),
            ("information", 900_000_000),
            ("to", 20_000_000_000),
            ("of", 13_000_000_000),
            ("tokyo", 13_000_000),
        ];
        EnDictionary::from_entries(words.iter().map(|(w, c)| (w.to_string(), *c))).unwrap()
    }

    fn cands(raw: &str) -> Vec<String> {
        candidates(Some(&dict()), raw, 10)
    }

    #[test]
    fn teh_becomes_the() {
        let c = cands("teh");
        assert_eq!(c[0], "teh");
        assert_eq!(c[1], "the");
    }

    #[test]
    fn recieve_becomes_receive() {
        let c = cands("recieve");
        assert_eq!(c[0], "recieve");
        assert_eq!(c[1], "receive");
    }

    #[test]
    fn raw_is_always_first() {
        for w in ["teh", "recieve", "hello", "zzzzzz", "x", "123", "", "a-b"] {
            assert_eq!(cands(w)[0], w);
        }
        // No dictionary: only the typed spelling.
        assert_eq!(candidates(None, "teh", 10), vec!["teh"]);
    }

    #[test]
    fn capitalization_is_kept() {
        assert_eq!(cands("Teh")[1], "The");
        assert_eq!(cands("TEH")[1], "THE");
        assert_eq!(cands("Recieve")[1], "Receive");
        assert_eq!(cands("RECIEVE")[1], "RECEIVE");
        // Mixed case (`iPhone`-like) is not touched.
        assert_eq!(cands("tEh"), vec!["tEh"]);
    }

    #[test]
    fn known_words_get_no_noise() {
        assert_eq!(cands("the"), vec!["the"]);
        assert_eq!(cands("hello"), vec!["hello"]);
        assert_eq!(cands("Tokyo"), vec!["Tokyo"]);
        assert_eq!(cands("don't"), vec!["don't"]);
    }

    #[test]
    fn known_but_rare_word_offers_the_frequent_neighbor() {
        let c = cands("form");
        assert_eq!(c[0], "form");
        assert!(c.contains(&"from".to_string()), "{c:?}");
    }

    #[test]
    fn missing_apostrophe() {
        assert_eq!(cands("dont")[1], "don't");
        assert_eq!(cands("cant")[1], "can't");
    }

    #[test]
    fn punctuation_and_hyphens() {
        assert_eq!(cands("teh,")[1], "the,");
        assert_eq!(cands("(Teh)")[1], "(The)");
        assert_eq!(cands("well-knwon")[1], "well-known");
        assert_eq!(cands("abc123"), vec!["abc123"]);
    }

    #[test]
    fn short_and_garbage_words_are_left_alone() {
        assert_eq!(cands("q"), vec!["q"]);
        // Pinyin / romaji style input has nothing close.
        assert_eq!(cands("hgnlsksma"), vec!["hgnlsksma"]);
    }

    #[test]
    fn ranking_prefers_frequency_then_nearness() {
        let d = dict();
        let s = d.suggest("hte", 5);
        assert_eq!(s[0].word, "the");
        let s = d.suggest("tje", 5);
        // `j` sits next to `h`: the (adjacent substitution) beats ten/tea.
        assert_eq!(s[0].word, "the");
    }

    #[test]
    fn weighted_distance_basics() {
        assert_eq!(weighted_distance(b"abc", b"abc"), 0.0);
        assert!(weighted_distance(b"teh", b"the") < 1.0);
        assert!(weighted_distance(b"tje", b"the") < 1.0);
        assert_eq!(weighted_distance(b"abc", b"abz"), 1.0);
        assert!(weighted_distance(b"dont", b"don't") < 0.5);
    }

    #[test]
    fn file_format_roundtrip() {
        let bytes = build([("abc".to_string(), 5), ("it's".to_string(), 1)]).unwrap();
        let d = EnDictionary::from_bytes(bytes).unwrap();
        assert_eq!(d.freq("abc"), Some(5));
        assert_eq!(d.freq("it's"), Some(CONTRACTION_FREQ));
        assert!(EnDictionary::from_bytes(b"nope".to_vec()).is_err());
    }
}

#[cfg(test)]
mod real_dictionary_tests {
    use super::*;

    /// Runs against `target/dict/sanmi-en.dict` when it has been built
    /// (`tools/build_en_dict.sh`); skipped otherwise.
    #[test]
    fn real_dictionary_examples() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/dict/sanmi-en.dict");
        let Ok(d) = EnDictionary::open(&p) else {
            eprintln!("skipped: {} not built", p.display());
            return;
        };
        let c = |w: &str| candidates(Some(&d), w, 9);
        assert_eq!(c("teh")[..2], ["teh", "the"]);
        assert_eq!(c("recieve")[..2], ["recieve", "receive"]);
        assert_eq!(c("Teh")[1], "The");
        assert_eq!(c("TEH")[1], "THE");
        assert_eq!(c("dont")[1], "don't");
        assert_eq!(c("hello"), ["hello"]);
        assert_eq!(c("the"), ["the"]);
    }
}
