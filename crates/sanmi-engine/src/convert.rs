//! Kana-kanji conversion: a lattice over the Japanese view, scored with the
//! dictionary's word and connection costs.
//!
//! The input is the Japanese view ([`KanaView`]): kana mixed with keys that
//! did not become kana (pending or literal letters). Kana match themselves.
//! A run of letters is split into key strings in every possible way, and each
//! key string stands for the kana it can begin ([`KanaTable::reading_options`]),
//! e.g. gogyo `h` = か行 and `kl` = ま行 or `k`+`l` = た行+な行. So
//! consonant-only input and half-typed syllables convert directly.

use std::collections::HashMap;

use crate::dict::{Dictionary, Entry, Slice, FLAG_ATTACH};
use crate::jaextra::ExtraDictionary;
use crate::kana::{is_kana_str, to_katakana, KanaPiece, KanaTable, KanaView};
use crate::learn::WordIndex;
use crate::numerals;

/// Longest key string in a letter run treated as one wildcard.
const MAX_KEYS_PER_SLOT: usize = 4;
/// Longest word, in input units.
const MAX_WORD_UNITS: usize = 16;
/// Most dictionary entries kept per (start, end) span.
const MAX_ENTRIES_PER_SPAN: usize = 40;
/// Cost of a unit with no dictionary word (passed through as is).
const UNKNOWN_KANA_COST: i32 = 9_000;
const UNKNOWN_LETTER_COST: i32 = 20_000;

/// One input unit: a kana character or a key that is not kana yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub text: String,
    pub letter: bool,
}

/// An edge of the input graph: units `from..to` can read as any of `options`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub to: usize,
    pub options: Vec<String>,
}

/// The input as a graph of reading alternatives.
#[derive(Debug, Clone, Default)]
pub struct InputGraph {
    pub units: Vec<Unit>,
    /// `slots[i]`: edges starting at unit `i`.
    pub slots: Vec<Vec<Slot>>,
}

impl InputGraph {
    pub fn new(view: &KanaView, table: Option<&KanaTable>) -> Self {
        let mut units = Vec::new();
        for p in &view.pieces {
            match p {
                KanaPiece::Kana(s) => units.extend(s.chars().map(|c| Unit {
                    text: c.to_string(),
                    letter: false,
                })),
                KanaPiece::Literal(c) => units.push(Unit {
                    text: c.to_string(),
                    letter: true,
                }),
                KanaPiece::Pending(s) => units.extend(s.chars().map(|c| Unit {
                    text: c.to_string(),
                    letter: true,
                })),
            }
        }
        let n = units.len();
        let mut slots: Vec<Vec<Slot>> = vec![Vec::new(); n];
        let mut i = 0;
        while i < n {
            if !units[i].letter {
                slots[i].push(Slot {
                    to: i + 1,
                    options: vec![units[i].text.clone()],
                });
                i += 1;
                continue;
            }
            // A run of letters [i, j).
            let mut j = i;
            while j < n && units[j].letter {
                j += 1;
            }
            if let Some(table) = table {
                for a in i..j {
                    for b in a + 1..=(a + MAX_KEYS_PER_SLOT).min(j) {
                        let keys: String = units[a..b].iter().map(|u| u.text.as_str()).collect();
                        let options = table.reading_options(&keys);
                        if !options.is_empty() {
                            slots[a].push(Slot { to: b, options });
                        }
                    }
                }
            }
            i = j;
        }
        InputGraph { units, slots }
    }

    pub fn len(&self) -> usize {
        self.units.len()
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// The input as plain kana, if it has no letters.
    pub fn plain_kana(&self) -> Option<String> {
        if self.units.iter().any(|u| u.letter) {
            return None;
        }
        Some(self.units.iter().map(|u| u.text.as_str()).collect())
    }
}

#[derive(Debug, Clone)]
struct Node {
    start: usize,
    end: usize,
    lid: u16,
    rid: u16,
    cost: i32,
    surface: String,
    /// Pass-through node (no dictionary word).
    unknown: bool,
}

/// A conversion candidate for the whole input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub cost: i32,
    /// Units covered by the first word.
    pub first_len: usize,
}

