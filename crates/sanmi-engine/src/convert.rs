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

use crate::dict::{Dictionary, Entry, Slice, BIGRAM_ADJ, BIGRAM_SKIP, FLAG_ATTACH, FLAG_DEPENDENT};
use crate::jaextra::ExtraDictionary;
use crate::kana::{is_kana_str, to_katakana, KanaPiece, KanaTable, KanaView};
use crate::learn::WordIndex;
use crate::numerals;
use crate::seg::{Boundaries, Verdict};

/// Longest key string in a letter run treated as one wildcard.
const MAX_KEYS_PER_SLOT: usize = 4;
/// Longest word, in input units.
const MAX_WORD_UNITS: usize = 16;
/// Most dictionary entries kept per (start, end) span.
const MAX_ENTRIES_PER_SPAN: usize = 40;
/// Cost of a unit with no dictionary word (passed through as is).
const UNKNOWN_KANA_COST: i32 = 9_000;
/// Extra cost of a dependent word (a verb or noun that only follows another,
/// an auxiliary) as the first word of the input. See [`Lattice::head_penalty`].
const HEAD_DEPENDENT_PENALTY: i32 = 3_000;
/// Paths kept per first word of a conversion (see [`Lattice::paths`]).
const FIRST_WORD_VARIANTS: usize = 2;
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
    /// Full learning bonus when the left context matches (0 otherwise).
    learn_full: i32,
    /// Weakened bonus when the left context does not match.
    learn_weak: i32,
    /// Left-hand surfaces recorded for this learned word.
    learn_contexts: Vec<String>,
    /// User-dictionary words ignore context and keep the full bonus.
    learn_always: bool,
    /// Rival cost plus rank tie-break, before the learning discount.
    learn_rival: i32,
    /// Cheapest dictionary cost of this surface, or `i32::MAX` if none.
    learn_dict_low: i32,
    /// Unboosted cost of the cheapest entry of this surface.
    learn_unboosted_low: i32,
    learn_count: u32,
}

impl Node {
    fn plain(
        start: usize,
        end: usize,
        lid: u16,
        rid: u16,
        cost: i32,
        surface: String,
        unknown: bool,
    ) -> Self {
        Node {
            start,
            end,
            lid,
            rid,
            cost,
            surface,
            unknown,
            learn_full: 0,
            learn_weak: 0,
            learn_contexts: Vec::new(),
            learn_always: false,
            learn_rival: 0,
            learn_dict_low: i32::MAX,
            learn_unboosted_low: 0,
            learn_count: 0,
        }
    }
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
            by_end.entry(end).or_default().push(Node::plain(
                start,
                end,
                e.lid,
                e.rid,
                e.cost as i32,
                e.surface,
                false,
            ));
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
/// How much cheaper a learned entry is than the best ordinary conversion of
/// the same units: more for longer phrases (they carry more evidence of the
/// segmentation the user wants) and for repeated use. There is no flat part:
/// a flat bonus per entry rewards splitting a word into learned pieces (every
/// piece gets it), which broke words the dictionary keeps whole (こうほ ->
/// 光|補).
const LEARNED_BONUS_PER_UNIT: i32 = 600;
const LEARNED_BONUS_PER_USE: i32 = 300;
/// Learned surfaces tried per reading.
const LEARNED_PER_SPAN: usize = 3;
/// Unmatched-context bonus is this fraction of the full bonus.
const LEARNED_UNMATCHED_DIV: i32 = 3;
/// Short learned words (this many units or fewer) without a matching
/// context are weakened again so they do not beat dictionary connections.
const LEARNED_SHORT_UNITS: i32 = 2;
/// After this many uses, an unmatched word keeps at least half the full
/// bonus so long-time histories without a context file stay useful.
const LEARNED_STRONG_COUNT: u32 = 2;

/// Full learning bonus: length plus repeated use.
fn learned_full_bonus(units: i32, count: u32) -> i32 {
    LEARNED_BONUS_PER_UNIT * units.min(8) + LEARNED_BONUS_PER_USE * (count.min(8) as i32 - 1)
}

/// Bonus when the left context does not match (or was never recorded).
fn learned_weak_bonus(full: i32, units: i32, count: u32) -> i32 {
    let mut weak = full / LEARNED_UNMATCHED_DIV;
    if units <= LEARNED_SHORT_UNITS {
        weak /= 2;
    }
    if count >= LEARNED_STRONG_COUNT {
        let floor = (full / 2).max(LEARNED_BONUS_PER_UNIT * units.min(8) / 2);
        weak = weak.max(floor);
    }
    if units > LEARNED_SHORT_UNITS {
        // Long phrases keep a strong length bonus even without context.
        weak = weak.max(full / 2);
    }
    weak.clamp(0, full)
}

/// True when `n` writes its input units as hiragana or katakana.
fn kana_self(g: &InputGraph, n: &Node) -> bool {
    let typed: String = g.units[n.start..n.end]
        .iter()
        .map(|u| u.text.as_str())
        .collect();
    !g.units[n.start..n.end].iter().any(|u| u.letter)
        && (n.surface == typed || n.surface == to_katakana(&typed))
}

/// How hiragana-identical nodes take part in [`ordinary_cost`].
#[derive(Clone, Copy)]
enum KanaSelf {
    /// Keep every dictionary node, including particles whose surface is the
    /// reading (`を`, `に`, `が`, …). Needed so a learned phrase can take its
    /// left and right POS ids from the words it is written with.
    Keep,
    /// Drop a kana spelling of the *whole* span: it costs nothing, so a
    /// learned word priced against it would be nearly free. Partial kana
    /// words (a trailing `を` or `に`) stay; without them the span often has
    /// no cover at all.
    DropWholeSpan,
}

/// Learned node cost: `base` minus the learning bonus, plus a rank tie-break.
fn learned_node_cost(base: i32, bonus: i32, tie: i32) -> i32 {
    base.saturating_sub(bonus).saturating_add(tie)
}

/// Options for [`ordinary_cost`]: which kana-identical nodes to keep, and
/// an optional surface the path must spell.
#[derive(Clone, Copy)]
struct OrdinaryCover<'a> {
    kana: KanaSelf,
    surface: Option<&'a str>,
}

/// The cheapest ordinary conversion of units `start..end` on its own (the
/// words and the connections between them, not the ends), with the first
/// word's left id and the last word's right id.
///
/// `cover.surface`, when given, keeps only paths whose concatenated surfaces
/// equal that string, so a learned phrase takes POS ids from the words it is
/// written with rather than from a cheaper homophone path.
fn ordinary_cost(
    dict: &Dictionary,
    g: &InputGraph,
    nodes: &[Node],
    start: usize,
    end: usize,
    keep: &dyn Fn(&Node) -> bool,
    cover: OrdinaryCover<'_>,
) -> Option<(i32, u16, u16)> {
    if start >= end {
        return None;
    }
    let span = end - start;
    let mut by_start: Vec<Vec<&Node>> = vec![Vec::new(); span];
    for n in nodes {
        if n.unknown || n.start < start || n.end > end || !keep(n) {
            continue;
        }
        if matches!(cover.kana, KanaSelf::DropWholeSpan)
            && n.start == start
            && n.end == end
            && kana_self(g, n)
        {
            continue;
        }
        by_start[n.start - start].push(n);
    }
    cheapest_cover(dict, start, end, &by_start, cover.surface)
}

/// Cheapest cover of `start..end` from `by_start`, optionally limited to
/// paths whose surfaces concatenate to `surface`.
fn cheapest_cover(
    dict: &Dictionary,
    start: usize,
    end: usize,
    by_start: &[Vec<&Node>],
    surface: Option<&str>,
) -> Option<(i32, u16, u16)> {
    let span = end - start;
    // Surface matching tracks how many bytes of `surface` the path has
    // written. Without a target the second axis is unused (width 1).
    let cols = surface.map(|s| s.len() + 1).unwrap_or(1);
    let mut best: Vec<Vec<Option<(i32, u16, u16)>>> = vec![vec![None; cols]; span + 1];
    for pos in start..end {
        let off = pos - start;
        let consumed_upto = if surface.is_some() { cols } else { 1 };
        for consumed in 0..consumed_upto {
            if pos != start && best[off][consumed].is_none() {
                continue;
            }
            if pos == start && consumed != 0 {
                continue;
            }
            for n in &by_start[off] {
                let next_consumed = if let Some(target) = surface {
                    if consumed > target.len()
                        || !target[consumed..].starts_with(n.surface.as_str())
                    {
                        continue;
                    }
                    consumed + n.surface.len()
                } else {
                    0
                };
                let (cost, first) = if pos == start {
                    (n.cost, n.lid)
                } else {
                    let Some((c, first, last)) = best[off][consumed] else {
                        continue;
                    };
                    (
                        c.saturating_add(dict.conn(last, n.lid))
                            .saturating_add(n.cost),
                        first,
                    )
                };
                let slot = &mut best[n.end - start][next_consumed];
                if slot.is_none_or(|(old, _, _)| cost < old) {
                    *slot = Some((cost, first, n.rid));
                }
            }
        }
    }
    match surface {
        Some(target) => best[span][target.len()],
        None => best[span][0],
    }
}

/// Rival cost of units `start..end`: prefer a cover that is not the kana
/// spelling of the whole span, and fall back to any dictionary cover.
fn ordinary_rival_cost(
    dict: &Dictionary,
    g: &InputGraph,
    nodes: &[Node],
    start: usize,
    end: usize,
    keep: &dyn Fn(&Node) -> bool,
) -> Option<(i32, u16, u16)> {
    ordinary_cost(
        dict,
        g,
        nodes,
        start,
        end,
        keep,
        OrdinaryCover {
            kana: KanaSelf::DropWholeSpan,
            surface: None,
        },
    )
    .or_else(|| {
        ordinary_cost(
            dict,
            g,
            nodes,
            start,
            end,
            keep,
            OrdinaryCover {
                kana: KanaSelf::Keep,
                surface: None,
            },
        )
    })
}

/// POS ids of a learned phrase: the best path whose surfaces spell `surface`,
/// otherwise the best dictionary cover of the reading.
fn learned_phrase_ids(
    dict: &Dictionary,
    g: &InputGraph,
    nodes: &[Node],
    start: usize,
    end: usize,
    surface: &str,
) -> Option<(u16, u16)> {
    ordinary_cost(
        dict,
        g,
        nodes,
        start,
        end,
        &|_| true,
        OrdinaryCover {
            kana: KanaSelf::Keep,
            surface: Some(surface),
        },
    )
    .or_else(|| {
        ordinary_cost(
            dict,
            g,
            nodes,
            start,
            end,
            &|_| true,
            OrdinaryCover {
                kana: KanaSelf::Keep,
                surface: None,
            },
        )
    })
    .map(|(_, first, last)| (first, last))
}

