//! Chinese conversion from toneless pinyin, with 简拼 (abbreviated pinyin).
//!
//! The dictionary (`sanmi-zh.dict`) is built by `sanmi-dictgen --zh` from the
//! jieba word list (words + frequencies) and MIT/Unicode-licensed pinyin data,
//! and memory-mapped at run time.
//!
//! Layout (little endian):
//! ```text
//! magic "SANMIZH\0" | version u32 | reserved u32
//! fst_off u64 | fst_len u64 | entries_off u64 | entries_len u64 | syl_off u64 | syl_len u64
//! bigram_off u64 | bigram_len u64                       (version 2 only)
//! fst:       toneless pinyin, syllables joined by '\'' ("zhong'guo'ren") -> group offset
//! entries:   per reading: count u16, then count x (cost u16, len u8, surface UTF-8)
//! syllables: every syllable used by the readings, '\n'-separated
//! bigram:    fst "word1\0word2" -> cost + 32768, "word1\0" -> backoff + 32768
//! ```
//!
//! The bigram section is a word bigram language model on top of the word
//! costs (unigram, `-100 ln p`): after `word1`, the cost of `word2` is its
//! word cost plus the stored bigram cost (negative when the pair is likely),
//! or plus the backoff of `word1` for pairs not stored. Version 1 files have
//! no bigram section and rank by word costs alone.
//!
//! Conversion: the typed letters are matched against the fst. Each syllable
//! of a word is typed either in full (`hao`) or as any prefix that is not
//! itself a full syllable (`h`, `zh`, `zho`; also the one-letter syllables
//! `a`/`e`/`o`), so `nihao`, `nhao`, `nh`, `zgr`
//! and `zhongguor` all work. `z`/`c`/`s` also match `zh`/`ch`/`sh`. A `'`
//! forces a syllable boundary. Words are joined by a lattice scored with the
//! bigram model and the N best sentences are returned. A syllable boundary
//! the letters could also read as one syllable (`xi|an` of `xian`) costs
//! extra unless `'` is typed there.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use crate::dict::DictError;
use crate::jaextra::ExtraDictionary;
use crate::learn::WordIndex;
use crate::numerals;
use crate::punct::PunctMap;

const MAGIC: &[u8; 8] = b"SANMIZH\0";
const VERSION: u32 = 2;
const HEADER_LEN_V1: usize = 8 + 4 + 4 + 8 * 6;
const HEADER_LEN: usize = HEADER_LEN_V1 + 8 * 2;
/// The left word of bigrams at the start of a clause (the start of the
/// input).
pub const BOS: &str = "<s>";
/// Offset added to bigram costs and backoffs stored as fst outputs.
const BIGRAM_BIAS: i64 = 32768;

/// Cost added per syllable typed as an abbreviation.
const ABBREV_COST: u32 = 150;
/// Extra cost for a one-syllable word typed as an abbreviation (so `nh`
/// prefers 你好 over 那+和).
const ABBREV_SINGLE_COST: u32 = 900;
/// Cost added per word (prefers fewer, longer words).
const WORD_COST: u32 = 100;
/// Cost of a letter that no word covers (passed through as is).
const UNKNOWN_COST: u32 = 5000;
/// Longest word, in syllables, considered.
const MAX_SYLLABLES: usize = 12;
/// Bound on fst nodes visited per conversion (worst cases like `shshshsh`).
const VISIT_BUDGET: usize = 400_000;
/// Cost of a syllable boundary inside letters that also read as one
/// syllable (`xi|an` in `xian`), unless `'` was typed there.
const SPLIT_SYLLABLE_COST: u32 = 300;
/// Words ending at a position whose bigrams with the next words are looked
/// up (the cheapest ones), and words starting there.
const BIGRAM_PREV: usize = 32;
const BIGRAM_NEXT: usize = 48;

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
pub struct Slice {
    data: Arc<Backing>,
    range: Range<usize>,
}

impl AsRef<[u8]> for Slice {
    fn as_ref(&self) -> &[u8] {
        &self.data.as_ref().as_ref()[self.range.clone()]
    }
}

/// A loaded Chinese dictionary.
pub struct ZhDictionary {
    data: Arc<Backing>,
    fst: fst::raw::Fst<Slice>,
    entries: Range<usize>,
    syllables: HashSet<String>,
    bigram: Option<fst::Map<Slice>>,
}

impl fmt::Debug for ZhDictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZhDictionary")
            .field("readings", &self.fst.len())
            .field("syllables", &self.syllables.len())
            .field("bigrams", &self.bigram.as_ref().map_or(0, |m| m.len()))
            .finish()
    }
}

/// One word of a reading group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZhEntry {
    pub cost: u16,
    pub surface: String,
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

impl ZhDictionary {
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

    fn from_backing(backing: Backing) -> Result<Self, DictError> {
        let b = backing.as_ref();
        if b.len() < HEADER_LEN_V1 || &b[..8] != MAGIC {
            return Err(DictError("not a sanmi-zh dictionary".into()));
        }
        let version = u32_at(b, 8);
        if version != 1 && version != VERSION || version == VERSION && b.len() < HEADER_LEN {
            return Err(DictError(format!("unsupported zh version {version}")));
        }
        let sec = |k: usize| -> Result<Range<usize>, DictError> {
            let off = usize::try_from(u64_at(b, 16 + k * 16)).ok();
            let len = usize::try_from(u64_at(b, 24 + k * 16)).ok();
            match (off, len) {
                (Some(off), Some(len)) if off.checked_add(len).is_some_and(|e| e <= b.len()) => {
                    Ok(off..off + len)
                }
                _ => Err(DictError("truncated file".into())),
            }
        };
        let fst_range = sec(0)?;
        let entries = sec(1)?;
        let syl = sec(2)?;
        let bigram_range = if version >= 2 { Some(sec(3)?) } else { None };
        let syllables = std::str::from_utf8(&b[syl])
            .map_err(|_| DictError("bad syllable table".into()))?
            .split('\n')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let data = Arc::new(backing);
        let fst = fst::raw::Fst::new(Slice {
            data: data.clone(),
            range: fst_range,
        })
        .map_err(|e| DictError(e.to_string()))?;
        let bigram = match bigram_range {
            Some(range) if !range.is_empty() => Some(
                fst::Map::new(Slice {
                    data: data.clone(),
                    range,
                })
                .map_err(|e| DictError(e.to_string()))?,
            ),
            _ => None,
        };
        Ok(ZhDictionary {
            data,
            fst,
            entries,
            syllables,
            bigram,
        })
    }

    fn bytes(&self) -> &[u8] {
        self.data.as_ref().as_ref()
    }

    /// Whether `s` is a complete pinyin syllable of this dictionary.
    pub fn is_syllable(&self, s: &str) -> bool {
        self.syllables.contains(s)
    }