/// Collects dictionary words starting at `start`, following every reading
/// alternative of the input graph through the fst.
fn lookup_from(
    fst: &fst::raw::Fst<Slice>,
    entries_at: &dyn Fn(u64) -> Vec<Entry>,
    g: &InputGraph,
    start: usize,
    out: &mut Vec<Node>,
) {
    let mut found: HashMap<(usize, u64), ()> = HashMap::new();
    let mut groups: Vec<(usize, u64)> = Vec::new();
    // Stack: (unit position, fst node address, accumulated output, depth)
    let mut stack = vec![(start, fst.root().addr(), fst::raw::Output::zero(), 0usize)];
    while let Some((pos, addr, acc, depth)) = stack.pop() {
        if pos >= g.len() || depth >= MAX_WORD_UNITS {
            continue;
        }
        for slot in &g.slots[pos] {
            for opt in &slot.options {
                let mut node = fst.node(addr);
                let mut o = acc;
                let mut ok = true;
                for &byte in opt.as_bytes() {
                    match node.find_input(byte) {
                        Some(i) => {
                            let t = node.transition(i);
                            o = o.cat(t.out);
                            node = fst.node(t.addr);
                        }
                        None => {
                            ok = false;
                            break;
                        }
                    }
                }
                if !ok {
                    continue;
                }
                if node.is_final() {
                    let value = o.cat(node.final_output()).value();
                    if found.insert((slot.to, value), ()).is_none() {
                        groups.push((slot.to, value));
                    }
                }
                if !node.is_empty() {
                    stack.push((slot.to, node.addr(), o, depth + (slot.to - pos)));
                }
            }
        }
    }
    // Ordered by end, so ties between equal-cost paths always break the
    // same way (reproducible conversions and dictionary builds).
    let mut by_end: std::collections::BTreeMap<usize, Vec<Node>> = Default::default();
    for (end, value) in groups {
        for e in entries_at(value) {
            by_end.entry(end).or_default().push(Node {
                start,
                end,
                lid: e.lid,
                rid: e.rid,
                cost: e.cost as i32,
                surface: e.surface,
                unknown: false,
            });
        }
    }
    for (_, mut v) in by_end {
        v.sort_by_key(|n| n.cost);
        v.dedup_by(|a, b| a.surface == b.surface && a.lid == b.lid && a.rid == b.rid);
        v.truncate(MAX_ENTRIES_PER_SPAN);
        out.extend(v);
    }
}

/// Cost of a learned phrase the dictionary does not have: this plus a bit
/// per unit, before its bonus.
const LEARNED_BASE_COST: i32 = 2_500;
const LEARNED_BASE_PER_UNIT: i32 = 300;
/// How much cheaper a learned entry is than the same dictionary word:
/// a flat part, plus more for longer phrases (they carry more evidence of
/// the segmentation the user wants) and for repeated use.
const LEARNED_BONUS: i32 = 1_500;
const LEARNED_BONUS_PER_UNIT: i32 = 600;
const LEARNED_BONUS_PER_USE: i32 = 300;
/// How much dearer than the dearest other word of the same span a word of
/// `sanmi-dict.dict` costs.
pub const WORDS_MARGIN: i32 = 300;

/// `nodes[from..]` were just added from `sanmi-dict.dict`, `nodes[base..from]`
/// are the other words starting at the same unit. Raises each new node's
/// cost above every other word with the same end, and drops a word that
/// another dictionary already has for the span.
fn rank_below(nodes: &mut Vec<Node>, base: usize, from: usize) {
    let mut dearest: HashMap<usize, i32> = HashMap::new();
    let mut seen: std::collections::HashSet<(usize, String)> = Default::default();
    for n in &nodes[base..from] {
        let d = dearest.entry(n.end).or_insert(i32::MIN);
        *d = (*d).max(n.cost);
        seen.insert((n.end, n.surface.clone()));
    }
    let added = nodes.split_off(from);
    for mut n in added {
        if seen.contains(&(n.end, n.surface.clone())) {
            continue;
        }
        if let Some(&d) = dearest.get(&n.end) {
            n.cost = n.cost.max(d + WORDS_MARGIN);
        }
        nodes.push(n);
    }
}

/// Learned surfaces tried per reading.
const LEARNED_PER_SPAN: usize = 3;

