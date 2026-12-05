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
//! fst:       toneless pinyin, syllables joined by '\'' ("zhong'guo'ren") -> group offset
//! entries:   per reading: count u16, then count x (cost u16, len u8, surface UTF-8)
//! syllables: every syllable used by the readings, '\n'-separated
//! ```
//!
//! Conversion: the typed letters are matched against the fst. Each syllable
//! of a word is typed either in full (`hao`) or as any prefix that is not
//! itself a full syllable (`h`, `zh`, `zho`; also the one-letter syllables
//! `a`/`e`/`o`), so `nihao`, `nhao`, `nh`, `zgr`
//! and `zhongguor` all work. `z`/`c`/`s` also match `zh`/`ch`/`sh`. A `'`
//! forces a syllable boundary. Words are joined by a unigram lattice and the
//! N best sentences are returned.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use crate::dict::DictError;

const MAGIC: &[u8; 8] = b"SANMIZH\0";
const VERSION: u32 = 1;
const HEADER_LEN: usize = 8 + 4 + 4 + 8 * 6;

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
}

impl fmt::Debug for ZhDictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZhDictionary")
            .field("readings", &self.fst.len())
            .field("syllables", &self.syllables.len())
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
        if b.len() < HEADER_LEN || &b[..8] != MAGIC {
            return Err(DictError("not a sanmi-zh dictionary".into()));
        }
        let version = u32_at(b, 8);
        if version != VERSION {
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
        Ok(ZhDictionary {
            data,
            fst,
            entries,
            syllables,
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

    pub fn len(&self) -> usize {
        self.entries.len()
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
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        let fst_off = HEADER_LEN as u64;
        let entries_off = fst_off + fst_bytes.len() as u64;
        let syl_off = entries_off + blob.len() as u64;
        for v in [
            fst_off,
            fst_bytes.len() as u64,
            entries_off,
            blob.len() as u64,
            syl_off,
            syl_blob.len() as u64,
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&fst_bytes);
        out.extend_from_slice(&blob);
        out.extend_from_slice(&syl_blob);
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

fn punct(c: char) -> char {
    match c {
        ',' => '，',
        '.' => '。',
        '?' => '？',
        '!' => '！',
        ':' => '：',
        ';' => '；',
        '(' => '（',
        ')' => '）',
        '\\' => '、',
        c => c,
    }
}

/// All words found in `input`, plus pass-through edges for every character.
fn edges(dict: Option<&ZhDictionary>, input: &Input) -> Vec<Edge> {
    let n = input.chars.len();
    let mut out = Vec::new();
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
                    };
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
        out.push(Edge {
            start: i,
            end: i + 1,
            cost,
            surface: punct(c).to_string(),
            known: false,
            sylends: vec![i + 1],
        });
    }
    out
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
        let input = Input::with_separator(pinyin, separator);
        let n = input.chars.len();
        if n == 0 {
            return None;
        }
        let edges = edges(dict, &input);
        let mut by_end: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        for (i, e) in edges.iter().enumerate() {
            by_end[e.end].push(i);
        }
        let mut lattice = ZhLattice {
            n,
            letters: input.chars,
            edges,
            by_end,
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

    /// The best conversion of letters `start..end` as phrases (spans). Each
    /// dictionary word is a phrase; runs of unconverted letters and
    /// punctuation form one. Without a dictionary: one phrase.
    pub fn phrases(&self, start: usize, end: usize) -> Vec<(usize, usize)> {
        let end = end.min(self.n);
        if start >= end {
            return Vec::new();
        }
        if !self.has_dict {
            return vec![(start, end)];
        }
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut prev_known = true;
        for ei in self.best_path(start, end) {
            let e = &self.edges[ei];
            match out.last_mut() {
                Some(last) if !e.known && !prev_known => last.1 = e.end,
                _ => out.push((e.start, e.end)),
            }
            prev_known = e.known;
        }
        out
    }

    /// The edges of the best conversion of `start..end`, in order.
    fn best_path(&self, start: usize, end: usize) -> Vec<usize> {
        self.k_best(start, end, 1)
            .into_iter()
            .next()
            .unwrap_or_default()
    }

    /// The `k` best edge paths over `start..end`.
    fn k_best(&self, start: usize, end: usize, k: usize) -> Vec<Vec<usize>> {
        let k = k.max(1);
        // best[p - start] = sorted (cost, edge, rank at edge.start).
        let mut best: Vec<Vec<(u32, usize, usize)>> = vec![Vec::new(); end - start + 1];
        best[0].push((0, usize::MAX, 0));
        for p in start + 1..=end {
            let mut cands: Vec<(u32, usize, usize)> = Vec::new();
            for &ei in &self.by_end[p] {
                let e = &self.edges[ei];
                if e.start < start {
                    continue;
                }
                for (r, &(c, _, _)) in best[e.start - start].iter().enumerate() {
                    cands.push((c + e.cost, ei, r));
                }
            }
            cands.sort_unstable_by_key(|c| (c.0, c.1, c.2));
            cands.truncate(k * 4);
            best[p - start] = cands;
        }
        (0..best[end - start].len())
            .map(|r| {
                let mut path = Vec::new();
                let (mut p, mut rank) = (end, r);
                while p > start {
                    let (_, ei, prev) = best[p - start][rank];
                    path.push(ei);
                    p = self.edges[ei].start;
                    rank = prev;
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
            out.push(raw);
        }
        out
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
    match ZhLattice::with_separator(dict, pinyin, separator) {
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
    }

    fn words(l: &ZhLattice, s: usize, e: usize) -> Vec<String> {
        l.phrases(s, e)
            .into_iter()
            .map(|(a, b)| l.candidates(a, b, 5).remove(0))
            .collect()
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

    #[test]
    fn tones() {
        assert_eq!(strip_tones("zhōng").as_deref(), Some("zhong"));
        assert_eq!(strip_tones("lǜ").as_deref(), Some("lv"));
        assert_eq!(strip_tones("nǚ").as_deref(), Some("nv"));
        assert_eq!(strip_tones("x1"), None);
    }
}