    /// Words of the group at `offset` (an fst output).
    pub fn entries_at(&self, offset: u64) -> Vec<ZhEntry> {
        let b = &self.bytes()[self.entries.clone()];
        let Ok(mut i) = usize::try_from(offset) else {
            return Vec::new();
        };
        let Some(c) = b.get(i..i.saturating_add(2)) else {
            return Vec::new();
        };
        let count = u16::from_le_bytes([c[0], c[1]]) as usize;
        i += 2;
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let Some(h) = b.get(i..i.saturating_add(3)) else {
                break;
            };
            let cost = u16::from_le_bytes([h[0], h[1]]);
            let len = h[2] as usize;
            i += 3;
            let Some(s) = b.get(i..i.saturating_add(len)) else {
                break;
            };
            out.push(ZhEntry {
                cost,
                surface: String::from_utf8_lossy(s).into_owned(),
            });
            i += len;
        }
        out
    }

    /// Whether the dictionary has a bigram model.
    pub fn has_bigrams(&self) -> bool {
        self.bigram.is_some()
    }

    fn bigram_value(&self, key: &[u8]) -> Option<i32> {
        let v = self.bigram.as_ref()?.get(key)?;
        Some((v as i64 - BIGRAM_BIAS) as i32)
    }

    /// Cost added to any word after `word` that has no bigram with it.
    pub fn backoff(&self, word: &str) -> i32 {
        let mut key = Vec::with_capacity(word.len() + 1);
        key.extend_from_slice(word.as_bytes());
        key.push(0);
        self.bigram_value(&key).unwrap_or(0)
    }

    /// Cost added to `second` after `first` (instead of the backoff), if the
    /// pair is in the model.
    pub fn bigram(&self, first: &str, second: &str) -> Option<i32> {
        if second.is_empty() {
            return None;
        }
        let mut key = Vec::with_capacity(first.len() + 1 + second.len());
        key.extend_from_slice(first.as_bytes());
        key.push(0);
        key.extend_from_slice(second.as_bytes());
        self.bigram_value(&key)
    }

    /// Exact lookup of a reading like `"zhong'guo"`.
    pub fn lookup(&self, reading: &str) -> Vec<ZhEntry> {
        match self.fst.get(reading.as_bytes()) {
            Some(out) => self.entries_at(out.value()),
            None => Vec::new(),
        }
    }
}

/// Builds a `sanmi-zh.dict`.
#[derive(Default)]
pub struct ZhBuilder {
    entries: Vec<(String, u16, String)>,
    /// (key "word1\0word2" or "word1\0", cost)
    bigrams: Vec<(Vec<u8>, i16)>,
}

impl ZhBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `surface` read as `syllables` (toneless, lowercase a-z, `ü` as `v`).
    pub fn add(&mut self, syllables: &[&str], cost: u16, surface: &str) {
        if syllables.is_empty()
            || surface.is_empty()
            || surface.len() > 255
            || syllables
                .iter()
                .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_lowercase()))
        {
            return;
        }
        self.entries
            .push((syllables.join("'"), cost, surface.to_string()));
    }

    /// After `first`, `second` costs `cost` more than its word cost
    /// (negative: a likely pair).
    pub fn add_bigram(&mut self, first: &str, second: &str, cost: i16) {
        if first.is_empty() || second.is_empty() || first.contains('\0') || second.contains('\0') {
            return;
        }
        let mut key = first.as_bytes().to_vec();
        key.push(0);
        key.extend_from_slice(second.as_bytes());
        self.bigrams.push((key, cost));
    }

    /// After `first`, words with no bigram with it cost `cost` more.
    pub fn add_backoff(&mut self, first: &str, cost: i16) {
        if first.is_empty() || first.contains('\0') {
            return;
        }
        let mut key = first.as_bytes().to_vec();
        key.push(0);
        self.bigrams.push((key, cost));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn bigram_len(&self) -> usize {
        self.bigrams.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn build(mut self) -> Result<Vec<u8>, DictError> {
        self.entries
            .sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()).then(a.1.cmp(&b.1)));
        let mut seen = HashSet::new();
        self.entries
            .retain(|(r, _, s)| seen.insert((r.clone(), s.clone())));
        let mut syllables: Vec<&str> = self
            .entries
            .iter()
            .flat_map(|(r, _, _)| r.split('\''))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        syllables.sort_unstable();
        let syl_blob = syllables.join("\n").into_bytes();

        let mut blob = Vec::new();
        let mut map = fst::MapBuilder::memory();
        let mut i = 0;
        while i < self.entries.len() {
            let reading = &self.entries[i].0;
            let mut j = i;
            while j < self.entries.len() && &self.entries[j].0 == reading {
                j += 1;
            }
            let group = &self.entries[i..j.min(i + u16::MAX as usize)];
            map.insert(reading.as_bytes(), blob.len() as u64)
                .map_err(|e| DictError(e.to_string()))?;
            blob.extend_from_slice(&(group.len() as u16).to_le_bytes());
            for (_, cost, s) in group {
                blob.extend_from_slice(&cost.to_le_bytes());
                blob.push(s.len() as u8);
                blob.extend_from_slice(s.as_bytes());
            }
            i = j;
        }
        let fst_bytes = map.into_inner().map_err(|e| DictError(e.to_string()))?;
        self.bigrams.sort();
        self.bigrams.dedup_by(|a, b| a.0 == b.0);
        let bigram_bytes = if self.bigrams.is_empty() {
            Vec::new()
        } else {
            let mut m = fst::MapBuilder::memory();
            for (k, c) in &self.bigrams {
                m.insert(k, (*c as i64 + BIGRAM_BIAS) as u64)
                    .map_err(|e| DictError(e.to_string()))?;
            }
            m.into_inner().map_err(|e| DictError(e.to_string()))?
        };
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        let fst_off = HEADER_LEN as u64;
        let entries_off = fst_off + fst_bytes.len() as u64;
        let syl_off = entries_off + blob.len() as u64;
        let bigram_off = syl_off + syl_blob.len() as u64;
        for v in [
            fst_off,
            fst_bytes.len() as u64,
            entries_off,
            blob.len() as u64,
            syl_off,
            syl_blob.len() as u64,
            bigram_off,
            bigram_bytes.len() as u64,
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&fst_bytes);
        out.extend_from_slice(&blob);
        out.extend_from_slice(&syl_blob);
        out.extend_from_slice(&bigram_bytes);
        Ok(out)
    }
}