/// Adds the user's learned words starting at `start` as lattice nodes. A
/// learned phrase (which may span several dictionary words) is one cheap
/// node, so the segmentation the user chose comes back too. Words equal to
/// their reading are only a candidate preference, not a lattice entry.
fn learned_from(
    dict: &Dictionary,
    extra: Option<&ExtraDictionary>,
    g: &InputGraph,
    start: usize,
    user: &WordIndex,
    out: &mut Vec<Node>,
) {
    let mut stack: Vec<(usize, String)> = vec![(start, String::new())];
    let mut seen: Vec<(usize, String)> = Vec::new();
    while let Some((pos, acc)) = stack.pop() {
        if pos >= g.len() || pos - start >= MAX_WORD_UNITS {
            continue;
        }
        for slot in &g.slots[pos] {
            for opt in &slot.options {
                let reading = format!("{acc}{opt}");
                if !user.has_prefix(&reading) {
                    continue;
                }
                if !seen.contains(&(slot.to, reading.clone())) {
                    seen.push((slot.to, reading.clone()));
                    let mut known = dict.lookup(&reading);
                    if let Some(x) = extra {
                        known.extend(x.lookup(&reading));
                    }
                    for (rank, w) in user
                        .get(&reading)
                        .iter()
                        .filter(|w| w.surface != reading)
                        .take(LEARNED_PER_SPAN)
                        .enumerate()
                    {
                        let dict_entry = known.iter().find(|e| e.surface == w.surface);
                        let units = (slot.to - start) as i32;
                        let new_cost = LEARNED_BASE_COST + LEARNED_BASE_PER_UNIT * units;
                        // Cheaper than every dictionary word of this reading, so
                        // the user's choice beats them inside sentences too.
                        let cheapest = known.iter().map(|e| e.cost as i32).min();
                        let (lid, rid, base) = match (dict_entry, known.first()) {
                            (Some(e), _) | (None, Some(e)) => {
                                (e.lid, e.rid, cheapest.unwrap_or(new_cost))
                            }
                            (None, None) => (dict.unknown_id(), dict.unknown_id(), new_cost),
                        };
                        let bonus = LEARNED_BONUS
                            + LEARNED_BONUS_PER_UNIT * units.min(8)
                            + LEARNED_BONUS_PER_USE * (w.count.min(8) as i32 - 1);
                        out.push(Node {
                            start,
                            end: slot.to,
                            lid,
                            rid,
                            cost: base - bonus + rank as i32 * 50,
                            surface: w.surface.clone(),
                            unknown: false,
                        });
                    }
                }
                stack.push((slot.to, reading));
            }
        }
    }
}

const INF: i32 = i32::MAX / 4;

/// Every dictionary word over the input graph, plus a pass-through node per
/// unit so every position stays reachable.
#[derive(Debug, Clone)]
pub struct Lattice {
    n: usize,
    nodes: Vec<Node>,
    by_start: Vec<Vec<usize>>,
}

