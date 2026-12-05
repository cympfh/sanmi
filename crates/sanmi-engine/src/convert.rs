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

use crate::dict::Dictionary;
use crate::kana::{is_kana_str, to_katakana, KanaPiece, KanaTable, KanaView};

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
}

/// A conversion candidate for the whole input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub cost: i32,
    /// Units covered by the first word (for a future segment UI).
    pub first_len: usize,
}

/// Collects dictionary words starting at `start`, following every reading
/// alternative of the input graph through the fst.
fn lookup_from(dict: &Dictionary, g: &InputGraph, start: usize, out: &mut Vec<Node>) {
    let fst = dict.fst();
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
    let mut by_end: HashMap<usize, Vec<Node>> = HashMap::new();
    for (end, value) in groups {
        for e in dict.entries_at(value) {
            by_end.entry(end).or_default().push(Node {
                start,
                end,
                lid: e.lid,
                rid: e.rid,
                cost: e.cost as i32,
                surface: e.surface,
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

/// Converts the input graph. Returns whole-input candidates, best first: the
/// best sentence, then sentences that start with a different first word.
pub fn convert(dict: &Dictionary, g: &InputGraph, limit: usize) -> Vec<Candidate> {
    let n = g.len();
    if n == 0 {
        return Vec::new();
    }
    let mut nodes: Vec<Node> = Vec::new();
    for start in 0..n {
        lookup_from(dict, g, start, &mut nodes);
        // Pass-through node so every position stays reachable.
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
        });
    }
    let mut by_start: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, node) in nodes.iter().enumerate() {
        by_start[node.start].push(i);
    }
    // Backward pass: best cost from the end of each node to EOS.
    const INF: i32 = i32::MAX / 4;
    let mut best = vec![INF; nodes.len()];
    let mut next: Vec<Option<usize>> = vec![None; nodes.len()];
    for start in (0..n).rev() {
        for &i in &by_start[start] {
            let node = &nodes[i];
            if node.end == n {
                best[i] = dict.conn(node.rid, 0);
                continue;
            }
            for &j in &by_start[node.end] {
                if best[j] >= INF {
                    continue;
                }
                let c = dict.conn(node.rid, nodes[j].lid) + nodes[j].cost + best[j];
                if c < best[i] {
                    best[i] = c;
                    next[i] = Some(j);
                }
            }
        }
    }
    let mut scored: Vec<(i32, usize)> = by_start[0]
        .iter()
        .filter(|&&i| best[i] < INF)
        .map(|&i| (dict.conn(0, nodes[i].lid) + nodes[i].cost + best[i], i))
        .collect();
    scored.sort();
    let mut out: Vec<Candidate> = Vec::new();
    for (cost, i) in scored {
        let mut text = String::new();
        let mut cur = Some(i);
        while let Some(k) = cur {
            text.push_str(&nodes[k].surface);
            cur = next[k];
        }
        if out.iter().any(|c| c.text == text) {
            continue;
        }
        out.push(Candidate {
            text,
            cost,
            first_len: nodes[i].end,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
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
    let g = InputGraph::new(view, table);
    let mut out: Vec<String> = Vec::new();
    let push = |s: String, out: &mut Vec<String>| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    if let Some(d) = dict {
        for c in convert(d, &g, limit) {
            push(c.text, &mut out);
        }
    }
    if let Some(k) = g.plain_kana() {
        if is_kana_str(&k) {
            push(k.clone(), &mut out);
            push(to_katakana(&k), &mut out);
        }
    }
    push(view.to_string(), &mut out);
    out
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
        Dictionary::from_bytes(b.build().unwrap()).unwrap()
    }

    fn kana_view(s: &str) -> KanaView {
        KanaView {
            pieces: vec![KanaPiece::Kana(s.into())],
        }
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
}