/// Removes tone marks: `zhōng` -> `zhong`, `lǜ` -> `lv`. Returns `None` if
/// the result is not plain lowercase a-z.
pub fn strip_tones(s: &str) -> Option<String> {
    let mut out = String::new();
    for c in s.chars() {
        let p = match c {
            'ā' | 'á' | 'ǎ' | 'à' | 'a' => 'a',
            'ē' | 'é' | 'ě' | 'è' | 'ê' | 'e' => 'e',
            'ī' | 'í' | 'ǐ' | 'ì' | 'i' => 'i',
            'ō' | 'ó' | 'ǒ' | 'ò' | 'o' => 'o',
            'ū' | 'ú' | 'ǔ' | 'ù' | 'u' => 'u',
            'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' | 'ü' | 'v' => 'v',
            'ń' | 'ň' | 'ǹ' => 'n',
            'ḿ' => 'm',
            '\u{300}'..='\u{36f}' => continue,
            c if c.is_ascii_alphabetic() => c.to_ascii_lowercase(),
            _ => return None,
        };
        out.push(p);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// A word found in the input: letters `start..end`.
#[derive(Debug, Clone)]
struct Edge {
    start: usize,
    end: usize,
    cost: u32,
    surface: String,
    /// Found in the dictionary (not a pass-through letter).
    known: bool,
    /// Where each syllable of the word ends (the last one is `end`).
    sylends: Vec<usize>,
}

/// The typed input: letters, with forced syllable boundaries from the
/// separator (default `'`).
struct Input {
    chars: Vec<char>,
    /// `boundary[i]`: a separator was typed right before `chars[i]`.
    boundary: Vec<bool>,
}

impl Input {
    fn with_separator(s: &str, separator: Option<char>) -> Self {
        let mut chars = Vec::new();
        let mut boundary = Vec::new();
        let mut pending = false;
        for c in s.chars() {
            if separator == Some(c) {
                pending = true;
                continue;
            }
            chars.push(c);
            boundary.push(pending);
            pending = false;
        }
        Input { chars, boundary }
    }

    fn letter(&self, p: usize) -> Option<u8> {
        let c = *self.chars.get(p)?;
        c.is_ascii_alphabetic()
            .then(|| c.to_ascii_lowercase() as u8)
    }
}

struct Walker<'a> {
    dict: &'a ZhDictionary,
    input: &'a Input,
    start: usize,
    visits: usize,
    /// Where the syllables of the word being walked end so far.
    ends: Vec<usize>,
    /// (end, fst output) -> fewest abbreviated syllables, syllable ends.
    found: HashMap<(usize, u64), (u32, Vec<usize>)>,
}

impl Walker<'_> {
    /// At the start of syllable number `syl` of a word, input position `p`.
    fn syllable_start(
        &mut self,
        node: fst::raw::Node<'_>,
        out: fst::raw::Output,
        p: usize,
        syl: usize,
        abbrev: u32,
    ) {
        if syl >= MAX_SYLLABLES || self.visits > VISIT_BUDGET {
            return;
        }
        let Some(c) = self.input.letter(p) else {
            return;
        };
        if let Some(i) = node.find_input(c) {
            let t = node.transition(i);
            let mut matched = String::new();
            matched.push(c as char);
            self.in_syllable(
                self.dict.fst.node(t.addr),
                out.cat(t.out),
                p + 1,
                syl,
                abbrev,
                &mut matched,
            );
        }
    }

    /// Inside a syllable: `matched` letters typed so far, input at `p`.
    fn in_syllable(
        &mut self,
        node: fst::raw::Node<'_>,
        out: fst::raw::Output,
        p: usize,
        syl: usize,
        abbrev: u32,
        matched: &mut String,
    ) {
        self.visits += 1;
        if self.visits > VISIT_BUDGET {
            return;
        }
        // Keep typing this syllable.
        if p < self.input.chars.len() && !self.input.boundary[p] {
            if let Some(c) = self.input.letter(p) {
                if let Some(i) = node.find_input(c) {
                    let t = node.transition(i);
                    matched.push(c as char);
                    self.in_syllable(
                        self.dict.fst.node(t.addr),
                        out.cat(t.out),
                        p + 1,
                        syl,
                        abbrev,
                        matched,
                    );
                    matched.pop();
                }
            }
        }
        // The typed syllable ends here exactly.
        self.syllable_end(node, out, p, syl, abbrev);
        // An abbreviation: the rest of the syllable is not typed. A typed
        // full syllable abbreviates nothing (`xian` is not `xiang`), except
        // the one-letter ones (`a` for `ai`/`an`, as in `wabj`).
        if matched.len() == 1 || !self.dict.is_syllable(matched) {
            self.skip(node, out, p, syl, abbrev + 1);
        }
    }

    /// Follows untyped letters of an abbreviated syllable.
    fn skip(
        &mut self,
        node: fst::raw::Node<'_>,
        out: fst::raw::Output,
        p: usize,
        syl: usize,
        abbrev: u32,
    ) {
        for t in node.transitions() {
            self.visits += 1;
            if self.visits > VISIT_BUDGET {
                return;
            }
            if t.inp == b'\'' {
                continue;
            }
            let n = self.dict.fst.node(t.addr);
            let o = out.cat(t.out);
            self.syllable_end(n, o, p, syl, abbrev);
            self.skip(n, o, p, syl, abbrev);
        }
    }

    fn syllable_end(
        &mut self,
        node: fst::raw::Node<'_>,
        out: fst::raw::Output,
        p: usize,
        syl: usize,
        abbrev: u32,
    ) {
        self.ends.truncate(syl);
        self.ends.push(p);
        if node.is_final() {
            let v = out.cat(node.final_output()).value();
            let e = self
                .found
                .entry((p, v))
                .or_insert((u32::MAX, self.ends.clone()));
            if abbrev < e.0 {
                *e = (abbrev, self.ends.clone());
            }
        }
        if let Some(i) = node.find_input(b'\'') {
            let t = node.transition(i);
            self.syllable_start(
                self.dict.fst.node(t.addr),
                out.cat(t.out),
                p,
                syl + 1,
                abbrev,
            );
        }
    }
}

/// How a typed symbol reads in a Chinese conversion: the punctuation map
/// (`,` `.` `\`), otherwise the first conversion candidate of the key
/// (full-width `？！（）`, `《` for `<`; `[` stays as typed), so a whole
/// phrase reads like its single marks do.
fn punct(c: char, map: Option<&PunctMap>) -> String {
    let default;
    let m = match map {
        Some(m) => m,
        None => {
            default = PunctMap::zh_default();
            &default
        }
    };
    let mapped = m.map_char(c);
    if m.get(&c.to_string()).is_some() {
        return mapped;
    }
    crate::punct::conversion_alternatives(crate::layout::Language::Chinese, m, c)
        .into_iter()
        .next()
        .unwrap_or(mapped)
}