/// The kind of word a left/right id is: independent words, words that attach
/// to the previous one (particles, suffixes), and words that only follow
/// another (auxiliaries, dependent verbs and nouns). Words of different kinds
/// are not rivals: which one fits depends on the words around it.
fn word_kind(dict: &Dictionary, id: u16) -> u8 {
    dict.flags(id) & (FLAG_ATTACH | FLAG_DEPENDENT)
}

/// Adds the user's learned words starting at `start` as lattice nodes. A
/// learned phrase (which may span several dictionary words) is one cheap
/// node, so the segmentation the user chose comes back too. Words equal to
/// their reading are only a candidate preference, not a lattice entry.
/// `ordinary_nodes` are the lattice's other nodes, which a learned word is priced
/// against.
fn learned_from(
    dict: &Dictionary,
    extra: Option<&ExtraDictionary>,
    g: &InputGraph,
    start: usize,
    user: &WordIndex,
    ordinary_nodes: &[Node],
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
                    let learned = user
                        .get(&reading)
                        .iter()
                        .filter(|w| w.surface != reading)
                        .take(LEARNED_PER_SPAN)
                        .collect::<Vec<_>>();
                    for (rank, w) in learned.into_iter().enumerate() {
                        let units = (slot.to - start) as i32;
                        let bonus = learned_full_bonus(units, w.count);
                        let weak = if w.registered {
                            bonus
                        } else {
                            learned_weak_bonus(bonus, units, w.count)
                        };
                        let tie = rank as i32 * 50;
                        let mut push = |lid: u16,
                                        rid: u16,
                                        cost: i32,
                                        rival: i32,
                                        dict_low: i32,
                                        unboosted: i32| {
                            let mut n = Node::plain(
                                start,
                                slot.to,
                                lid,
                                rid,
                                cost,
                                w.surface.clone(),
                                false,
                            );
                            n.learn_full = bonus;
                            n.learn_weak = weak;
                            n.learn_contexts = w.contexts.clone();
                            n.learn_always = w.registered;
                            n.learn_rival = rival;
                            n.learn_dict_low = dict_low;
                            n.learn_unboosted_low = unboosted;
                            n.learn_count = w.count;
                            out.push(n);
                        };
                        // The dictionary's own entries of this surface keep
                        // their word classes and their costs relative to each
                        // other (a word often has several).
                        let own: Vec<&Entry> =
                            known.iter().filter(|e| e.surface == w.surface).collect();
                        let cheapest_own = own.iter().map(|e| e.cost as i32).min();
                        match cheapest_own {
                            Some(low) => {
                                // The cheapest entry is priced `bonus` below
                                // the best other conversion *of the same kind
                                // of word* (see [`word_kind`]): a learned
                                // choice among homophones (感じ over 漢字)
                                // must win, but it says nothing about words of
                                // another kind, which the grammar picks by
                                // context (体 as a suffix, learned from 文学少女
                                // |体, must not beat the auxiliary たい in 見たい).
                                // It never costs more than the dictionary says,
                                // and with no rival of its kind it is not
                                // boosted at all.
                                let kind = own
                                    .iter()
                                    .find(|e| e.cost as i32 == low)
                                    .map_or(0, |e| word_kind(dict, e.lid));
                                let surface = w.surface.as_str();
                                let rival = ordinary_rival_cost(
                                    dict,
                                    g,
                                    ordinary_nodes,
                                    start,
                                    slot.to,
                                    &|n| n.surface != surface && word_kind(dict, n.lid) == kind,
                                );
                                let Some((c, _, _)) = rival else { continue };
                                // Price against the rival without the bonus:
                                // the bonus is applied on the Viterbi edge.
                                let rival = c.saturating_add(tie);
                                let new_low = learned_node_cost(c, 0, tie).min(low);
                                for e in own {
                                    push(
                                        e.lid,
                                        e.rid,
                                        new_low.saturating_add(e.cost as i32).saturating_sub(low),
                                        rival,
                                        low,
                                        new_low,
                                    );
                                }
                            }
                            None => {
                                // A phrase the dictionary does not have: POS
                                // ids from the constituent path that spells
                                // it (trailing particles keep their own
                                // right id), priced like the best ordinary
                                // conversion. `unknown_id` only when no
                                // dictionary path covers the reading at all.
                                let ids = learned_phrase_ids(
                                    dict,
                                    g,
                                    ordinary_nodes,
                                    start,
                                    slot.to,
                                    w.surface.as_str(),
                                );
                                match (
                                    ids,
                                    ordinary_rival_cost(
                                        dict,
                                        g,
                                        ordinary_nodes,
                                        start,
                                        slot.to,
                                        &|_| true,
                                    ),
                                ) {
                                    (Some((first, last)), Some((c, _, _))) => {
                                        let rival = c.saturating_add(tie);
                                        let cost = learned_node_cost(c, 0, tie);
                                        push(first, last, cost, rival, i32::MAX, cost);
                                    }
                                    (Some((first, last)), None) => {
                                        let new_cost =
                                            LEARNED_BASE_COST + LEARNED_BASE_PER_UNIT * units;
                                        let rival = new_cost.saturating_add(tie);
                                        let cost = learned_node_cost(new_cost, 0, tie);
                                        push(first, last, cost, rival, i32::MAX, cost);
                                    }
                                    (None, _) => {
                                        let new_cost =
                                            LEARNED_BASE_COST + LEARNED_BASE_PER_UNIT * units;
                                        let rival = new_cost.saturating_add(tie);
                                        let cost = learned_node_cost(new_cost, 0, tie);
                                        push(
                                            dict.unknown_id(),
                                            dict.unknown_id(),
                                            cost,
                                            rival,
                                            i32::MAX,
                                            cost,
                                        );
                                    }
                                }
                            }
                        }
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
    by_end: Vec<Vec<usize>>,
    /// Cost of a word boundary before unit `p` (learned joins).
    glue: Vec<i32>,
    /// Learned verdicts per boundary (see [`Boundaries`]).
    boundaries: Boundaries,
    /// Per node: hiragana attaching word skipped by content-pair scoring.
    skip: Vec<bool>,
}

/// A word boundary where the user wants none costs this much...
const JOIN_PENALTY: i32 = 6_000;
/// ...and a word that straddles a boundary the user wants costs this much.
const CUT_PENALTY: i32 = 6_000;

/// The best path of a conversion, summarized (see [`Lattice::best_stats`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PathStats {
    /// Total cost of the path.
    pub cost: i32,
    /// Input units of the reading, excluding punctuation and digits.
    pub units: usize,
    /// Dictionary words on the path.
    pub words: usize,
    /// Units no dictionary word covers (passed through as typed).
    pub unknown_units: usize,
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
    /// the user's own word list, a peer of the other dictionaries. Each of
    /// its words carries its own cost (in `words.tsv`), so it is merged with
    /// the main and supplementary dictionaries by score. (The user
    /// dictionary and learned words still come before everything.)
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
            lookup_from(dict.fst(), &main_entries, g, start, &mut nodes);
            if let Some(x) = extra {
                lookup_from(x.fst(), &|off| x.entries_at(off), g, start, &mut nodes);
            }
            if let Some(x) = words {
                lookup_from(x.fst(), &|off| x.entries_at(off), g, start, &mut nodes);
            }
            let u = &g.units[start];
            nodes.push(Node::plain(
                start,
                start + 1,
                dict.unknown_id(),
                dict.unknown_id(),
                if u.letter {
                    UNKNOWN_LETTER_COST
                } else {
                    UNKNOWN_KANA_COST
                },
                u.text.clone(),
                true,
            ));
        }
        // The user's learned words are priced against the ordinary words
        // above, so they come second.
        if let Some(u) = user.filter(|u| !u.is_empty()) {
            let mut learned: Vec<Node> = Vec::new();
            for start in 0..n {
                learned_from(dict, extra, g, start, u, &nodes, &mut learned);
            }
            nodes.extend(learned);
        }
        let mut by_start: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut by_end: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        for (i, node) in nodes.iter().enumerate() {
            by_start[node.start].push(i);
            by_end[node.end].push(i);
        }
        let skip = nodes
            .iter()
            .map(|node| {
                !node.unknown
                    && dict.flags(node.lid) & FLAG_ATTACH != 0
                    && node
                        .surface
                        .chars()
                        .all(|c| matches!(c, 'ぁ'..='ゖ' | 'ー' | 'ゝ' | 'ゞ'))
            })
            .collect();
        Lattice {
            n,
            nodes,
            by_start,
            by_end,
            glue: vec![0; n + 1],
            boundaries: Boundaries::default(),
            skip,
        }
    }

    /// True when `prev` (and `prev2` if `prev` attaches) matches a recorded
    /// left context of `node`. Sentence start matches a recorded empty left.
    /// Nodes with no recorded context never match.
    fn context_matches(
        &self,
        dict: &Dictionary,
        node: &Node,
        prev: Option<&Node>,
        prev2: Option<&Node>,
    ) -> bool {
        if node.learn_always {
            return true;
        }
        match prev {
            // Span start: an old entry with no recorded context still gets
            // the full bonus, so converting the reading alone keeps the
            // learned surface. A recorded context matches only if it
            // includes the sentence start.
            None => {
                node.learn_contexts.is_empty() || node.learn_contexts.iter().any(|c| c.is_empty())
            }
            Some(p) => {
                if node.learn_contexts.iter().any(|c| c == &p.surface) {
                    return true;
                }
                // Immediate left is a particle (or other attaching word):
                // also match the previous phrase (`映画を`) or the word
                // before the particle (`映画`).
                if dict.flags(p.lid) & FLAG_ATTACH != 0 {
                    if let Some(p2) = prev2 {
                        let phrase = format!("{}{}", p2.surface, p.surface);
                        if node
                            .learn_contexts
                            .iter()
                            .any(|c| c == &phrase || c == &p2.surface)
                        {
                            return true;
                        }
                    }
                }
                false
            }
        }
    }

    fn learn_bonus(
        &self,
        dict: &Dictionary,
        node: &Node,
        prev: Option<&Node>,
        prev2: Option<&Node>,
    ) -> i32 {
        if node.learn_full == 0 && node.learn_weak == 0 {
            return 0;
        }
        let matched = self.context_matches(dict, node, prev, prev2);
        if matched {
            // Same discount as the old node-cost rule: never cheaper than
            // rival-bonus, and never cheaper than the dictionary when the
            // dictionary was already cheaper than that.
            let boosted = if node.learn_dict_low == i32::MAX {
                node.learn_rival.saturating_sub(node.learn_full)
            } else {
                node.learn_rival
                    .saturating_sub(node.learn_full)
                    .min(node.learn_dict_low)
            };
            return node.learn_unboosted_low.saturating_sub(boosted).max(0);
        }
        // No matching context: do not reprice the word down to its rival.
        // A dictionary word keeps its dictionary cost, so a homophone
        // learned in another context cannot override the grammar. Count
        // still ranks the candidate list. A phrase the dictionary lacks
        // gets the weak bonus, stronger after repeated use.
        let delta = node.cost.saturating_sub(node.learn_unboosted_low);
        if node.learn_dict_low != i32::MAX {
            let target = node.learn_dict_low.saturating_add(delta);
            return node.cost.saturating_sub(target);
        }
        let weak = if node.learn_count >= LEARNED_STRONG_COUNT {
            node.learn_weak.max(node.learn_full / 2)
        } else {
            node.learn_weak
        };
        let target = node.learn_rival.saturating_add(delta).saturating_sub(weak);
        node.cost.saturating_sub(target)
    }

    /// The lattice with the user's learned phrase boundaries applied: no
    /// word straddles a [`Verdict::Cut`], a boundary inside a
    /// [`Verdict::Join`] is dearer, and [`phrases`](Self::phrases) breaks and
    /// keeps phrases there.
    pub fn with_boundaries(mut self, b: Boundaries) -> Self {
        if b.is_empty() {
            return self;
        }
        for p in 1..self.n {
            match b.get(p) {
                Some(Verdict::Join) => self.glue[p] = JOIN_PENALTY,
                Some(Verdict::Cut) => {
                    for node in &mut self.nodes {
                        if node.start < p && p < node.end {
                            node.cost += CUT_PENALTY;
                        }
                    }
                }
                None => {}
            }
        }
        self.boundaries = b;
        self
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// Particles and auxiliaries: skipped when scoring content-word pairs
    /// such as 歯→磨く. Only hiragana attaching words count, so a kanji
    /// suffix homograph (神) stays a content word.
    fn skip_id(&self, id: usize) -> bool {
        self.skip.get(id).copied().unwrap_or(false)
    }

    /// Last content word after taking `node_id`, given the last content
    /// before it.
    fn content_after(
        &self,
        _dict: &Dictionary,
        node_id: usize,
        last_before: Option<usize>,
    ) -> Option<usize> {
        if self.skip_id(node_id) {
            last_before
        } else {
            Some(node_id)
        }
    }

    /// Extra Viterbi cost from the word-bigram model. Unseen pairs add 0.
    fn bigram_cost(
        &self,
        dict: &Dictionary,
        prev: Option<usize>,
        last_content: Option<usize>,
        node_id: usize,
    ) -> i32 {
        if !dict.has_bigrams() {
            return 0;
        }
        let Some(p) = prev else {
            return 0;
        };
        let node = &self.nodes[node_id];
        let pred = &self.nodes[p];
        let mut extra = dict
            .bigram(BIGRAM_ADJ, &pred.surface, &node.surface)
            .unwrap_or(0);
        if !self.skip_id(node_id) && self.skip_id(p) {
            if let Some(c) = last_content {
                extra += dict
                    .bigram(BIGRAM_SKIP, &self.nodes[c].surface, &node.surface)
                    .unwrap_or(0);
            }
        }
        extra
    }

    /// Last content word of `prefix` (node ids), if any.
    fn prefix_last_content(&self, dict: &Dictionary, prefix: &[usize]) -> Option<usize> {
        let mut last = None;
        for &i in prefix {
            last = self.content_after(dict, i, last);
        }
        last
    }

    /// Cost of `prefix` (node ids) from BOS at `start`, including learning
    /// bonuses on each edge. `None` if the prefix is not a connected path.
    fn prefix_cost(&self, dict: &Dictionary, start: usize, prefix: &[usize]) -> Option<i32> {
        let mut cost = 0;
        let mut prev: Option<&Node> = None;
        let mut prev2: Option<&Node> = None;
        let mut last_content: Option<usize> = None;
        for (k, &i) in prefix.iter().enumerate() {
            let node = &self.nodes[i];
            if k == 0 {
                if node.start != start {
                    return None;
                }
                let bonus = self.learn_bonus(dict, node, None, None);
                cost = dict.conn(0, node.lid) + self.head_penalty(dict, start, node) + node.cost
                    - bonus
                    + self.bigram_cost(dict, None, None, i);
            } else {
                let p = prev?;
                if p.end != node.start {
                    return None;
                }
                let bonus = self.learn_bonus(dict, node, Some(p), prev2);
                cost = cost + dict.conn(p.rid, node.lid) + node.cost + self.glue[node.start]
                    - bonus
                    + self.bigram_cost(dict, Some(prefix[k - 1]), last_content, i);
            }
            last_content = self.content_after(dict, i, last_content);
            prev2 = prev;
            prev = Some(node);
        }
        Some(cost)
    }

    /// Best path over `start..end` that begins with `prefix`. Learning
    /// bonuses depend on the previous node (and the one before a particle),
    /// so the search is a forward Viterbi seeded with that prefix.
    fn best_path_with_prefix(
        &self,
        dict: &Dictionary,
        start: usize,
        end: usize,
        prefix: &[usize],
    ) -> Option<(i32, Vec<usize>)> {
        if prefix.is_empty() {
            return None;
        }
        let cost0 = self.prefix_cost(dict, start, prefix)?;
        let last = *prefix.last()?;
        let last_node = &self.nodes[last];
        if last_node.end > end {
            return None;
        }
        if last_node.end == end {
            return Some((cost0 + dict.conn(last_node.rid, 0), prefix.to_vec()));
        }
        if dict.has_bigrams() {
            return self.best_path_with_prefix_bigram(dict, start, end, prefix, cost0, last);
        }
        let mut best = vec![INF; self.nodes.len()];
        let mut prev: Vec<Option<usize>> = vec![None; self.nodes.len()];
        best[last] = cost0;
        // Seed: the prefix's last node is the only predecessor at its end
        // that this search may use. Later nodes take the usual best edge.
        let from = last_node.end;
        for s in from..end {
            for &i in &self.by_start[s] {
                let node = &self.nodes[i];
                if node.end > end {
                    continue;
                }
                for &p in &self.by_end[node.start] {
                    if best[p] >= INF {
                        continue;
                    }
                    // Before the prefix is consumed, only the prefix node
                    // at this position may continue.
                    if node.start == from && p != last {
                        continue;
                    }
                    let pred = &self.nodes[p];
                    if pred.start < start && p != last {
                        continue;
                    }
                    let pred2 = if p == last {
                        prefix
                            .len()
                            .checked_sub(2)
                            .and_then(|k| prefix.get(k))
                            .map(|&k| &self.nodes[k])
                    } else {
                        prev[p].map(|k| &self.nodes[k])
                    };
                    let bonus = self.learn_bonus(dict, node, Some(pred), pred2);
                    let c =
                        best[p] + dict.conn(pred.rid, node.lid) + node.cost + self.glue[node.start]
                            - bonus;
                    if c < best[i] {
                        best[i] = c;
                        prev[i] = Some(p);
                    }
                }
            }
        }
        let mut best_end: Option<(i32, usize)> = None;
        for (i, node) in self.nodes.iter().enumerate() {
            if node.end != end || best[i] >= INF {
                continue;
            }
            let c = best[i] + dict.conn(node.rid, 0);
            if best_end.is_none_or(|(old, _)| c < old) {
                best_end = Some((c, i));
            }
        }
        let (cost, mut cur) = best_end?;
        let mut path = vec![cur];
        while cur != last {
            cur = prev[cur]?;
            path.push(cur);
        }
        path.reverse();
        // `path` starts at `last`; prepend the rest of the prefix.
        let mut full = prefix[..prefix.len() - 1].to_vec();
        full.extend(path);
        Some((cost, full))
    }

    /// Viterbi that also tracks the last content word, so skip-particle
    /// bigrams (歯→磨く) can score a content word after を / に / が.
    fn best_path_with_prefix_bigram(
        &self,
        dict: &Dictionary,
        start: usize,
        end: usize,
        prefix: &[usize],
        cost0: i32,
        last: usize,
    ) -> Option<(i32, Vec<usize>)> {
        const NONE: usize = usize::MAX;
        /// Last-content hypotheses kept on a particle/auxiliary node.
        const SKIP_BEAM: usize = 8;
        let last_key = |c: Option<usize>| c.unwrap_or(NONE);
        let last_node = &self.nodes[last];
        let seed_content = self.prefix_last_content(dict, prefix);
        // Content nodes have one state (last content = themselves). Skip
        // nodes keep a small beam of last-content hypotheses.
        let mut content: Vec<Option<(i32, usize, usize)>> = vec![None; self.nodes.len()];
        let mut skip: Vec<Vec<(usize, i32, usize, usize)>> = vec![Vec::new(); self.nodes.len()];
        let seed_lc = last_key(seed_content);
        if self.skip_id(last) {
            skip[last].push((seed_lc, cost0, NONE, NONE));
        } else {
            content[last] = Some((cost0, NONE, NONE));
        }
        let from = last_node.end;
        let pred_states = |p: usize,
                           content: &[Option<(i32, usize, usize)>],
                           skip: &[Vec<(usize, i32, usize, usize)>]|
         -> Vec<(usize, i32, usize)> {
            if let Some((c, prev_n, _)) = content[p] {
                let lc = if self.skip_id(p) { NONE } else { p };
                vec![(lc, c, prev_n)]
            } else {
                skip[p]
                    .iter()
                    .map(|&(lc, c, prev_n, _)| (lc, c, prev_n))
                    .collect()
            }
        };
        for s in from..end {
            for &i in &self.by_start[s] {
                let node = &self.nodes[i];
                if node.end > end {
                    continue;
                }
                for &p in &self.by_end[node.start] {
                    if content[p].is_none() && skip[p].is_empty() {
                        continue;
                    }
                    if node.start == from && p != last {
                        continue;
                    }
                    let pred = &self.nodes[p];
                    if pred.start < start && p != last {
                        continue;
                    }
                    for (lc_key, pred_cost, pred_prev) in pred_states(p, &content, &skip) {
                        let last_content = (lc_key != NONE).then_some(lc_key);
                        let pred2 = if p == last {
                            prefix
                                .len()
                                .checked_sub(2)
                                .and_then(|k| prefix.get(k))
                                .map(|&k| &self.nodes[k])
                        } else if pred_prev != NONE {
                            Some(&self.nodes[pred_prev])
                        } else {
                            None
                        };
                        let bonus = self.learn_bonus(dict, node, Some(pred), pred2);
                        let c = pred_cost
                            + dict.conn(pred.rid, node.lid)
                            + node.cost
                            + self.glue[node.start]
                            - bonus
                            + self.bigram_cost(dict, Some(p), last_content, i);
                        if self.skip_id(i) {
                            let beam = &mut skip[i];
                            if let Some(slot) = beam.iter_mut().find(|s| s.0 == lc_key) {
                                if c < slot.1 {
                                    *slot = (lc_key, c, p, lc_key);
                                }
                            } else {
                                beam.push((lc_key, c, p, lc_key));
                                if beam.len() > SKIP_BEAM {
                                    beam.sort_by_key(|s| s.1);
                                    beam.truncate(SKIP_BEAM);
                                }
                            }
                        } else {
                            let slot = &mut content[i];
                            if slot.is_none_or(|(old, _, _)| c < old) {
                                *slot = Some((c, p, lc_key));
                            }
                        }
                    }
                }
            }
        }
        let mut best_end: Option<(i32, usize, usize)> = None;
        for (i, node) in self.nodes.iter().enumerate() {
            if node.end != end {
                continue;
            }
            if let Some((cost, _, lc)) = content[i] {
                let c = cost + dict.conn(node.rid, 0);
                if best_end.is_none_or(|(old, _, _)| c < old) {
                    best_end = Some((c, i, lc));
                }
            }
            for &(lc, cost, _, _) in &skip[i] {
                let c = cost + dict.conn(node.rid, 0);
                if best_end.is_none_or(|(old, _, _)| c < old) {
                    best_end = Some((c, i, lc));
                }
            }
        }
        let (cost, mut cur, mut lc) = best_end?;
        let mut path = vec![cur];
        while cur != last {
            let (prev_n, prev_lc) = if let Some((_, p, plc)) = content[cur] {
                (p, plc)
            } else {
                let slot = skip[cur].iter().find(|s| s.0 == lc)?;
                (slot.2, slot.3)
            };
            cur = prev_n;
            lc = prev_lc;
            path.push(cur);
        }
        let _ = lc;
        path.reverse();
        let mut full = prefix[..prefix.len() - 1].to_vec();
        full.extend(path);
        Some((cost, full))
    }

    /// Best path over `start..end` without the bigram model.
    fn best_path(&self, dict: &Dictionary, start: usize, end: usize) -> Option<(i32, Vec<usize>)> {
        let mut best = vec![INF; self.nodes.len()];
        let mut prev: Vec<Option<usize>> = vec![None; self.nodes.len()];
        for &i in &self.by_start[start] {
            let node = &self.nodes[i];
            if node.end > end {
                continue;
            }
            let bonus = if node.learn_full == 0 && node.learn_weak == 0 {
                0
            } else {
                self.learn_bonus(dict, node, None, None)
            };
            best[i] =
                dict.conn(0, node.lid) + self.head_penalty(dict, start, node) + node.cost - bonus;
        }
        for s in (start + 1)..end {
            for &i in &self.by_start[s] {
                let node = &self.nodes[i];
                if node.end > end {
                    continue;
                }
                for &p in &self.by_end[s] {
                    if best[p] >= INF {
                        continue;
                    }
                    let pred = &self.nodes[p];
                    if pred.start < start {
                        continue;
                    }
                    let bonus = if node.learn_full == 0 && node.learn_weak == 0 {
                        0
                    } else {
                        let pred2 = prev[p].map(|k| &self.nodes[k]);
                        self.learn_bonus(dict, node, Some(pred), pred2)
                    };
                    let c =
                        best[p] + dict.conn(pred.rid, node.lid) + node.cost + self.glue[node.start]
                            - bonus;
                    if c < best[i] {
                        best[i] = c;
                        prev[i] = Some(p);
                    }
                }
            }
        }
        let mut best_end: Option<(i32, usize)> = None;
        for (i, node) in self.nodes.iter().enumerate() {
            if node.end != end || best[i] >= INF {
                continue;
            }
            let c = best[i] + dict.conn(node.rid, 0);
            if best_end.is_none_or(|(old, _)| c < old) {
                best_end = Some((c, i));
            }
        }
        let (cost, mut cur) = best_end?;
        let mut path = vec![cur];
        while self.nodes[cur].start != start {
            cur = prev[cur]?;
            path.push(cur);
        }
        path.reverse();
        Some((cost, path))
    }

    /// Best path over `start..end` with the bigram model, without keeping a
    /// separate hypothesis for every first word.
    fn best_path_bigram(
        &self,
        dict: &Dictionary,
        start: usize,
        end: usize,
    ) -> Option<(i32, Vec<usize>)> {
        const NONE: usize = usize::MAX;
        const SKIP_BEAM: usize = 8;
        let mut content: Vec<Option<(i32, usize, usize)>> = vec![None; self.nodes.len()];
        let mut skip: Vec<Vec<(usize, i32, usize, usize)>> = vec![Vec::new(); self.nodes.len()];
        for &i in &self.by_start[start] {
            let node = &self.nodes[i];
            if node.end > end {
                continue;
            }
            let bonus = if node.learn_full == 0 && node.learn_weak == 0 {
                0
            } else {
                self.learn_bonus(dict, node, None, None)
            };
            let c =
                dict.conn(0, node.lid) + self.head_penalty(dict, start, node) + node.cost - bonus;
            if self.skip_id(i) {
                skip[i].push((NONE, c, NONE, NONE));
            } else {
                content[i] = Some((c, NONE, NONE));
            }
        }
        for s in (start + 1)..end {
            for &i in &self.by_start[s] {
                let node = &self.nodes[i];
                if node.end > end {
                    continue;
                }
                let node_skip = self.skip_id(i);
                for &p in &self.by_end[s] {
                    if content[p].is_none() && skip[p].is_empty() {
                        continue;
                    }
                    let pred = &self.nodes[p];
                    if pred.start < start {
                        continue;
                    }
                    let adj = dict
                        .bigram(BIGRAM_ADJ, &pred.surface, &node.surface)
                        .unwrap_or(0);
                    let base =
                        dict.conn(pred.rid, node.lid) + node.cost + self.glue[node.start] + adj;
                    let pred_skip = self.skip_id(p);
                    let content_pred = content[p];
                    let mut incoming = [(0usize, 0i32, 0usize); SKIP_BEAM];
                    let n_in = skip[p].len().min(SKIP_BEAM);
                    for k in 0..n_in {
                        let (lc, cost, prev_n, _) = skip[p][k];
                        incoming[k] = (lc, cost, prev_n);
                    }
                    let mut apply = |lc_key: usize, pred_cost: i32, pred_prev: usize| {
                        let bonus = if node.learn_full == 0 && node.learn_weak == 0 {
                            0
                        } else {
                            let pred2 = (pred_prev != NONE).then(|| &self.nodes[pred_prev]);
                            self.learn_bonus(dict, node, Some(pred), pred2)
                        };
                        let mut extra = 0;
                        if !node_skip && pred_skip && lc_key != NONE {
                            extra = dict
                                .bigram(BIGRAM_SKIP, &self.nodes[lc_key].surface, &node.surface)
                                .unwrap_or(0);
                        }
                        let c = pred_cost + base - bonus + extra;
                        if node_skip {
                            let beam = &mut skip[i];
                            if let Some(slot) = beam.iter_mut().find(|s| s.0 == lc_key) {
                                if c < slot.1 {
                                    *slot = (lc_key, c, p, lc_key);
                                }
                            } else {
                                beam.push((lc_key, c, p, lc_key));
                                if beam.len() > SKIP_BEAM {
                                    beam.sort_by_key(|s| s.1);
                                    beam.truncate(SKIP_BEAM);
                                }
                            }
                        } else if content[i].is_none_or(|(old, _, _)| c < old) {
                            content[i] = Some((c, p, lc_key));
                        }
                    };
                    if let Some((cost, prev_n, _)) = content_pred {
                        let lc = if pred_skip { NONE } else { p };
                        apply(lc, cost, prev_n);
                    } else {
                        for &(lc, cost, prev_n) in &incoming[..n_in] {
                            apply(lc, cost, prev_n);
                        }
                    }
                }
            }
        }
        let mut best_end: Option<(i32, usize, usize)> = None;
        for (i, node) in self.nodes.iter().enumerate() {
            if node.end != end {
                continue;
            }
            if let Some((cost, _, lc)) = content[i] {
                let c = cost + dict.conn(node.rid, 0);
                if best_end.is_none_or(|(old, _, _)| c < old) {
                    best_end = Some((c, i, lc));
                }
            }
            for &(lc, cost, _, _) in &skip[i] {
                let c = cost + dict.conn(node.rid, 0);
                if best_end.is_none_or(|(old, _, _)| c < old) {
                    best_end = Some((c, i, lc));
                }
            }
        }
        let (cost, mut cur, mut lc) = best_end?;
        let mut path = vec![cur];
        while self.nodes[cur].start != start {
            let (prev_n, prev_lc) = if let Some((_, p, plc)) = content[cur] {
                (p, plc)
            } else {
                let slot = skip[cur].iter().find(|s| s.0 == lc)?;
                (slot.2, slot.3)
            };
            if prev_n == NONE {
                return None;
            }
            cur = prev_n;
            lc = prev_lc;
            path.push(cur);
        }
        let _ = lc;
        path.reverse();
        Some((cost, path))
    }

    /// One Viterbi pass that keeps the best path for every first word.
    /// Avoids re-running the last-content search thousands of times.
    fn paths_bigram(
        &self,
        dict: &Dictionary,
        start: usize,
        end: usize,
        limit: usize,
    ) -> Vec<(i32, Vec<usize>)> {
        const NONE: usize = usize::MAX;
        const SKIP_BEAM: usize = 8;
        type ContentState = HashMap<usize, (i32, usize, usize)>;
        type SkipState = HashMap<(usize, usize), (i32, usize, usize)>;
        type SkipBucket = Vec<((usize, usize), (i32, usize, usize))>;
        // Intern surfaces so bigram lookups can be cached by id.
        let mut intern: HashMap<&str, u32> = HashMap::new();
        let mut sid: Vec<u32> = vec![0; self.nodes.len()];
        for (i, n) in self.nodes.iter().enumerate() {
            let next = intern.len() as u32;
            sid[i] = *intern.entry(n.surface.as_str()).or_insert(next);
        }
        let mut adj_cache: HashMap<(u32, u32), i32> = HashMap::new();
        let mut skip_cache: HashMap<(u32, u32), i32> = HashMap::new();
        let extra = |p: usize,
                     last_content: Option<usize>,
                     i: usize,
                     adj_cache: &mut HashMap<(u32, u32), i32>,
                     skip_cache: &mut HashMap<(u32, u32), i32>|
         -> i32 {
            let a = *adj_cache.entry((sid[p], sid[i])).or_insert_with(|| {
                dict.bigram(BIGRAM_ADJ, &self.nodes[p].surface, &self.nodes[i].surface)
                    .unwrap_or(0)
            });
            let mut e = a;
            if !self.skip_id(i) && self.skip_id(p) {
                if let Some(c) = last_content {
                    e += *skip_cache.entry((sid[c], sid[i])).or_insert_with(|| {
                        dict.bigram(BIGRAM_SKIP, &self.nodes[c].surface, &self.nodes[i].surface)
                            .unwrap_or(0)
                    });
                }
            }
            e
        };

        // content[node]: first_word -> (cost, prev, prev_lc)
        let mut content: Vec<ContentState> = vec![HashMap::new(); self.nodes.len()];
        // skip[node]: (first_word, last_content) -> (cost, prev, prev_lc)
        let mut skip: Vec<SkipState> = vec![HashMap::new(); self.nodes.len()];

        for &i in &self.by_start[start] {
            let node = &self.nodes[i];
            if node.end > end {
                continue;
            }
            let bonus = if node.learn_full == 0 && node.learn_weak == 0 {
                0
            } else {
                self.learn_bonus(dict, node, None, None)
            };
            let c =
                dict.conn(0, node.lid) + self.head_penalty(dict, start, node) + node.cost - bonus;
            if self.skip_id(i) {
                skip[i].insert((i, NONE), (c, NONE, NONE));
            } else {
                content[i].insert(i, (c, NONE, NONE));
            }
        }

        for s in start..end {
            for &i in &self.by_start[s] {
                if s == start {
                    continue;
                }
                let node = &self.nodes[i];
                if node.end > end {
                    continue;
                }
                for &p in &self.by_end[s] {
                    let pred = &self.nodes[p];
                    if pred.start < start {
                        continue;
                    }
                    let base = dict.conn(pred.rid, node.lid) + node.cost + self.glue[node.start];
                    let apply =
                        |first: usize,
                         lc_key: usize,
                         pred_cost: i32,
                         pred_prev: usize,
                         content: &mut [ContentState],
                         skip: &mut [SkipState],
                         adj_cache: &mut HashMap<(u32, u32), i32>,
                         skip_cache: &mut HashMap<(u32, u32), i32>| {
                            let last_content = (lc_key != NONE).then_some(lc_key);
                            let bonus = if node.learn_full == 0 && node.learn_weak == 0 {
                                0
                            } else {
                                let pred2 = (pred_prev != NONE).then(|| &self.nodes[pred_prev]);
                                self.learn_bonus(dict, node, Some(pred), pred2)
                            };
                            let c = pred_cost + base - bonus
                                + extra(p, last_content, i, adj_cache, skip_cache);
                            if self.skip_id(i) {
                                let slot =
                                    skip[i].entry((first, lc_key)).or_insert((INF, NONE, NONE));
                                if c < slot.0 {
                                    *slot = (c, p, lc_key);
                                }
                            } else {
                                let slot = content[i].entry(first).or_insert((INF, NONE, NONE));
                                if c < slot.0 {
                                    *slot = (c, p, lc_key);
                                }
                            }
                        };
                    let content_in: Vec<(usize, i32, usize)> = content[p]
                        .iter()
                        .map(|(&first, &(cost, prev_n, _))| (first, cost, prev_n))
                        .collect();
                    let skip_in: Vec<(usize, usize, i32, usize)> = skip[p]
                        .iter()
                        .map(|(&(first, lc), &(cost, prev_n, _))| (first, lc, cost, prev_n))
                        .collect();
                    let lc_p = if self.skip_id(p) { NONE } else { p };
                    for (first, pred_cost, pred_prev) in content_in {
                        apply(
                            first,
                            lc_p,
                            pred_cost,
                            pred_prev,
                            &mut content,
                            &mut skip,
                            &mut adj_cache,
                            &mut skip_cache,
                        );
                    }
                    for (first, lc_key, pred_cost, pred_prev) in skip_in {
                        apply(
                            first,
                            lc_key,
                            pred_cost,
                            pred_prev,
                            &mut content,
                            &mut skip,
                            &mut adj_cache,
                            &mut skip_cache,
                        );
                    }
                }
                if self.skip_id(i) && skip[i].len() > SKIP_BEAM {
                    let mut by_first: HashMap<usize, SkipBucket> = HashMap::new();
                    for (&k, &v) in &skip[i] {
                        by_first.entry(k.0).or_default().push((k, v));
                    }
                    skip[i].clear();
                    for (_, mut v) in by_first {
                        v.sort_by_key(|x| x.1 .0);
                        for (k, val) in v.into_iter().take(SKIP_BEAM) {
                            skip[i].insert(k, val);
                        }
                    }
                }
            }
        }

        let mut best_for_first: HashMap<usize, (i32, usize, usize)> = HashMap::new();
        for (i, node) in self.nodes.iter().enumerate() {
            if node.end != end {
                continue;
            }
            for (&first, &(cost, _, lc)) in &content[i] {
                let c = cost + dict.conn(node.rid, 0);
                match best_for_first.get(&first) {
                    Some(&(old, _, _)) if old <= c => {}
                    _ => {
                        best_for_first.insert(first, (c, i, lc));
                    }
                }
            }
            for (&(first, lc), &(cost, _, _)) in &skip[i] {
                let c = cost + dict.conn(node.rid, 0);
                match best_for_first.get(&first) {
                    Some(&(old, _, _)) if old <= c => {}
                    _ => {
                        best_for_first.insert(first, (c, i, lc));
                    }
                }
            }
        }

        let reconstruct = |first: usize, mut cur: usize, mut lc: usize| -> Option<Vec<usize>> {
            let mut path = vec![cur];
            while !(self.nodes[cur].start == start && cur == first) {
                let (prev_n, prev_lc) = if let Some(&(_, p, plc)) = content[cur].get(&first) {
                    (p, plc)
                } else {
                    let &(_, p, plc) = skip[cur].get(&(first, lc))?;
                    (p, plc)
                };
                if prev_n == NONE {
                    return None;
                }
                cur = prev_n;
                lc = prev_lc;
                path.push(cur);
            }
            path.reverse();
            Some(path)
        };

        let mut scored: Vec<(i32, Vec<usize>)> = Vec::new();
        for (first, (cost, cur, lc)) in best_for_first {
            if let Some(path) = reconstruct(first, cur, lc) {
                scored.push((cost, path));
            }
        }
        scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut out: Vec<(i32, Vec<usize>)> = Vec::new();
        let mut texts: Vec<String> = Vec::new();
        for (cost, path) in scored {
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

    /// Extra cost of beginning the whole input with a word that only
    /// follows another (a dependent verb such as み of みる, 〜みたい,
    /// auxiliaries, suffixes). The connection matrix lets a few of them
    /// start a sentence cheaply and their own cost is 0, so they undercut the
    /// real word plus its ending (み+たい beat 見+たい). Only the start of the
    /// input counts: a phrase the user cut off later may well begin with one.
    fn head_penalty(&self, dict: &Dictionary, start: usize, node: &Node) -> i32 {
        if start == 0 && !node.unknown && dict.flags(node.lid) & FLAG_DEPENDENT != 0 {
            HEAD_DEPENDENT_PENALTY
        } else {
            0
        }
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
        // Top-1 only needs the best path. The supplementary-dictionary build
        // converts every candidate reading this way; enumerating every first
        // and second word made that step take hours.
        if limit <= 1 {
            let best = if dict.has_bigrams() {
                self.best_path_bigram(dict, start, end)
            } else {
                self.best_path(dict, start, end)
            };
            return best.into_iter().collect();
        }
        if dict.has_bigrams() {
            return self.paths_bigram(dict, start, end, limit);
        }
        // For every first word: its best path, and the best path through each
        // of the next-best second words (FIRST_WORD_VARIANTS in all). The
        // second word's alternatives are different segmentations of the same
        // reading (見+たい next to 見+体), which the first word alone hides.
        let mut scored: Vec<(i32, Vec<usize>)> = Vec::new();
        for &i in &self.by_start[start] {
            let node = &self.nodes[i];
            if node.end > end {
                continue;
            }
            if node.end == end {
                if let Some((cost, path)) = self.best_path_with_prefix(dict, start, end, &[i]) {
                    scored.push((cost, path));
                }
                continue;
            }
            let mut seconds: Vec<(i32, Vec<usize>)> = Vec::new();
            for &j in &self.by_start[node.end] {
                if self.nodes[j].end > end {
                    continue;
                }
                if let Some((c, path)) = self.best_path_with_prefix(dict, start, end, &[i, j]) {
                    seconds.push((c, path));
                }
            }
            seconds.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            for (cost, path) in seconds.into_iter().take(FIRST_WORD_VARIANTS) {
                scored.push((cost, path));
            }
        }
        scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut out: Vec<(i32, Vec<usize>)> = Vec::new();
        let mut texts: Vec<String> = Vec::new();
        for (cost, path) in scored {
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

    /// Summary of the best path over the whole input: what the smart
    /// conversion (Space) uses to judge how Japanese the keys read.
    pub fn best_stats(&self, dict: &Dictionary) -> Option<PathStats> {
        let (cost, path) = self.paths(dict, 0, self.n, 1).into_iter().next()?;
        let mut s = PathStats {
            cost,
            units: self.n,
            ..PathStats::default()
        };
        for &k in &path {
            let node = &self.nodes[k];
            if node.unknown {
                // Punctuation and digits are not evidence against Japanese:
                // Space still converts `(kanji)` and `2bai` as Japanese.
                // Unknown nodes are one input unit each (see `Lattice::new`);
                // a numeric run with `.` / `,` is therefore several nodes.
                if crate::punct::is_punct_surface(&node.surface)
                    || crate::numerals::is_numeric_surface(&node.surface)
                {
                    s.cost -= node.cost;
                    s.units = s.units.saturating_sub(node.end - node.start);
                } else {
                    s.unknown_units += node.end - node.start;
                }
            } else {
                s.words += 1;
            }
        }
        Some(s)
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
                Some(_) if self.boundaries.get(node.start) == Some(Verdict::Cut) => false,
                Some(_) if self.boundaries.get(node.start) == Some(Verdict::Join) => true,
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
    use crate::dict::{Builder, FLAG_ATTACH, FLAG_DEPENDENT};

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
        b.add("ばい", 1, 1, 800, "倍");
        b.add("えん", 1, 1, 800, "円");
        b.add("ねん", 1, 1, 800, "年");
        b.add("ふん", 1, 1, 800, "分");
        b.add("かい", 1, 1, 800, "回");
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn kana_view(s: &str) -> KanaView {
        KanaView {
            pieces: vec![KanaPiece::Kana(s.into())],
        }
    }

    fn mixed_view(pieces: Vec<KanaPiece>) -> KanaView {
        KanaView { pieces }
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
        // Cheaper than the main dictionary's 漢字 (1000): first.
        b.add("かんじ", 1, 1, 500, "幹事長");
        // Dearer than all of them: last.
        b.add("かんじ", 1, 1, 6000, "寒冶");
        b.add("らすと", 1, 1, 2000, "Rust");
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
    fn sanmi_dict_is_merged_by_its_own_costs() {
        let d = fixture();
        let w = words(d.ids());
        // Its words sit among the others by cost.
        let c = texts(&d, "かんじ", None, Some(&w));
        assert_eq!(&c[..4], ["幹事長", "漢字", "感じ", "幹事"], "{c:?}");
        let pos = |t: &str| c.iter().position(|x| x == t);
        assert!(pos("寒冶") > pos("幹事"), "{c:?}");
        // Together with the supplementary dictionary: still one list.
        let x = extra(d.ids());
        let c = texts(&d, "かんじ", Some(&x), Some(&w));
        assert_eq!(c[0], "幹事長");
        assert_eq!(c.iter().filter(|t| *t == "幹児").count(), 1);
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
    fn best_stats_excludes_digit_and_punct_unknown_nodes() {
        let d = fixture();
        let kana = InputGraph::new(&kana_view("がつ"), None);
        let kana_stats = Lattice::new(&d, &kana).best_stats(&d).unwrap();
        assert_eq!(kana_stats.units, 2);
        assert_eq!(kana_stats.unknown_units, 0);

        // `3gatsu`: digit `3` is an unknown letter node, `がつ` is a word.
        let mixed = InputGraph::new(
            &mixed_view(vec![
                KanaPiece::Literal('3'),
                KanaPiece::Kana("がつ".into()),
            ]),
            None,
        );
        assert_eq!(mixed.len(), 3);
        let st = Lattice::new(&d, &mixed).best_stats(&d).unwrap();
        assert_eq!(st.units, 2, "digit units must leave the Japanese length");
        assert_eq!(st.unknown_units, 0);
        assert_eq!(st.words, kana_stats.words);
        assert!(
            st.cost < kana_stats.cost + UNKNOWN_LETTER_COST,
            "digit cost must be subtracted: {st:?} vs {kana_stats:?}"
        );

        // Full-width digits and a decimal run (`3.14`) are excluded the same way.
        let wide = InputGraph::new(
            &mixed_view(vec![
                KanaPiece::Literal('３'),
                KanaPiece::Kana("がつ".into()),
            ]),
            None,
        );
        let st = Lattice::new(&d, &wide).best_stats(&d).unwrap();
        assert_eq!(st.units, 2);
        assert_eq!(st.unknown_units, 0);

        let decimal = InputGraph::new(
            &mixed_view(vec![
                KanaPiece::Literal('3'),
                KanaPiece::Literal('.'),
                KanaPiece::Literal('1'),
                KanaPiece::Literal('4'),
                KanaPiece::Kana("がつ".into()),
            ]),
            None,
        );
        let st = Lattice::new(&d, &decimal).best_stats(&d).unwrap();
        assert_eq!(st.units, 2);
        assert_eq!(st.unknown_units, 0);

        // Punctuation stays excluded, as before.
        let punct = InputGraph::new(&kana_view("がつ、"), None);
        let st = Lattice::new(&d, &punct).best_stats(&d).unwrap();
        assert_eq!(st.units, 2);
        assert_eq!(st.unknown_units, 0);

        // A leftover letter is still unknown evidence against Japanese.
        let letter = InputGraph::new(
            &mixed_view(vec![
                KanaPiece::Literal('x'),
                KanaPiece::Kana("がつ".into()),
            ]),
            None,
        );
        let st = Lattice::new(&d, &letter).best_stats(&d).unwrap();
        assert_eq!(st.units, 3);
        assert_eq!(st.unknown_units, 1);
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

    /// Like the real dictionary: the kana spellings of a reading are entries
    /// of cost 0, and a word is cheaper than its pieces (候補 vs 光|補).
    pub fn kouho_fixture() -> Dictionary {
        // POS ids: 0 BOS/EOS, 1 noun, 2 particle, 3 (unused), 4 unknown,
        // 5 the kana spellings, which connect badly to everything.
        let n = 6;
        let mut m = vec![1000i16; n * n];
        let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
        for i in 0..n {
            set(5, i, 4000);
            set(i, 5, 4000);
        }
        set(0, 1, 0);
        set(1, 2, 0);
        set(2, 1, 50);
        set(1, 0, 0);
        set(2, 0, 0);
        set(1, 1, 400);
        let mut b = Builder::new(n, m, 4);
        b.set_flags(2, crate::dict::FLAG_ATTACH);
        b.add("こうほ", 1, 1, 3000, "候補");
        b.add("こう", 5, 5, 0, "こう");
        b.add("こう", 1, 1, 20, "高");
        b.add("こう", 1, 1, 3000, "光");
        b.add("ほ", 5, 5, 0, "ホ");
        b.add("ほ", 1, 1, 3200, "歩");
        b.add("ほ", 1, 1, 5000, "補");
        b.add("を", 2, 2, 100, "を");
        b.add("えらぶ", 1, 1, 900, "選ぶ");
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn phrase_texts(l: &Lattice, d: &Dictionary) -> Vec<String> {
        l.phrases(d, 0, l.len())
            .into_iter()
            .map(|p| p.text)
            .collect()
    }

    fn learned(rows: &[(&str, &str, u32)]) -> crate::learn::Snapshot {
        let mut l = crate::learn::Learner::in_memory();
        for (r, s, n) in rows {
            for _ in 0..*n {
                l.learn(crate::layout::Language::Japanese, r, s);
            }
        }
        (*l.snapshot()).clone()
    }

    #[test]
    fn learned_pieces_do_not_split_a_word_the_dictionary_keeps_whole() {
        let d = kouho_fixture();
        for text in ["こうほ", "こうほをえらぶ"] {
            let g = InputGraph::new(&kana_view(text), None);
            let plain = phrase_texts(&Lattice::new_full(&d, &g, None, None), &d);
            // The user's own history: 光 once, 補 three times, 候補 five times.
            let s = learned(&[("こう", "光", 1), ("ほ", "補", 3), ("こうほ", "候補", 5)]);
            let with = phrase_texts(&Lattice::new_full(&d, &g, Some(&s.japanese), None), &d);
            assert_eq!(with, plain, "{text}");
            assert!(with[0].starts_with("候補"), "{with:?}");
        }
    }

    #[test]
    fn learned_words_still_win_inside_a_sentence() {
        let d = kouho_fixture();
        let g = InputGraph::new(&kana_view("こうをえらぶ"), None);
        let s = learned(&[("こう", "光", 1)]);
        let l = Lattice::new_full(&d, &g, Some(&s.japanese), None);
        assert_eq!(phrase_texts(&l, &d)[0], "光を");
    }

    fn boundaries(rows: &[(&str, u64)], text: &str) -> Boundaries {
        let mut h = crate::learn::History::default();
        for (p, t) in rows {
            h.add(
                crate::layout::Language::Japanese,
                p,
                crate::learn::SEG_MARK,
                1,
                *t,
            );
        }
        let units: Vec<Option<char>> = text.chars().map(Some).collect();
        crate::seg::Segmentation::build(&h, crate::layout::Language::Japanese).boundaries(&units)
    }

    #[test]
    fn a_learned_join_keeps_phrases_together() {
        let d = kouho_fixture();
        // 高|ほ is the best split of こうほ without 候補... make it split.
        let g = InputGraph::new(&kana_view("こうをこうほ"), None);
        let l = Lattice::new_full(&d, &g, None, None);
        assert_eq!(phrase_texts(&l, &d), ["高を", "候補"]);
        // Joined across the particle: one phrase.
        let b = boundaries(&[("こうをこうほ", 1)], "こうをこうほ");
        let l = Lattice::new_full(&d, &g, None, None).with_boundaries(b);
        assert_eq!(phrase_texts(&l, &d), ["高を候補"]);
    }

    #[test]
    fn a_learned_cut_splits_even_an_attached_particle() {
        let d = kouho_fixture();
        let g = InputGraph::new(&kana_view("こうをえらぶ"), None);
        let l = Lattice::new_full(&d, &g, None, None);
        assert_eq!(phrase_texts(&l, &d), ["高を", "選ぶ"]);
        let b = boundaries(&[("こう|を", 1)], "こうをえらぶ");
        let l = Lattice::new_full(&d, &g, None, None).with_boundaries(b);
        assert_eq!(phrase_texts(&l, &d), ["高", "を", "選ぶ"]);
    }

    #[test]
    fn a_word_does_not_straddle_a_learned_cut() {
        let d = kouho_fixture();
        let g = InputGraph::new(&kana_view("こうほ"), None);
        let b = boundaries(&[("こう|ほ", 1)], "こうほ");
        let l = Lattice::new_full(&d, &g, None, None).with_boundaries(b);
        let p = phrase_texts(&l, &d);
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!(p[0], "高");
    }

    #[test]
    fn a_learned_join_beats_splitting_a_word() {
        let d = kouho_fixture();
        // Pieces that would be cheaper than the word are not allowed once
        // the user says こうほ stays together.
        let g = InputGraph::new(&kana_view("こうほ"), None);
        let b = boundaries(&[("こうほ", 1)], "こうほ");
        let l = Lattice::new_full(&d, &g, None, None).with_boundaries(b);
        assert_eq!(phrase_texts(&l, &d), ["候補"]);
    }

    /// POS ids: 0 BOS/EOS, 1 verb (renyoukei), 2 auxiliary (たい), 3 noun
    /// that only follows another word (みたい), 4 unknown. Costs follow the
    /// real matrix: a dependent noun may begin the input for less than a verb
    /// plus its auxiliary.
    fn dependent_fixture(flagged: bool) -> Dictionary {
        let n = 5;
        let mut m = vec![9000i16; n * n];
        let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
        set(0, 1, 2234); // BOS -> verb
        set(1, 2, 2095); // verb -> たい
        set(2, 0, 0); // たい -> EOS
        set(0, 3, 4107); // BOS -> みたい
        set(3, 0, 0); // みたい -> EOS
        set(1, 0, 3000); // verb -> EOS
        let mut b = Builder::new(n, m, 4);
        b.set_flags(2, FLAG_ATTACH | if flagged { FLAG_DEPENDENT } else { 0 });
        b.set_flags(3, FLAG_ATTACH | if flagged { FLAG_DEPENDENT } else { 0 });
        b.add("み", 1, 1, 1519, "見");
        b.add("たい", 2, 2, 0, "たい");
        b.add("みたい", 3, 3, 0, "みたい");
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn dep_texts(d: &Dictionary, reading: &str) -> Vec<String> {
        let g = InputGraph::new(&kana_view(reading), None);
        convert(d, &g, 10).into_iter().map(|c| c.text).collect()
    }

    #[test]
    fn a_dependent_word_does_not_beat_the_real_word_at_the_start() {
        let d = dependent_fixture(true);
        let c = dep_texts(&d, "みたい");
        // 見+たい first; みたい is still offered.
        assert_eq!(c[0], "見たい");
        assert!(c.contains(&"みたい".to_string()));
    }

    #[test]
    fn dictionaries_without_the_flag_keep_their_order() {
        let d = dependent_fixture(false);
        assert_eq!(dep_texts(&d, "みたい")[0], "みたい");
    }

    #[test]
    fn a_dependent_word_may_still_lead_a_phrase_after_the_start() {
        // みたい after another phrase (or as a phrase the user cut off) is
        // the ordinary word: only the start of the input is penalised.
        let d = dependent_fixture(true);
        let g = InputGraph::new(&kana_view("みみたい"), None);
        let l = Lattice::new(&d, &g);
        let first: Vec<String> = l
            .candidates(&d, 1, 4, 5)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(first[0], "みたい");
    }

    /// POS ids: 0 BOS/EOS, 1 verb (renyoukei), 2 auxiliary たい (attaches,
    /// dependent), 3 suffix (attaches), 4 noun, 5 unknown. Costs follow the
    /// real matrix: 見(連用形)→たい 2095, →suffix 2290.
    fn aux_fixture() -> Dictionary {
        let n = 6;
        let mut m = vec![9000i16; n * n];
        let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
        set(0, 1, 2234);
        set(1, 2, 2095);
        set(1, 3, 2290);
        set(1, 4, 2042);
        set(0, 4, 2000);
        set(2, 0, 0);
        set(3, 0, 0);
        set(4, 0, 0);
        let mut b = Builder::new(n, m, 5);
        b.set_flags(2, FLAG_ATTACH | FLAG_DEPENDENT);
        b.set_flags(3, FLAG_ATTACH);
        b.add("み", 1, 1, 1519, "見");
        b.add("しり", 1, 1, 2000, "知り");
        b.add("たい", 2, 2, 0, "たい");
        b.add("たい", 3, 3, 2828, "体");
        b.add("たい", 3, 3, 2773, "帯");
        b.add("たい", 3, 3, 3056, "隊");
        b.add("たい", 4, 4, 341, "対");
        b.add("たい", 4, 4, 2986, "台");
        b.add("かんじ", 4, 4, 1000, "漢字");
        b.add("かんじ", 4, 4, 1500, "感じ");
        b.add("かんじ", 4, 4, 3000, "幹事");
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    /// The relevant lines of a real history file in which たい was learned
    /// as 体 (a suffix, after a noun) and 対, and こうして みたい / しりたい were
    /// committed as 見体 / 知り体 are left out (they are plain phrase choices).
    const HISTORY_WITH_TAI: &str = "sanmi-history\t1\n\
        j\tたい\t体\t1\t1796552329\n\
        j\tたい\t対\t2\t1796552336\n\
        j\tたい\tたい\t3\t1796641460\n\
        j\tみたい\tみたい\t2\t1796641441\n";

    fn learned_snapshot(text: &str) -> std::sync::Arc<crate::learn::Snapshot> {
        let path = std::env::temp_dir().join(format!(
            "sanmi-history-test-{}-{}",
            std::process::id(),
            text.len()
        ));
        std::fs::write(&path, text).unwrap();
        let mut l = crate::learn::Learner::open(&path);
        let s = l.snapshot();
        let _ = std::fs::remove_file(&path);
        s
    }

    fn learned_texts(d: &Dictionary, snap: &crate::learn::Snapshot, reading: &str) -> Vec<String> {
        let g = InputGraph::new(&kana_view(reading), None);
        convert_with(d, &g, 30, Some(&snap.japanese))
            .into_iter()
            .map(|c| c.text)
            .collect()
    }

    #[test]
    fn a_learned_suffix_does_not_replace_the_auxiliary_after_a_verb() {
        let d = aux_fixture();
        let snap = learned_snapshot(HISTORY_WITH_TAI);
        // Without history and with it, 見+たい stays the conversion.
        for reading in ["みたい", "しりたい"] {
            let plain = texts_of(&d, reading);
            let learned = learned_texts(&d, &snap, reading);
            let want = if reading == "みたい" {
                "見たい"
            } else {
                "知りたい"
            };
            assert_eq!(plain[0], want);
            assert_eq!(learned[0], want, "learned: {learned:?}");
        }
    }

    #[test]
    fn a_learned_choice_among_words_of_one_kind_still_wins() {
        let d = aux_fixture();
        let snap = learned_snapshot("sanmi-history\t1\nj\tかんじ\t幹事\t1\t1796552329\n");
        assert_eq!(texts_of(&d, "かんじ")[0], "漢字");
        assert_eq!(learned_texts(&d, &snap, "かんじ")[0], "幹事");
    }

    fn texts_of(d: &Dictionary, reading: &str) -> Vec<String> {
        let g = InputGraph::new(&kana_view(reading), None);
        convert(d, &g, 30).into_iter().map(|c| c.text).collect()
    }

    /// POS ids: 0 BOS/EOS, 1 noun, 2 を, 3 に, 4 の, 5 verb that follows a
    /// particle, 6 word that follows a noun (or unknown), 7 digit, 8 unknown.
    /// After a noun, 化して / 億 win; after を / に, 貸して / 置く win.
    fn particle_fixture() -> Dictionary {
        let n = 9;
        let mut m = vec![1200i16; n * n];
        let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
        set(0, 1, 0);
        set(0, 5, 400);
        set(1, 2, 0);
        set(1, 3, 0);
        set(1, 4, 0);
        set(1, 1, 50);
        set(1, 5, 700);
        set(1, 6, 0);
        set(2, 5, 0);
        set(2, 6, 800);
        set(2, 1, 50);
        set(3, 5, 0);
        set(3, 6, 800);
        set(3, 1, 50);
        set(4, 1, 0);
        set(5, 0, 0);
        set(6, 0, 0);
        set(7, 5, 800);
        set(7, 6, 0);
        set(8, 5, 700);
        set(8, 6, 0);
        set(1, 0, 0);
        set(8, 0, 200);
        let mut b = Builder::new(n, m, 8);
        b.set_flags(2, FLAG_ATTACH);
        b.set_flags(3, FLAG_ATTACH);
        b.set_flags(4, FLAG_ATTACH);
        b.add("じゅうでんき", 1, 1, 800, "充電器");
        b.add("がくしゅうきのう", 1, 1, 800, "学習機能");
        b.add("つくえ", 1, 1, 600, "机");
        b.add("はし", 1, 1, 700, "端");
        b.add("この", 1, 1, 200, "この");
        b.add("おん", 1, 1, 800, "オン");
        // Cheaper as a word, but only after a noun: after を, オン wins.
        b.add("おん", 6, 6, 200, "音");
        b.add("を", 2, 2, 0, "を");
        b.add("に", 3, 3, 0, "に");
        b.add("に", 7, 7, 900, "2");
        b.add("の", 4, 4, 0, "の");
        b.add("かして", 5, 5, 500, "貸して");
        b.add("かして", 6, 6, 200, "化して");
        b.add("おく", 5, 5, 500, "置く");
        b.add("おく", 6, 6, 200, "億");
        b.add("する", 5, 5, 400, "する");
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn learned_nodes<'a>(l: &'a Lattice, surface: &str) -> Vec<&'a Node> {
        l.nodes.iter().filter(|n| n.surface == surface).collect()
    }

    fn convert_learned(d: &Dictionary, snap: &crate::learn::Snapshot, reading: &str) -> String {
        let g = InputGraph::new(&kana_view(reading), None);
        convert_with(d, &g, 5, Some(&snap.japanese))[0].text.clone()
    }

    #[test]
    fn learned_phrase_ending_in_wo_keeps_particle_right_id() {
        let d = particle_fixture();
        let g = InputGraph::new(&kana_view("じゅうでんきをかして"), None);
        assert_eq!(convert(&d, &g, 1)[0].text, "充電器を貸して");

        let s = learned(&[("じゅうでんきを", "充電器を", 1)]);
        let l = Lattice::new_full(&d, &g, Some(&s.japanese), None);
        let nodes = learned_nodes(&l, "充電器を");
        assert!(!nodes.is_empty(), "learned 充電器を must enter the lattice");
        for n in &nodes {
            assert_eq!(n.lid, 1, "left id is the noun 充電器: {n:?}");
            assert_eq!(n.rid, 2, "right id is the particle を, not unknown: {n:?}");
            assert_ne!(n.rid, d.unknown_id());
        }
        assert_eq!(
            convert_learned(&d, &s, "じゅうでんきをかして"),
            "充電器を貸して"
        );

        let s = learned(&[("がくしゅうきのうを", "学習機能を", 1)]);
        let g = InputGraph::new(&kana_view("がくしゅうきのうをおんにする"), None);
        let l = Lattice::new_full(&d, &g, Some(&s.japanese), None);
        let nodes = learned_nodes(&l, "学習機能を");
        assert!(!nodes.is_empty());
        for n in &nodes {
            assert_eq!(n.rid, 2, "学習機能を must keep を's right id: {n:?}");
        }
        assert_eq!(
            convert_learned(&d, &s, "がくしゅうきのうをおんにする"),
            "学習機能をオンにする"
        );
    }

    #[test]
    fn learned_phrase_ending_in_ni_keeps_particle_right_id() {
        let d = particle_fixture();
        let g = InputGraph::new(&kana_view("つくえのはしにおく"), None);
        assert_eq!(convert(&d, &g, 1)[0].text, "机の端に置く");

        let s = learned(&[("つくえのはしに", "机の端に", 1)]);
        let l = Lattice::new_full(&d, &g, Some(&s.japanese), None);
        let nodes = learned_nodes(&l, "机の端に");
        assert!(!nodes.is_empty(), "learned 机の端に must enter the lattice");
        for n in &nodes {
            assert_eq!(n.lid, 1, "left id is the noun 机: {n:?}");
            assert_eq!(
                n.rid, 3,
                "right id is the particle に, not the digit 2: {n:?}"
            );
            assert_ne!(n.rid, 7);
            assert_ne!(n.rid, d.unknown_id());
        }
        assert_eq!(
            convert_learned(&d, &s, "つくえのはしにおく"),
            "机の端に置く"
        );
    }

    #[test]
    fn learned_phrase_starting_with_hiragana_keeps_left_id() {
        let d = particle_fixture();
        let g = InputGraph::new(&kana_view("このはしにおく"), None);
        let s = learned(&[("このはしに", "この端に", 1)]);
        let l = Lattice::new_full(&d, &g, Some(&s.japanese), None);
        let nodes = learned_nodes(&l, "この端に");
        assert!(!nodes.is_empty(), "learned この端に must enter the lattice");
        for n in &nodes {
            assert_eq!(n.lid, 1, "left id is the hiragana word この: {n:?}");
            assert_eq!(n.rid, 3, "right id is the particle に: {n:?}");
        }
        assert_eq!(convert_learned(&d, &s, "このはしにおく"), "この端に置く");
    }

    #[test]
    fn the_list_has_other_continuations_of_the_first_word() {
        // 見+たい and 見+対 share the first word; the list offers both (the
        // first word alone used to hide the second segmentation).
        let d = aux_fixture();
        let c = texts_of(&d, "みたい");
        assert!(c.contains(&"見たい".to_string()), "{c:?}");
        assert!(c.contains(&"見対".to_string()), "{c:?}");
    }

    /// POS ids: 0 BOS/EOS, 1 noun, 2 を, 3 verb 見る/観る, 4 やってみる as a
    /// whole, 5 unknown. 見る is cheaper than 観る after を.
    fn miru_fixture() -> Dictionary {
        let n = 6;
        let mut m = vec![800i16; n * n];
        let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
        set(0, 1, 0);
        set(0, 4, 0);
        set(1, 2, 0);
        set(2, 3, 0);
        set(1, 0, 0);
        set(3, 0, 0);
        set(4, 0, 0);
        set(2, 0, 200);
        let mut b = Builder::new(n, m, 5);
        b.set_flags(2, FLAG_ATTACH);
        b.add("えいが", 1, 1, 400, "映画");
        b.add("ほん", 1, 1, 400, "本");
        b.add("どらま", 1, 1, 400, "ドラマ");
        b.add("を", 2, 2, 50, "を");
        b.add("みる", 3, 3, 400, "見る");
        b.add("みる", 3, 3, 1800, "観る");
        b.add("やってみる", 4, 4, 300, "やってみる");
        b.add("やって", 4, 4, 800, "やって");
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn convert_miru(d: &Dictionary, snap: &crate::learn::Snapshot, reading: &str) -> String {
        let g = InputGraph::new(&kana_view(reading), None);
        convert_with(d, &g, 5, Some(&snap.japanese))[0].text.clone()
    }

    #[test]
    fn learning_miru_as_kan_does_not_override_other_contexts() {
        let d = miru_fixture();
        assert_eq!(texts_of(&d, "えいがをみる")[0], "映画を見る");
        assert_eq!(texts_of(&d, "ほんをみる")[0], "本を見る");
        assert_eq!(texts_of(&d, "やってみる")[0], "やってみる");
        assert_eq!(texts_of(&d, "どらまをみる")[0], "ドラマを見る");

        let mut l = crate::learn::Learner::in_memory();
        l.learn_with_left(crate::layout::Language::Japanese, "えいがを", "映画を", "");
        l.learn_with_left(crate::layout::Language::Japanese, "みる", "観る", "映画を");
        let s = (*l.snapshot()).clone();
        assert_eq!(convert_miru(&d, &s, "えいがをみる"), "映画を観る");
        assert_eq!(convert_miru(&d, &s, "やってみる"), "やってみる");
        assert_eq!(convert_miru(&d, &s, "ほんをみる"), "本を見る");
        assert_eq!(convert_miru(&d, &s, "どらまをみる"), "ドラマを見る");
    }

    #[test]
    fn repeated_miru_after_a_different_wo_may_become_kan() {
        let d = miru_fixture();
        let mut l = crate::learn::Learner::in_memory();
        for _ in 0..4 {
            l.learn_with_left(
                crate::layout::Language::Japanese,
                "みる",
                "観る",
                "ドラマを",
            );
        }
        let s = (*l.snapshot()).clone();
        assert_eq!(convert_miru(&d, &s, "どらまをみる"), "ドラマを観る");
    }

    #[test]
    fn old_history_without_context_does_not_force_kan_after_hon() {
        let d = miru_fixture();
        let s = learned(&[("みる", "観る", 1)]);
        assert_eq!(convert_miru(&d, &s, "ほんをみる"), "本を見る");
        assert_eq!(convert_miru(&d, &s, "やってみる"), "やってみる");
    }

    #[test]
    fn real_dict_learning_miru_respects_left_context() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/dict/sanmi.dict");
        if !path.is_file() {
            return;
        }
        let d = Dictionary::open(&path).expect("open sanmi.dict");
        let mut l = crate::learn::Learner::in_memory();
        l.learn_with_left(crate::layout::Language::Japanese, "えいがを", "映画を", "");
        l.learn_with_left(crate::layout::Language::Japanese, "みる", "観る", "映画を");
        let s = (*l.snapshot()).clone();
        let conv = |reading: &str| {
            let g = InputGraph::new(&kana_view(reading), None);
            convert_with(&d, &g, 3, Some(&s.japanese))[0].text.clone()
        };
        assert_eq!(conv("えいがをみる"), "映画を観る");
        assert_eq!(conv("やってみる"), "やってみる");
        assert_eq!(conv("ほんをみる"), "本を見る");
        assert_eq!(conv("どらまをみる"), "ドラマを見る");
    }

    /// Homophone fixture: 葉 is cheaper than 歯, フル is cheaper than 降る,
    /// 上 is cheaper than 神. POS ids: 0 BOS/EOS, 1 noun, 2 particle, 3 verb.
    fn homophone_fixture(with_bigrams: bool) -> Dictionary {
        let n = 5;
        let mut m = vec![1000i16; n * n];
        let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
        set(0, 1, 0);
        set(0, 3, 100);
        set(1, 2, 0);
        set(2, 1, 50);
        set(2, 3, 0);
        set(1, 0, 0);
        set(3, 0, 0);
        set(1, 3, 500);
        let mut b = Builder::new(n, m, 4);
        b.set_flags(2, FLAG_ATTACH);
        b.add("は", 1, 1, 800, "葉");
        b.add("は", 1, 1, 1400, "歯");
        b.add("を", 2, 2, 100, "を");
        b.add("みがく", 3, 3, 800, "磨く");
        b.add("あめ", 1, 1, 900, "雨");
        b.add("あめ", 1, 1, 1200, "飴");
        b.add("が", 2, 2, 100, "が");
        b.add("ふる", 3, 3, 700, "フル");
        b.add("ふる", 3, 3, 1300, "降る");
        b.add("かみ", 1, 1, 800, "上");
        b.add("かみ", 1, 1, 1300, "神");
        b.add("に", 2, 2, 100, "に");
        b.add("いのる", 3, 3, 800, "祈る");
        if with_bigrams {
            b.add_bigram(crate::dict::BIGRAM_SKIP, "歯", "磨く", -900);
            b.add_bigram(crate::dict::BIGRAM_SKIP, "雨", "降る", -900);
            b.add_bigram(crate::dict::BIGRAM_SKIP, "神", "祈る", -900);
            b.add_bigram(crate::dict::BIGRAM_ADJ, "歯", "を", -50);
            b.add_bigram(crate::dict::BIGRAM_ADJ, "を", "磨く", -50);
        }
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn convert_one(d: &Dictionary, reading: &str) -> String {
        let g = InputGraph::new(&kana_view(reading), None);
        convert(d, &g, 1)[0].text.clone()
    }

    #[test]
    fn skip_bigram_picks_context_homophones() {
        let plain = homophone_fixture(false);
        assert_eq!(convert_one(&plain, "はをみがく"), "葉を磨く");
        assert_eq!(convert_one(&plain, "あめがふる"), "雨がフル");
        assert_eq!(convert_one(&plain, "かみにいのる"), "上に祈る");
        let ranked = homophone_fixture(true);
        assert_eq!(convert_one(&ranked, "はをみがく"), "歯を磨く");
        assert_eq!(convert_one(&ranked, "あめがふる"), "雨が降る");
        assert_eq!(convert_one(&ranked, "かみにいのる"), "神に祈る");
        let g = InputGraph::new(&kana_view("はをみがく"), None);
        assert_eq!(
            convert(&ranked, &g, 1)[0].text,
            convert(&ranked, &g, 10)[0].text
        );
    }

    #[test]
    fn unseen_bigram_keeps_word_cost_ranking() {
        // Only an unrelated pair: unseen homophones stay as the cheaper
        // dictionary words.
        let n = 5;
        let mut m = vec![1000i16; n * n];
        let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
        set(0, 1, 0);
        set(1, 2, 0);
        set(2, 3, 0);
        set(3, 0, 0);
        let mut b = Builder::new(n, m, 4);
        b.set_flags(2, FLAG_ATTACH);
        b.add("は", 1, 1, 800, "葉");
        b.add("は", 1, 1, 1400, "歯");
        b.add("を", 2, 2, 100, "を");
        b.add("みがく", 3, 3, 800, "磨く");
        b.add_bigram(crate::dict::BIGRAM_SKIP, "雨", "降る", -900);
        let d = Dictionary::from_bytes(b.build().unwrap()).unwrap();
        assert_eq!(convert_one(&d, "はをみがく"), "葉を磨く");
    }
}