/// A phrase (文節) of the best path: units `start..end` read as `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Lattice {
    pub fn new(dict: &Dictionary, g: &InputGraph) -> Self {
        Self::new_with(dict, g, None)
    }

    /// Like [`new`](Self::new), with the user's learned words as extra
    /// dictionary entries.
    pub fn new_with(dict: &Dictionary, g: &InputGraph, user: Option<&WordIndex>) -> Self {
        Self::new_full(dict, g, user, None)
    }

    /// Like [`new_with`](Self::new_with), plus the supplementary dictionary
    /// (SudachiDict words Mozc lacks; ignored if its POS ids do not fit
    /// `dict`). Its words cost more than Mozc's, so they fill gaps rather
    /// than replace existing conversions.
    pub fn new_full(
        dict: &Dictionary,
        g: &InputGraph,
        user: Option<&WordIndex>,
        extra: Option<&ExtraDictionary>,
    ) -> Self {
        Self::new_with_words(dict, g, user, extra, None)
    }

    /// Like [`new_full`](Self::new_full), plus `sanmi-dict.dict` (`words`):
    /// the user's own word list for words the other dictionaries lack. A
    /// word of it costs at least [`WORDS_MARGIN`] more than every other
    /// non-learned word of the same reading and span, so it is always the
    /// last candidate of a reading that already has a conversion, and a
    /// name never displaces a common word. A reading nothing else has
    /// keeps its own cost, so the word wins there. (The user dictionary and
    /// learned words still come before everything.)
    pub fn new_with_words(
        dict: &Dictionary,
        g: &InputGraph,
        user: Option<&WordIndex>,
        extra: Option<&ExtraDictionary>,
        words: Option<&ExtraDictionary>,
    ) -> Self {
        let extra = extra.filter(|x| x.fits(dict));
        let words = words.filter(|x| x.fits(dict));
        let n = g.len();
        let mut nodes: Vec<Node> = Vec::new();
        let main_entries = |off: u64| dict.entries_at(off);
        for start in 0..n {
            let base = nodes.len();
            lookup_from(dict.fst(), &main_entries, g, start, &mut nodes);
            if let Some(x) = extra {
                lookup_from(x.fst(), &|off| x.entries_at(off), g, start, &mut nodes);
            }
            if let Some(x) = words {
                let known = nodes.len();
                lookup_from(x.fst(), &|off| x.entries_at(off), g, start, &mut nodes);
                rank_below(&mut nodes, base, known);
            }
            if let Some(u) = user.filter(|u| !u.is_empty()) {
                learned_from(dict, extra, g, start, u, &mut nodes);
            }
            let u = &g.units[start];
            nodes.push(Node {
                start,
                end: start + 1,
                lid: dict.unknown_id(),
                rid: dict.unknown_id(),
                cost: if u.letter {
                    UNKNOWN_LETTER_COST
                } else {
                    UNKNOWN_KANA_COST
                },
                surface: u.text.clone(),
                unknown: true,
            });
        }
        let mut by_start: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, node) in nodes.iter().enumerate() {
            by_start[node.start].push(i);
        }
        Lattice { n, nodes, by_start }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// Backward Viterbi over units `start..end` (BOS before `start`, EOS
    /// after `end`): best cost from each node to EOS and the next node.
    fn backward(
        &self,
        dict: &Dictionary,
        start: usize,
        end: usize,
    ) -> (Vec<i32>, Vec<Option<usize>>) {
        let mut best = vec![INF; self.nodes.len()];
        let mut next: Vec<Option<usize>> = vec![None; self.nodes.len()];
        for s in (start..end).rev() {
            for &i in &self.by_start[s] {
                let node = &self.nodes[i];
                if node.end > end {
                    continue;
                }
                if node.end == end {
                    best[i] = dict.conn(node.rid, 0);
                    continue;
                }
                for &j in &self.by_start[node.end] {
                    if best[j] >= INF {
                        continue;
                    }
                    let c = dict.conn(node.rid, self.nodes[j].lid) + self.nodes[j].cost + best[j];
                    if c < best[i] {
                        best[i] = c;
                        next[i] = Some(j);
                    }
                }
            }
        }
        (best, next)
    }

    /// Paths over `start..end`, best first: the best path, then the best
    /// path for every other first word. Each path is a list of node ids.
    fn paths(
        &self,
        dict: &Dictionary,
        start: usize,
        end: usize,
        limit: usize,
    ) -> Vec<(i32, Vec<usize>)> {
        if start >= end || end > self.n {
            return Vec::new();
        }
        let (best, next) = self.backward(dict, start, end);
        let mut scored: Vec<(i32, usize)> = self.by_start[start]
            .iter()
            .filter(|&&i| best[i] < INF && self.nodes[i].end <= end)
            .map(|&i| {
                (
                    dict.conn(0, self.nodes[i].lid) + self.nodes[i].cost + best[i],
                    i,
                )
            })
            .collect();
        scored.sort();
        let mut out: Vec<(i32, Vec<usize>)> = Vec::new();
        let mut texts: Vec<String> = Vec::new();
        for (cost, i) in scored {
            let mut path = Vec::new();
            let mut cur = Some(i);
            while let Some(k) = cur {
                path.push(k);
                cur = next[k];
            }
            let text = self.text(&path);
            if texts.contains(&text) {
                continue;
            }
            texts.push(text);
            out.push((cost, path));
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    fn text(&self, path: &[usize]) -> String {
        path.iter()
            .map(|&k| self.nodes[k].surface.as_str())
            .collect()
    }

    /// Whole-text candidates over `start..end`, best first.
    pub fn candidates(
        &self,
        dict: &Dictionary,
        start: usize,
        end: usize,
        limit: usize,
    ) -> Vec<Candidate> {
        self.paths(dict, start, end, limit)
            .into_iter()
            .map(|(cost, path)| Candidate {
                text: self.text(&path),
                cost,
                first_len: self.nodes[path[0]].end - start,
            })
            .collect()
    }

    /// Splits the best path over `start..end` into phrases: a word starts a
    /// new phrase unless its POS attaches to the previous one (particles,
    /// auxiliaries, suffixes) or it continues a run of unknown units.
    /// Punctuation is always its own phrase and does not glue onto
    /// neighbouring unknown units.
    pub fn phrases(&self, dict: &Dictionary, start: usize, end: usize) -> Vec<Phrase> {
        let Some((_, path)) = self.paths(dict, start, end, 1).into_iter().next() else {
            return Vec::new();
        };
        let mut out: Vec<Phrase> = Vec::new();
        let mut prev: Option<&Node> = None;
        for &k in &path {
            let node = &self.nodes[k];
            let punct = crate::punct::is_punct_surface(&node.surface);
            let attach = match prev {
                None => false,
                Some(p) if punct || crate::punct::is_punct_surface(&p.surface) => false,
                Some(p) => {
                    (p.unknown && node.unknown)
                        || (!node.unknown && dict.flags(node.lid) & FLAG_ATTACH != 0)
                }
            };
            match out.last_mut() {
                Some(last) if attach => {
                    last.end = node.end;
                    last.text.push_str(&node.surface);
                }
                _ => out.push(Phrase {
                    start: node.start,
                    end: node.end,
                    text: node.surface.clone(),
                }),
            }
            prev = Some(node);
        }
        out
    }
}

/// Converts the input graph. Returns whole-input candidates, best first: the
/// best sentence, then sentences that start with a different first word.
pub fn convert(dict: &Dictionary, g: &InputGraph, limit: usize) -> Vec<Candidate> {
    convert_with(dict, g, limit, None)
}

/// [`convert`] with the user's learned words.
pub fn convert_with(
    dict: &Dictionary,
    g: &InputGraph,
    limit: usize,
    user: Option<&WordIndex>,
) -> Vec<Candidate> {
    Lattice::new_with(dict, g, user).candidates(dict, 0, g.len(), limit)
}

/// [`convert_with`] plus the supplementary dictionary.
pub fn convert_full(
    dict: &Dictionary,
    g: &InputGraph,
    limit: usize,
    user: Option<&WordIndex>,
    extra: Option<&ExtraDictionary>,
) -> Vec<Candidate> {
    Lattice::new_full(dict, g, user, extra).candidates(dict, 0, g.len(), limit)
}

/// Candidates for units `start..end` of a phrase: dictionary conversions
/// (`first` leads if given), then hiragana and katakana when the span is
/// plain kana, then the span as typed.
pub fn span_candidates(
    dict: Option<&Dictionary>,
    lattice: Option<&Lattice>,
    g: &InputGraph,
    start: usize,
    end: usize,
    first: Option<&str>,
    limit: usize,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let push = |s: String, out: &mut Vec<String>| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    if let Some(f) = first {
        push(f.to_string(), &mut out);
    }
    if let (Some(d), Some(l)) = (dict, lattice) {
        for c in l.candidates(d, start, end, limit) {
            push(c.text, &mut out);
        }
    }
    let units = &g.units[start.min(g.len())..end.min(g.len())];
    let typed: String = units.iter().map(|u| u.text.as_str()).collect();
    if !units.iter().any(|u| u.letter) && is_kana_str(&typed) {
        push(typed.clone(), &mut out);
        push(to_katakana(&typed), &mut out);
    }
    push(typed.clone(), &mut out);
    numerals::merge_ja(&typed, out)
}

/// Candidate strings for the input: dictionary conversion (if a dictionary
/// is given), then hiragana and katakana when the input is plain kana, then
/// the view as typed.
pub fn candidates(
    dict: Option<&Dictionary>,
    view: &KanaView,
    table: Option<&KanaTable>,
    limit: usize,
) -> Vec<String> {
    candidates_with(dict, view, table, limit, None)
}

/// [`candidates`] with the user's learned words.
pub fn candidates_with(
    dict: Option<&Dictionary>,
    view: &KanaView,
    table: Option<&KanaTable>,
    limit: usize,
    user: Option<&WordIndex>,
) -> Vec<String> {
    candidates_full(dict, view, table, limit, user, None)
}

/// [`candidates_with`] plus the supplementary dictionary.
pub fn candidates_full(
    dict: Option<&Dictionary>,
    view: &KanaView,
    table: Option<&KanaTable>,
    limit: usize,
    user: Option<&WordIndex>,
    extra: Option<&ExtraDictionary>,
) -> Vec<String> {
    let g = InputGraph::new(view, table);
    let mut out: Vec<String> = Vec::new();
    let push = |s: String, out: &mut Vec<String>| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    if let Some(d) = dict {
        for c in convert_full(d, &g, limit, user, extra) {
            push(c.text, &mut out);
        }
    }
    if let Some(k) = g.plain_kana() {
        if is_kana_str(&k) {
            push(k.clone(), &mut out);
            push(to_katakana(&k), &mut out);
        }
    }
    let typed = view.to_string();
    push(typed.clone(), &mut out);
    numerals::merge_ja(&typed, out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::dict::Builder;

    /// A tiny dictionary. POS ids: 0 BOS/EOS, 1 noun, 2 particle, 3 verb,
    /// 4 unknown.
    pub fn fixture() -> Dictionary {
        let n = 5;
        let mut m = vec![1000i16; n * n];
        let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
        set(0, 1, 0); // BOS -> noun
        set(0, 3, 100); // BOS -> verb
        set(1, 2, 0); // noun -> particle
        set(2, 1, 50); // particle -> noun
        set(2, 3, 0); // particle -> verb
        set(1, 0, 0); // noun -> EOS
        set(3, 0, 0); // verb -> EOS
        set(1, 3, 500); // noun -> verb
        let mut b = Builder::new(n, m, 4);
        b.set_flags(2, crate::dict::FLAG_ATTACH);
        b.add("かんじ", 1, 1, 1000, "漢字");
        b.add("かんじ", 1, 1, 1500, "感じ");
        b.add("かんじ", 1, 1, 3000, "幹事");
        b.add("に", 2, 2, 100, "に");
        b.add("へんかん", 1, 1, 1000, "変換");
        b.add("する", 3, 3, 500, "する");
        b.add("かく", 3, 3, 800, "書く");
        b.add("きく", 3, 3, 900, "聞く");
        b.add("こと", 1, 1, 700, "事");
        b.add("ま", 1, 1, 4000, "間");
        b.add("たな", 1, 1, 3000, "棚");
        b.add("かな", 1, 1, 1000, "仮名");
        b.add("ぼいん", 1, 1, 1000, "母音");
        b.add("びん", 1, 1, 800, "瓶");
        b.add("がつ", 1, 1, 800, "月");
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn kana_view(s: &str) -> KanaView {
        KanaView {
            pieces: vec![KanaPiece::Kana(s.into())],
        }
    }

    fn extra(ids: usize) -> ExtraDictionary {
        let mut b = crate::jaextra::ExtraBuilder::new(ids, crate::jaextra::Meta::new());
        b.add("ちいかわ", 1, 1, 2000, "ちいかわ");
        b.add("きめつ", 1, 1, 2000, "鬼滅");
        // Dearer than the main dictionary's 漢字: never first.
        b.add("かんじ", 1, 1, 2500, "幹児");
        ExtraDictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    #[test]
    fn extra_dictionary_fills_gaps_only() {
        let d = fixture();
        let x = extra(d.ids());
        let g = InputGraph::new(&kana_view("きめつにへんかんする"), None);
        assert_eq!(convert(&d, &g, 1)[0].text, "きめつに変換する");
        assert_eq!(
            convert_full(&d, &g, 1, None, Some(&x))[0].text,
            "鬼滅に変換する"
        );
        let g = InputGraph::new(&kana_view("かんじ"), None);
        let c: Vec<String> = convert_full(&d, &g, 10, None, Some(&x))
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(c[0], "漢字");
        assert!(c.contains(&"幹児".to_string()));
        let view = kana_view("ちいかわにへんかんする");
        let c = candidates_full(Some(&d), &view, None, 3, None, Some(&x));
        assert_eq!(c[0], "ちいかわに変換する");
    }

    fn words(ids: usize) -> ExtraDictionary {
        let mut b = crate::jaextra::ExtraBuilder::new(ids, crate::jaextra::Meta::new());
        // Cheap, but must still rank below the main dictionary's words.
        b.add("かんじ", 1, 1, 100, "幹事長");
        b.add("かんじ", 1, 1, 100, "漢字");
        b.add("ちいかわ", 1, 1, 100, "ちいかわ");
        b.add("らすと", 1, 1, 9000, "Rust");
        ExtraDictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn texts(
        d: &Dictionary,
        input: &str,
        x: Option<&ExtraDictionary>,
        w: Option<&ExtraDictionary>,
    ) -> Vec<String> {
        let g = InputGraph::new(&kana_view(input), None);
        Lattice::new_with_words(d, &g, None, x, w)
            .candidates(d, 0, g.len(), 10)
            .into_iter()
            .map(|c| c.text)
            .collect()
    }

    #[test]
    fn sanmi_dict_ranks_below_existing_candidates() {
        let d = fixture();
        let w = words(d.ids());
        // The reading has main-dictionary words: they stay first, in
        // order, and the new word comes after all of them.
        let c = texts(&d, "かんじ", None, Some(&w));
        assert_eq!(&c[..3], ["漢字", "感じ", "幹事"]);
        assert!(c.contains(&"幹事長".to_string()));
        assert_eq!(c.iter().filter(|t| *t == "漢字").count(), 1);
        // The same word in the supplementary dictionary and here: once.
        let x = extra(d.ids());
        let c = texts(&d, "かんじ", Some(&x), Some(&w));
        assert_eq!(c[0], "漢字");
        assert_eq!(c.iter().filter(|t| *t == "幹児").count(), 1);
        assert!(
            c.iter().position(|t| t == "幹事長") > c.iter().position(|t| t == "幹児"),
            "{c:?}"
        );
        // A reading nothing else has: the word is the conversion.
        let c = texts(&d, "らすとにへんかんする", None, Some(&w));
        assert_eq!(c[0], "Rustに変換する");
        // Turned off or built for other POS ids: no effect.
        assert!(texts(&d, "らすと", None, None).iter().all(|t| t != "Rust"));
        let other = words(d.ids() + 1);
        assert!(texts(&d, "らすと", None, Some(&other))
            .iter()
            .all(|t| t != "Rust"));
    }

    #[test]
    fn extra_dictionary_for_other_ids_is_ignored() {
        let d = fixture();
        let x = extra(d.ids() + 1);
        assert!(!x.fits(&d));
        let g = InputGraph::new(&kana_view("きめつ"), None);
        assert!(convert_full(&d, &g, 5, None, Some(&x))
            .iter()
            .all(|c| c.text != "鬼滅"));
    }

    #[test]
    fn converts_plain_kana_sentence() {
        let d = fixture();
        let g = InputGraph::new(&kana_view("かんじにへんかんする"), None);
        let c = convert(&d, &g, 10);
        assert_eq!(c[0].text, "漢字に変換する");
        // Alternatives with a different first word follow.
        assert!(c.iter().any(|x| x.text == "感じに変換する"));
        assert_eq!(c[0].first_len, 3);
    }

    #[test]
    fn phrases_attach_particles() {
        let d = fixture();
        let g = InputGraph::new(&kana_view("かんじにへんかんする"), None);
        let l = Lattice::new(&d, &g);
        let p: Vec<(usize, usize, String)> = l
            .phrases(&d, 0, g.len())
            .into_iter()
            .map(|p| (p.start, p.end, p.text))
            .collect();
        assert_eq!(
            p,
            vec![
                (0, 4, "漢字に".to_string()),
                (4, 8, "変換".to_string()),
                (8, 10, "する".to_string())
            ]
        );
        // Per-phrase candidates: other readings of the same span.
        let c = span_candidates(Some(&d), Some(&l), &g, 0, 4, Some("漢字に"), 10);
        assert_eq!(c[0], "漢字に");
        assert!(c.contains(&"感じに".to_string()), "{c:?}");
        assert!(c.contains(&"かんじに".to_string()), "{c:?}");
        assert!(c.contains(&"カンジニ".to_string()), "{c:?}");
        // A shorter span.
        let c = span_candidates(Some(&d), Some(&l), &g, 0, 3, None, 10);
        assert_eq!(c[0], "漢字");
    }

    #[test]
    fn unknown_runs_form_one_phrase() {
        let d = fixture();
        let g = InputGraph::new(&kana_view("ぬぬかな"), None);
        let l = Lattice::new(&d, &g);
        let p = l.phrases(&d, 0, g.len());
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!(p[0].text, "ぬぬ");
        assert_eq!(p[1].text, "仮名");
    }

    #[test]
    fn punctuation_splits_unknown_runs() {
        let d = fixture();
        let g = InputGraph::new(&kana_view("ぬぬ、ぬぬかな"), None);
        let l = Lattice::new(&d, &g);
        let p = l.phrases(&d, 0, g.len());
        assert_eq!(
            p.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(),
            ["ぬぬ", "、", "ぬぬ", "仮名"],
            "{p:?}"
        );
        let g = InputGraph::new(&kana_view("かんじ、へんかん"), None);
        let l = Lattice::new(&d, &g);
        let p = l.phrases(&d, 0, g.len());
        assert_eq!(
            p.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(),
            ["漢字", "、", "変換"],
            "{p:?}"
        );
    }

    #[test]
    fn unknown_kana_pass_through() {
        let d = fixture();
        let g = InputGraph::new(&kana_view("ぬ"), None);
        assert_eq!(convert(&d, &g, 5)[0].text, "ぬ");
    }

    #[test]
    fn gogyo_consonant_only_input() {
        // gogyo: h = か行, d = う... `hhd` -> か行 か行 く? Use `hah`+`d`:
        // "かく" typed as `hahd` is full; consonant-only `hh` + vowel-less.
        let d = fixture();
        let t = KanaTable::gogyo();
        // `hh` -> (か行)(か行): 書く (かく), 聞く (きく), 事 is た行 so no.
        let v = t.convert("hh");
        let c = candidates(Some(&d), &v, Some(&t), 10);
        assert!(c.contains(&"書く".to_string()), "{c:?}");
        assert!(c.contains(&"聞く".to_string()), "{c:?}");
        // A vowel narrows: `hah` = か + か行 -> 書く first, no 聞く.
        let v = t.convert("hah");
        let c = candidates(Some(&d), &v, Some(&t), 10);
        assert_eq!(c[0], "書く");
        assert!(!c.contains(&"聞く".to_string()));
    }

    #[test]
    fn gogyo_kl_is_ma_row_or_ta_na() {
        let d = fixture();
        let t = KanaTable::gogyo();
        let v = t.convert("kl");
        let c = candidates(Some(&d), &v, Some(&t), 10);
        assert!(c.contains(&"間".to_string()), "{c:?}");
        assert!(c.contains(&"棚".to_string()), "{c:?}");
    }

    #[test]
    fn pending_tail_is_wildcard() {
        let d = fixture();
        let t = KanaTable::gogyo();
        // `kxa` would be てぁ; `ha` + `l` (pending な行) -> かな
        let v = t.convert("hal");
        assert_eq!(v.to_string(), "かl");
        let c = candidates(Some(&d), &v, Some(&t), 10);
        assert_eq!(c[0], "仮名");
    }

    #[test]
    fn romaji_pending_n() {
        let d = fixture();
        let t = KanaTable::romaji();
        let v = t.convert("kanjinihenkansuru");
        let c = candidates(Some(&d), &v, Some(&t), 10);
        assert_eq!(c[0], "漢字に変換する");
    }

    #[test]
    fn kana_and_katakana_candidates_without_dictionary() {
        let c = candidates(None, &kana_view("かな"), None, 10);
        assert_eq!(c, vec!["かな".to_string(), "カナ".to_string()]);
    }

    #[test]
    fn romaji_separator_keeps_consonant_as_wildcard() {
        let d = fixture();
        let t = KanaTable::romaji();
        // Without a separator the vowel glues: `bin` is びん.
        let c = candidates(Some(&d), &t.convert("bin"), Some(&t), 10);
        assert_eq!(c[0], "瓶", "{c:?}");
        assert!(!c.iter().any(|s| s == "母音"), "{c:?}");
        // `b'in` is ば行 + いん -> 母音. The apostrophe is not in the result.
        let v = t.convert("b'in");
        let c = candidates(Some(&d), &v, Some(&t), 10);
        assert_eq!(c[0], "母音", "{c:?}");
        assert!(!c.iter().any(|s| s.contains('\'')), "{c:?}");
        // Full spelling still works.
        let c = candidates(Some(&d), &t.convert("boin"), Some(&t), 10);
        assert_eq!(c[0], "母音", "{c:?}");
    }
}