/// `split[b]`: a syllable boundary right before letter `b` cuts letters
/// that also read as one syllable whose two parts are syllables too
/// (`xi|an` of `xian`, `ji|e` of `jie`; not `fang|an`), and no `'` was
/// typed there.
fn split_boundaries(dict: Option<&ZhDictionary>, input: &Input) -> Vec<bool> {
    let n = input.chars.len();
    let mut split = vec![false; n + 1];
    let Some(dict) = dict else {
        return split;
    };
    let text = |a: usize, b: usize| -> Option<String> {
        (a..b).map(|i| input.letter(i).map(char::from)).collect()
    };
    for (b, item) in split.iter_mut().enumerate().take(n).skip(1) {
        if input.boundary[b] {
            continue;
        }
        'outer: for a in b.saturating_sub(5)..b {
            for c in b + 1..=n.min(a + 6) {
                if (a + 1..c).any(|i| input.boundary[i]) {
                    continue;
                }
                let (Some(whole), Some(left), Some(right)) = (text(a, c), text(a, b), text(b, c))
                else {
                    continue;
                };
                if dict.is_syllable(&whole) && dict.is_syllable(&left) && dict.is_syllable(&right) {
                    *item = true;
                    break 'outer;
                }
            }
        }
    }
    split
}

/// Cost of a learned word: cheaper than a dictionary word of its length, so
/// phrases the user chose come back as one word.
const LEARNED_COST: u32 = 200;
const LEARNED_COST_PER_LETTER: u32 = 30;

/// Splits learned `reading` into syllables the dictionary knows (longest
/// first), as the unit ends for Shift+←/→. `None` if it does not split.
fn split_syllables(dict: &ZhDictionary, reading: &str) -> Option<Vec<usize>> {
    let b = reading.as_bytes();
    let mut ends = Vec::new();
    let mut p = 0;
    while p < b.len() {
        let e = (p + 1..=(p + 6).min(b.len()))
            .rev()
            .find(|&e| dict.is_syllable(&reading[p..e]))?;
        ends.push(e);
        p = e;
    }
    Some(ends)
}

/// Learned words found in `input` as edges.
fn learned_edges(
    dict: Option<&ZhDictionary>,
    input: &Input,
    user: &WordIndex,
    out: &mut Vec<Edge>,
) {
    let n = input.chars.len();
    for start in 0..n {
        let mut reading = String::new();
        for end in start + 1..=n.min(start + 40) {
            let Some(c) = input.letter(end - 1) else {
                break;
            };
            reading.push(c as char);
            if !user.has_prefix(&reading) {
                break;
            }
            let sylends: Vec<usize> = dict
                .and_then(|d| split_syllables(d, &reading))
                .map(|v| v.into_iter().map(|e| start + e).collect())
                .unwrap_or_else(|| vec![end]);
            for (rank, w) in user
                .get(&reading)
                .iter()
                .filter(|w| w.surface != reading)
                .take(3)
                .enumerate()
            {
                out.push(Edge {
                    start,
                    end,
                    cost: LEARNED_COST
                        + LEARNED_COST_PER_LETTER * reading.len().min(12) as u32
                        + rank as u32 * 10,
                    surface: w.surface.clone(),
                    known: true,
                    sylends: sylends.clone(),
                });
            }
        }
    }
}

/// sanmi-dict costs are on the Japanese scale (5000 by default); the
/// Chinese word costs are `-100 ln p`, so they are divided by this.
pub const SANMI_DICT_COST_DIVISOR: u32 = 4;

/// The words of `sanmi-dict-zh.dict` found in `input` as edges. They are
/// peers of the dictionary's words: only their own cost ranks them (the
/// user's learned and registered words are cheaper).
fn extra_edges(
    dict: Option<&ZhDictionary>,
    input: &Input,
    extra: &ExtraDictionary,
    out: &mut Vec<Edge>,
) {
    let n = input.chars.len();
    for start in 0..n {
        let mut reading = String::new();
        for end in start + 1..=n.min(start + 40) {
            let Some(c) = input.letter(end - 1) else {
                break;
            };
            reading.push(c as char);
            if !extra.has_prefix(&reading) {
                break;
            }
            let entries = extra.lookup(&reading);
            if entries.is_empty() {
                continue;
            }
            let sylends: Vec<usize> = dict
                .and_then(|d| split_syllables(d, &reading))
                .map(|v| v.into_iter().map(|e| start + e).collect())
                .unwrap_or_else(|| vec![end]);
            for e in entries {
                out.push(Edge {
                    start,
                    end,
                    cost: WORD_COST + e.cost.max(0) as u32 / SANMI_DICT_COST_DIVISOR,
                    surface: e.surface,
                    known: true,
                    sylends: sylends.clone(),
                });
            }
        }
    }
}

/// All words found in `input`, plus pass-through edges for every character.
/// Splits `start..end` so each punctuation character is its own span
/// and neighbouring non-punctuation stays together.
fn split_range_on_punct(letters: &[char], start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = start;
    while i < end {
        if crate::punct::is_punct_char(letters[i]) {
            out.push((i, i + 1));
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < end && !crate::punct::is_punct_char(letters[j]) {
            j += 1;
        }
        out.push((i, j));
        i = j;
    }
    out
}

fn edges(
    dict: Option<&ZhDictionary>,
    input: &Input,
    split: &[bool],
    user: Option<&WordIndex>,
    punct_map: Option<&PunctMap>,
    extra: Option<&ExtraDictionary>,
) -> Vec<Edge> {
    let n = input.chars.len();
    let mut out = Vec::new();
    if let Some(u) = user.filter(|u| !u.is_empty()) {
        learned_edges(dict, input, u, &mut out);
    }
    if let Some(x) = extra {
        extra_edges(dict, input, x, &mut out);
    }
    if let Some(dict) = dict {
        let mut visits = 0;
        for start in 0..n {
            let mut w = Walker {
                dict,
                input,
                start,
                visits,
                ends: Vec::new(),
                found: HashMap::new(),
            };
            let root = dict.fst.root();
            w.syllable_start(root, fst::raw::Output::zero(), start, 0, 0);
            visits = w.visits;
            let start = w.start;
            // Sorted, so equal-cost conversions always rank the same way.
            let mut found: Vec<_> = w.found.into_iter().collect();
            found.sort_unstable_by_key(|(k, _)| *k);
            for ((end, v), (abbrev, sylends)) in found {
                let extra = WORD_COST
                    + abbrev * ABBREV_COST
                    + if abbrev > 0 && sylends.len() == 1 {
                        ABBREV_SINGLE_COST
                    } else {
                        0
                    }
                    + SPLIT_SYLLABLE_COST
                        * sylends[..sylends.len() - 1]
                            .iter()
                            .filter(|&&b| split[b])
                            .count() as u32;
                for e in dict.entries_at(v) {
                    out.push(Edge {
                        start,
                        end,
                        cost: e.cost as u32 + extra,
                        surface: e.surface,
                        known: true,
                        sylends: sylends.clone(),
                    });
                }
            }
        }
    }
    for (i, &c) in input.chars.iter().enumerate() {
        let cost = if c.is_ascii_alphabetic() {
            UNKNOWN_COST
        } else {
            0
        };
        let numeric_punct = (c == '.' || c == ',')
            && ((i > 0 && input.chars[i - 1].is_ascii_digit())
                || (i + 1 < n && input.chars[i + 1].is_ascii_digit()));
        out.push(Edge {
            start: i,
            end: i + 1,
            cost,
            surface: if numeric_punct {
                c.to_string()
            } else {
                punct(c, punct_map)
            },
            known: false,
            sylends: vec![i + 1],
        });
    }
    out
}

/// The best conversion of a pinyin input, summarized
/// (see [`ZhLattice::best_stats`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZhPathStats {
    /// Sum of the word costs on the path (without bigrams).
    pub cost: i64,
    /// Letters of the input.
    pub letters: usize,
    /// Dictionary words on the path.
    pub words: usize,
    /// Letters no dictionary word covers.
    pub unknown_letters: usize,
}

/// The edges found in a typed input, queryable by range: the basis of
/// phrase-by-phrase conversion (`Ctrl+K` with ←/→ and Shift+←/→).
///
/// Positions are letter indices into the input without its `'` separators.
#[derive(Debug, Clone)]
pub struct ZhLattice {
    n: usize,
    letters: Vec<char>,
    edges: Vec<Edge>,
    by_end: Vec<Vec<usize>>,
    by_start: Vec<Vec<usize>>,
    /// See [`split_boundaries`]: words starting here cost extra.
    split: Vec<bool>,
    /// Per edge: the cost added to the next word when the pair has no
    /// bigram (the backoff of the edge's word).
    backoff: Vec<i32>,
    /// Per edge: (previous edge, cost added instead of its backoff).
    bigrams_in: Vec<Vec<(usize, i32)>>,
    /// Per edge starting at 0: its bigram cost after [`BOS`] (or the
    /// backoff of `BOS`).
    bos: Vec<i32>,
    /// Sorted syllable boundaries of the best conversion (including 0 and
    /// `n`): the units Shift+←/→ resizes a phrase by.
    units: Vec<usize>,
    has_dict: bool,
}

impl ZhLattice {
    /// Reads `pinyin` (letters, `'` separators and punctuation). `None` if
    /// it holds no letters.
    pub fn new(dict: Option<&ZhDictionary>, pinyin: &str) -> Option<Self> {
        Self::with_separator(dict, pinyin, Some('\''))
    }

    /// Like [`new`](Self::new), with a configurable syllable separator.
    pub fn with_separator(
        dict: Option<&ZhDictionary>,
        pinyin: &str,
        separator: Option<char>,
    ) -> Option<Self> {
        Self::with_user(dict, pinyin, separator, None)
    }

    /// Like [`with_separator`](Self::with_separator), with the user's learned
    /// words as extra dictionary entries.
    pub fn with_user(
        dict: Option<&ZhDictionary>,
        pinyin: &str,
        separator: Option<char>,
        user: Option<&WordIndex>,
    ) -> Option<Self> {
        Self::with_user_punct(dict, pinyin, separator, user, None)
    }

    /// [`with_user`] with a punctuation map. `None` uses the default
    /// Chinese full-width table.
    pub fn with_user_punct(
        dict: Option<&ZhDictionary>,
        pinyin: &str,
        separator: Option<char>,
        user: Option<&WordIndex>,
        punct_map: Option<&PunctMap>,
    ) -> Option<Self> {
        Self::with_extra(dict, pinyin, separator, user, punct_map, None)
    }

    /// [`with_user_punct`] plus the Chinese words of sanmi-dict
    /// (`sanmi-dict-zh.dict`), which compete with the dictionary's words
    /// by cost.
    pub fn with_extra(
        dict: Option<&ZhDictionary>,
        pinyin: &str,
        separator: Option<char>,
        user: Option<&WordIndex>,
        punct_map: Option<&PunctMap>,
        extra: Option<&ExtraDictionary>,
    ) -> Option<Self> {
        let input = Input::with_separator(pinyin, separator);
        let n = input.chars.len();
        if n == 0 {
            return None;
        }
        let split = split_boundaries(dict, &input);
        let edges = edges(dict, &input, &split, user, punct_map, extra);
        let mut by_end: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        let mut by_start: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        for (i, e) in edges.iter().enumerate() {
            by_end[e.end].push(i);
            by_start[e.start].push(i);
        }
        let mut backoff = vec![0; edges.len()];
        let mut bigrams_in = vec![Vec::new(); edges.len()];
        let mut bos = vec![0; edges.len()];
        if let Some(d) = dict.filter(|d| d.has_bigrams()) {
            let cheapest = |list: &[usize], k: usize| -> Vec<usize> {
                let mut v: Vec<usize> = list.iter().copied().filter(|&i| edges[i].known).collect();
                v.sort_by_key(|&i| (edges[i].cost, i));
                v.truncate(k);
                v
            };
            let mut cache: HashMap<&str, i32> = HashMap::new();
            for (i, e) in edges.iter().enumerate() {
                if e.known {
                    backoff[i] = *cache
                        .entry(e.surface.as_str())
                        .or_insert_with(|| d.backoff(&e.surface));
                }
            }
            let bos_backoff = d.backoff(BOS);
            for &b in &by_start[0] {
                if edges[b].known {
                    bos[b] = bos_backoff;
                }
            }
            for b in cheapest(&by_start[0], BIGRAM_NEXT) {
                if let Some(c) = d.bigram(BOS, &edges[b].surface) {
                    bos[b] = c;
                }
            }
            for p in 1..n {
                let next = cheapest(&by_start[p], BIGRAM_NEXT);
                for &a in &cheapest(&by_end[p], BIGRAM_PREV) {
                    if backoff[a] == 0 {
                        continue; // a word never seen before another
                    }
                    for &b in &next {
                        if let Some(c) = d.bigram(&edges[a].surface, &edges[b].surface) {
                            bigrams_in[b].push((a, c));
                        }
                    }
                }
            }
        }
        let mut lattice = ZhLattice {
            n,
            letters: input.chars,
            edges,
            by_end,
            by_start,
            split,
            backoff,
            bigrams_in,
            bos,
            units: Vec::new(),
            has_dict: dict.is_some(),
        };
        let mut units = vec![0];
        for e in lattice.best_path(0, n) {
            units.extend(lattice.edges[e].sylends.iter().copied());
        }
        units.sort_unstable();
        units.dedup();
        if !lattice.has_dict {
            units = vec![0, n];
        }
        lattice.units = units;
        Some(lattice)
    }

    /// Number of letters.
    pub fn len(&self) -> usize {
        self.n
    }

    /// The typed character at letter index `i` (separators already removed).
    pub fn input_char(&self, i: usize) -> Option<char> {
        self.letters.get(i).copied()
    }

    /// The typed letters `start..end` (lowercase, without `'`).
    pub fn reading(&self, start: usize, end: usize) -> String {
        let end = end.min(self.n);
        self.letters[start.min(end)..end]
            .iter()
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// The syllable boundaries a phrase can be resized to.
    pub fn units(&self) -> &[usize] {
        &self.units
    }

    /// The next boundary after `end` (`longer`) or before it (not below
    /// `start + 1`), if any.
    pub fn resized_end(&self, start: usize, end: usize, longer: bool) -> Option<usize> {
        if longer {
            self.units.iter().copied().find(|&u| u > end)
        } else {
            self.units
                .iter()
                .rev()
                .copied()
                .find(|&u| u < end && u > start)
        }
    }

    /// The best conversion of letters `start..end` as phrases (spans plus
    /// the surface of the path that chose them). Each dictionary word is a
    /// phrase; runs of unconverted letters form one. Punctuation is always
    /// its own phrase. Without a dictionary: one phrase, unless it contains
    /// punctuation, which still splits it.
    ///
    /// The surface is taken from this range's best path, not from scoring
    /// each span alone: a word that wins because of a bigram with its
    /// neighbour must stay first when the phrase is shown.
    pub fn phrases(&self, start: usize, end: usize) -> Vec<(usize, usize, String)> {
        let end = end.min(self.n);
        if start >= end {
            return Vec::new();
        }
        if !self.has_dict {
            return split_range_on_punct(&self.letters, start, end)
                .into_iter()
                .map(|(s, e)| (s, e, self.letters[s..e].iter().collect()))
                .collect();
        }
        let mut out: Vec<(usize, usize, String)> = Vec::new();
        let mut prev_known = true;
        let mut prev_punct = false;
        for ei in self.best_path(start, end) {
            let e = &self.edges[ei];
            let punct = crate::punct::is_punct_surface(&e.surface);
            match out.last_mut() {
                Some(last) if !e.known && !prev_known && !punct && !prev_punct => {
                    last.1 = e.end;
                    last.2.push_str(&e.surface);
                }
                _ => out.push((e.start, e.end, e.surface.clone())),
            }
            prev_known = e.known;
            prev_punct = punct;
        }
        out
    }

    /// Summary of the best conversion of the whole input: what the smart
    /// conversion (Space) uses to judge how Chinese the keys read.
    pub fn best_stats(&self) -> ZhPathStats {
        let mut s = ZhPathStats {
            letters: self
                .letters
                .iter()
                .filter(|c| c.is_ascii_alphabetic())
                .count(),
            ..ZhPathStats::default()
        };
        for ei in self.best_path(0, self.n) {
            let e = &self.edges[ei];
            s.cost += e.cost as i64;
            if e.known {
                s.words += 1;
            } else {
                s.unknown_letters += (e.start..e.end)
                    .filter(|&i| self.letters[i].is_ascii_alphabetic())
                    .count();
            }
        }
        s
    }

    /// The edges of the best conversion of `start..end`, in order.
    fn best_path(&self, start: usize, end: usize) -> Vec<usize> {
        self.k_best(start, end, 1)
            .into_iter()
            .next()
            .unwrap_or_default()
    }

    /// The `k` best edge paths over `start..end`.
    ///
    /// Viterbi over (position, last word) with the bigram model: a word
    /// costs its own cost plus, after the previous word, the pair's bigram
    /// cost or else the previous word's backoff.
    fn k_best(&self, start: usize, end: usize, k: usize) -> Vec<Vec<usize>> {
        const NONE: usize = usize::MAX;
        let k = k.max(1);
        let keep = k * 4;
        // best[ei] = sorted (cost, previous edge, rank at the previous edge).
        let mut best: HashMap<usize, Vec<(i64, usize, usize)>> = HashMap::new();
        for p in start..end {
            // Ways to reach `p`, with the previous word's backoff added.
            let inbound: Vec<(i64, usize, usize)> = if p == start {
                vec![(0, NONE, 0)]
            } else {
                let mut v = Vec::new();
                for &ei in &self.by_end[p] {
                    if let Some(list) = best.get(&ei) {
                        let b = self.backoff[ei] as i64;
                        v.extend(list.iter().enumerate().map(|(r, x)| (x.0 + b, ei, r)));
                    }
                }
                v.sort_unstable();
                v.truncate(keep);
                v
            };
            if inbound.is_empty() {
                continue;
            }
            for &ei in &self.by_start[p] {
                let e = &self.edges[ei];
                if e.end > end {
                    continue;
                }
                let own = e.cost as i64
                    + if p > start && self.split[p] {
                        SPLIT_SYLLABLE_COST as i64
                    } else {
                        0
                    }
                    + if p == 0 { self.bos[ei] as i64 } else { 0 };
                let mut cands: Vec<(i64, usize, usize)> =
                    inbound.iter().map(|&(c, a, r)| (c + own, a, r)).collect();
                if p > start {
                    for &(a, bc) in &self.bigrams_in[ei] {
                        if let Some(list) = best.get(&a) {
                            for (r, x) in list.iter().enumerate() {
                                let c = x.0 + bc as i64 + own;
                                match cands.iter_mut().find(|y| y.1 == a && y.2 == r) {
                                    Some(y) => y.0 = y.0.min(c),
                                    None => cands.push((c, a, r)),
                                }
                            }
                        }
                    }
                }
                cands.sort_unstable();
                cands.truncate(keep);
                best.insert(ei, cands);
            }
        }
        let mut finals: Vec<(i64, usize, usize)> = Vec::new();
        for &ei in &self.by_end[end] {
            if let Some(list) = best.get(&ei) {
                finals.extend(list.iter().enumerate().map(|(r, x)| (x.0, ei, r)));
            }
        }
        finals.sort_unstable();
        finals.truncate(keep);
        finals
            .into_iter()
            .map(|(_, last, rank)| {
                let mut path = Vec::new();
                let (mut ei, mut r) = (last, rank);
                while ei != NONE {
                    path.push(ei);
                    let (_, prev, pr) = best[&ei][r];
                    ei = prev;
                    r = pr;
                }
                path.reverse();
                path
            })
            .collect()
    }

    /// The `limit` best conversions of letters `start..end`, the typed
    /// letters themselves always among them (last).
    pub fn candidates(&self, start: usize, end: usize, limit: usize) -> Vec<String> {
        let end = end.min(self.n);
        if start >= end || limit == 0 {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for path in self.k_best(start, end, limit) {
            let s: String = path
                .iter()
                .map(|&ei| self.edges[ei].surface.as_str())
                .collect();
            if seen.insert(s.clone()) {
                out.push(s);
                if out.len() >= limit {
                    break;
                }
            }
        }
        let raw: String = self.letters[start..end].iter().collect();
        if !seen.contains(&raw) {
            if out.len() >= limit {
                out.pop();
            }
            out.push(raw.clone());
        }
        numerals::merge_zh(&raw, out)
    }
}

/// The `limit` best conversions of `pinyin` (letters, `'` separators and
/// punctuation). Without a dictionary, only the input itself.
pub fn convert(dict: Option<&ZhDictionary>, pinyin: &str, limit: usize) -> Vec<String> {
    convert_with(dict, pinyin, limit, Some('\''))
}

/// Like [`convert`], with a configurable syllable separator. `None` disables
/// forced boundaries (`'` then stays in the input).
pub fn convert_with(
    dict: Option<&ZhDictionary>,
    pinyin: &str,
    limit: usize,
    separator: Option<char>,
) -> Vec<String> {
    convert_user(dict, pinyin, limit, separator, None)
}

/// [`convert_with`] with the user's learned words.
pub fn convert_user(
    dict: Option<&ZhDictionary>,
    pinyin: &str,
    limit: usize,
    separator: Option<char>,
    user: Option<&WordIndex>,
) -> Vec<String> {
    convert_user_punct(dict, pinyin, limit, separator, user, None)
}

/// [`convert_user`] with a punctuation map. `None` uses the default
/// Chinese full-width table.
pub fn convert_user_punct(
    dict: Option<&ZhDictionary>,
    pinyin: &str,
    limit: usize,
    separator: Option<char>,
    user: Option<&WordIndex>,
    punct_map: Option<&PunctMap>,
) -> Vec<String> {
    match ZhLattice::with_user_punct(dict, pinyin, separator, user, punct_map) {
        Some(l) => l.candidates(0, l.len(), limit),
        None => Vec::new(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tiny dictionary with realistic relative costs.
    pub fn fixture() -> ZhDictionary {
        let mut b = ZhBuilder::new();
        let words: &[(&str, u16, &str)] = &[
            ("ni hao", 1100, "你好"),
            ("ni", 700, "你"),
            ("ni", 1200, "泥"),
            ("hao", 700, "好"),
            ("na", 600, "那"),
            ("he", 450, "和"),
            ("zhong guo", 600, "中国"),
            ("zhong guo ren", 900, "中国人"),
            ("zhong", 800, "中"),
            ("guo", 800, "国"),
            ("ren", 700, "人"),
            ("zai", 600, "在"),
            ("gei", 700, "给"),
            ("bei jing", 800, "北京"),
            ("bei", 800, "被"),
            ("jing", 900, "经"),
            ("bu", 600, "不"),
            ("ji", 850, "几"),
            ("xi an", 1200, "西安"),
            ("xian", 900, "先"),
            ("xi", 1000, "西"),
            ("an", 1000, "安"),
            ("shi", 400, "是"),
            ("si", 1000, "四"),
            ("wo", 500, "我"),
            ("ai", 900, "爱"),
            ("e", 1500, "饿"),
            ("er", 1000, "二"),
            ("lv", 1200, "绿"),
            ("tian an men", 1000, "天安门"),
            ("tian", 800, "天"),
            ("men", 800, "门"),
            ("yue", 700, "月"),
        ];
        for (r, c, s) in words {
            let syl: Vec<&str> = r.split(' ').collect();
            b.add(&syl, *c, s);
        }
        ZhDictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn top(input: &str) -> String {
        let d = fixture();
        convert(Some(&d), input, 10).into_iter().next().unwrap()
    }

    #[test]
    fn roundtrip() {
        let d = fixture();
        assert_eq!(d.lookup("ni'hao")[0].surface, "你好");
        assert_eq!(d.lookup("ni").len(), 2);
        assert!(d.is_syllable("zhong"));
        assert!(!d.is_syllable("zh"));
        assert!(ZhDictionary::from_bytes(b"nope".to_vec()).is_err());
    }

    #[test]
    fn full_pinyin() {
        assert_eq!(top("nihao"), "你好");
        assert_eq!(top("beijing"), "北京");
        assert_eq!(top("zhongguoren"), "中国人");
        assert_eq!(top("woaibeijing"), "我爱北京");
    }

    #[test]
    fn jianpin() {
        assert_eq!(top("nh"), "你好");
        assert_eq!(top("nhao"), "你好");
        assert_eq!(top("nih"), "你好");
        assert_eq!(top("zgr"), "中国人");
        assert_eq!(top("zhgr"), "中国人");
        assert_eq!(top("zhongguor"), "中国人");
        assert_eq!(top("bj"), "北京");
        assert_eq!(top("bjing"), "北京");
    }

    #[test]
    fn separator_and_full_syllables() {
        // A typed full syllable is not an abbreviation of a longer one.
        assert_eq!(top("xian"), "先");
        assert_eq!(top("xi'an"), "西安");
        let d = fixture();
        let c = convert(Some(&d), "xian", 10);
        assert!(c.contains(&"西安".to_string()), "{c:?}");
        // `e` is a full syllable; it does not abbreviate `er`.
        assert_eq!(top("e"), "饿");
        assert_eq!(top("lv"), "绿");
        // A custom separator works the same way.
        let d = fixture();
        assert_eq!(
            convert_with(Some(&d), "xi#an", 10, Some('#'))
                .into_iter()
                .next()
                .unwrap(),
            "西安"
        );
    }

    #[test]
    fn n_best_and_fallbacks() {
        let d = fixture();
        let c = convert(Some(&d), "ni", 10);
        assert_eq!(c[0], "你");
        assert!(c.contains(&"泥".to_string()));
        assert_eq!(c.last().unwrap(), "ni");
        // Unknown letters pass through; punctuation becomes full-width.
        assert_eq!(top("nihaoq"), "你好q");
        assert_eq!(top("nihao,"), "你好，");
        assert_eq!(convert(None, "nihao", 5), vec!["nihao".to_string()]);
        assert!(convert(Some(&d), "", 5).is_empty());
    }

    fn spans(l: &ZhLattice, s: usize, e: usize) -> Vec<(usize, usize)> {
        l.phrases(s, e)
            .into_iter()
            .map(|(a, b, _)| (a, b))
            .collect()
    }

    fn words(l: &ZhLattice, s: usize, e: usize) -> Vec<String> {
        l.phrases(s, e).into_iter().map(|(_, _, t)| t).collect()
    }

    #[test]
    fn splits_into_words() {
        let d = fixture();
        let l = ZhLattice::new(Some(&d), "woaibeijingtiananmen").unwrap();
        assert_eq!(l.len(), 20);
        assert_eq!(
            spans(&l, 0, 20),
            vec![(0, 2), (2, 4), (4, 11), (11, 20)],
            "wo | ai | beijing | tiananmen"
        );
        assert_eq!(words(&l, 0, 20), ["我", "爱", "北京", "天安门"]);
        // Sub-ranges convert on their own.
        assert_eq!(words(&l, 4, 20), ["北京", "天安门"]);
        assert_eq!(l.candidates(0, 2, 5)[0], "我");
        assert_eq!(l.candidates(0, 2, 5).last().unwrap(), "wo");
        // The whole-range candidates are what `convert` returns.
        assert_eq!(
            l.candidates(0, 20, 5),
            convert(Some(&d), "woaibeijingtiananmen", 5)
        );
    }

    #[test]
    fn units_are_syllables_and_jianpin_letters() {
        let d = fixture();
        let l = ZhLattice::new(Some(&d), "woaibeijing").unwrap();
        assert_eq!(l.units(), [0, 2, 4, 7, 11]);
        // Longer: to the next syllable; shorter: to the previous one.
        assert_eq!(l.resized_end(4, 7, true), Some(11));
        assert_eq!(l.resized_end(4, 11, true), None);
        assert_eq!(l.resized_end(4, 11, false), Some(7));
        assert_eq!(l.resized_end(4, 7, false), None);
        // Jianpin: one letter per syllable.
        let j = ZhLattice::new(Some(&d), "wabj").unwrap();
        assert_eq!(j.units(), [0, 1, 2, 3, 4]);
        assert_eq!(words(&j, 0, 4), ["我", "爱", "北京"]);
    }

    /// The fixture plus a bigram model.
    pub(crate) fn fixture_lm() -> ZhDictionary {
        let mut b = ZhBuilder::new();
        for (r, c, w) in [
            ("tai", 600, "太"),
            ("gui", 600, "跪"),
            ("gui", 900, "贵"),
            ("le", 500, "了"),
            ("qing", 700, "清"),
            ("qing", 750, "请"),
            ("zuo", 700, "做"),
            ("zuo", 800, "坐"),
            ("di tie", 1200, "地铁"),
        ] {
            let syl: Vec<&str> = r.split(' ').collect();
            b.add(&syl, c, w);
        }
        b.add_backoff("太", 150);
        b.add_bigram("太", "贵", -500);
        b.add_backoff(BOS, 100);
        b.add_bigram(BOS, "请", -200);
        b.add_backoff("坐", 100);
        b.add_bigram("坐", "地铁", -600);
        ZhDictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    #[test]
    fn bigram_model() {
        let d = fixture_lm();
        assert!(d.has_bigrams());
        assert_eq!(d.bigram("太", "贵"), Some(-500));
        assert_eq!(d.bigram("太", "跪"), None);
        assert_eq!(d.backoff("太"), 150);
        assert_eq!(d.backoff("跪"), 0);
        assert!(!fixture().has_bigrams());
        let top = |s: &str| convert(Some(&d), s, 5).remove(0);
        // Unigram costs alone would pick 跪 / 清 / 做.
        assert_eq!(top("gui"), "跪");
        assert_eq!(top("taigui"), "太贵");
        assert_eq!(top("taiguile"), "太贵了");
        assert_eq!(top("qing"), "请", "clause start");
        assert_eq!(top("zuoditie"), "坐地铁");
        // Sub-ranges start a new clause only at the input start.
        let l = ZhLattice::new(Some(&d), "taigui").unwrap();
        assert_eq!(l.candidates(3, 6, 5)[0], "跪");
        assert_eq!(l.candidates(0, 6, 5)[0], "太贵");
        // The phrases of the best path keep 贵, not the isolated 跪.
        assert_eq!(words(&l, 0, 6), ["太", "贵"]);
        let l = ZhLattice::new(Some(&d), "zuoditie").unwrap();
        assert_eq!(words(&l, 0, l.len()), ["坐", "地铁"]);
    }

    #[test]
    fn split_syllable_costs_extra() {
        let d = fixture();
        let input = Input::with_separator("xianzai", Some('\''));
        let split = split_boundaries(Some(&d), &input);
        assert!(split[2], "xi|an");
        assert!(!split[4], "xian|zai: zai is not part of a syllable with n");
        assert!(!split_boundaries(Some(&d), &Input::with_separator("xi'an", Some('\'')))[2]);
        // `fang|an` is no split of one syllable (`fangan` is none).
        let mut b = ZhBuilder::new();
        for r in ["fang", "an", "fan", "gan"] {
            b.add(&[r], 500, "x");
        }
        let d2 = ZhDictionary::from_bytes(b.build().unwrap()).unwrap();
        assert!(
            !split_boundaries(Some(&d2), &Input::with_separator("fangan", Some('\'')))
                .iter()
                .any(|&x| x)
        );
    }

    #[test]
    fn tones() {
        assert_eq!(strip_tones("zhōng").as_deref(), Some("zhong"));
        assert_eq!(strip_tones("lǜ").as_deref(), Some("lv"));
        assert_eq!(strip_tones("nǚ").as_deref(), Some("nv"));
        assert_eq!(strip_tones("x1"), None);
    }

    #[test]
    fn punctuation_splits_phrases() {
        let d = fixture();
        let l = ZhLattice::new(Some(&d), "nihao,zai").unwrap();
        assert_eq!(words(&l, 0, l.len()), ["你好", "，", "在"]);
        // Unknown letters after a comma do not glue onto it.
        let l = ZhLattice::new(Some(&d), "nihao,qqq").unwrap();
        assert_eq!(words(&l, 0, l.len()), ["你好", "，", "qqq"]);
        let l = ZhLattice::new(None, "ab,cd").unwrap();
        assert_eq!(spans(&l, 0, l.len()), [(0, 2), (2, 3), (3, 5)]);
        assert_eq!(l.candidates(0, l.len(), 3)[0], "ab，cd");
    }

    #[test]
    fn punctuation_map_overrides_fullwidth() {
        let d = fixture();
        let half = crate::punct::PunctMap::from_pairs(crate::punct::ZhPreset::Halfwidth.pairs());
        assert_eq!(
            convert_user_punct(Some(&d), "nihao,", 2, Some('\''), None, Some(&half))[0],
            "你好,"
        );
        // Brackets are not in the map: they read as typed (and are
        // conversion candidates).
        assert_eq!(
            convert_user_punct(Some(&d), "[nihao]", 2, Some('\''), None, Some(&half))[0],
            "[你好]"
        );
    }
}
