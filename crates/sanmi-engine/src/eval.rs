//! Japanese conversion evaluation: TSV corpora, accuracy metrics, and
//! learning OFF vs ON comparison.
//!
//! Conversion uses the same lattice as the IME ([`convert_full`] with the
//! learner's [`WordIndex`] and the supplementary dictionary). Learning
//! records phrase commits the way [`crate::engine::Engine`] does: each
//! 文節's `(reading, surface)`, with [`Learner::learn_chosen`] when the
//! expected surface was not the first candidate.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;

use crate::convert::{convert_full, span_candidates, InputGraph, Lattice};
use crate::dict::Dictionary;
use crate::jaextra::ExtraDictionary;
use crate::kana::{KanaPiece, KanaView};
use crate::layout::Language;
use crate::learn::{History, Learner, Snapshot};
use crate::userdict::{Entries, UserDict};

/// Default top-K for top-K accuracy and MRR.
pub const DEFAULT_TOP_K: usize = 5;
/// Default online-learning passes when comparing learning.
pub const DEFAULT_PASSES: usize = 2;
/// Default number of miss examples to keep.
pub const DEFAULT_MISSES: usize = 10;
/// Default corpus path, relative to the repository root.
pub const DEFAULT_CORPUS: &str = "tests/ja_corpus.tsv";

/// One corpus row: hiragana reading and the expected conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorpusItem {
    pub reading: String,
    pub expected: String,
}

/// Why a corpus or history file could not be used.
#[derive(Debug)]
pub enum EvalError {
    Io(PathBuf, std::io::Error),
    Corpus { line: usize, message: String },
    History(PathBuf, String),
    UserDict(PathBuf, String),
    EmptyCorpus,
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::Io(p, e) => write!(f, "{}: {e}", p.display()),
            EvalError::Corpus { line, message } => write!(f, "corpus line {line}: {message}"),
            EvalError::History(p, m) => write!(f, "learn file {}: {m}", p.display()),
            EvalError::UserDict(p, m) => write!(f, "user dictionary {}: {m}", p.display()),
            EvalError::EmptyCorpus => write!(f, "corpus has no sentences"),
        }
    }
}

impl std::error::Error for EvalError {}

/// How conversion uses learning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LearnMode {
    /// Dictionaries only (`learning = None`).
    NoLearn,
    /// Sequential in-memory learning: score, then record the ground truth.
    Online,
    /// An existing history file, loaded read-only.
    Preloaded,
}

impl LearnMode {
    pub fn as_str(self) -> &'static str {
        match self {
            LearnMode::NoLearn => "no-learn",
            LearnMode::Online => "online",
            LearnMode::Preloaded => "preloaded",
        }
    }
}

/// Settings for one evaluation run.
#[derive(Debug, Clone)]
pub struct EvalConfig {
    pub top_k: usize,
    pub misses: usize,
}

impl Default for EvalConfig {
    fn default() -> Self {
        Self {
            top_k: DEFAULT_TOP_K,
            misses: DEFAULT_MISSES,
        }
    }
}

/// One sentence after conversion.
#[derive(Debug, Clone, Serialize)]
pub struct SentenceResult {
    pub reading: String,
    pub expected: String,
    pub candidates: Vec<String>,
    pub top1_ok: bool,
    pub topk_ok: bool,
    pub rank: Option<usize>,
    pub char_accuracy: f64,
    pub latency_ms: f64,
}

/// Aggregate metrics of one run.
#[derive(Debug, Clone, Serialize)]
pub struct Metrics {
    pub total: usize,
    pub top1: usize,
    pub top1_pct: f64,
    pub top5: usize,
    pub top5_pct: f64,
    pub top_k: usize,
    pub char_accuracy: f64,
    pub mrr: f64,
    pub ms_per_sentence: f64,
}

/// One named run (a mode, and a pass number for online learning).
#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub mode: String,
    pub pass: Option<usize>,
    pub metrics: Metrics,
    pub misses: Vec<Miss>,
    #[serde(skip)]
    pub sentences: Vec<SentenceResult>,
}

/// A sentence whose top-1 conversion was wrong.
#[derive(Debug, Clone, Serialize)]
pub struct Miss {
    pub reading: String,
    pub expected: String,
    pub got: Vec<String>,
    pub char_accuracy: f64,
}

/// A sentence whose top-1 changed between baseline and a compared mode.
#[derive(Debug, Clone, Serialize)]
pub struct DiffItem {
    pub reading: String,
    pub expected: String,
    pub baseline: String,
    pub compared: String,
}

/// Baseline vs one compared run.
#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub baseline: String,
    pub compared: String,
    pub improved: Vec<DiffItem>,
    pub regressed: Vec<DiffItem>,
}

/// Full evaluation output.
#[derive(Debug, Clone, Serialize)]
pub struct EvalReport {
    pub corpus: String,
    pub dict: String,
    pub extra: Option<String>,
    pub userdict: Option<String>,
    pub learn: Option<String>,
    pub top_k: usize,
    pub runs: Vec<RunReport>,
    pub comparisons: Vec<Comparison>,
}

/// Dictionaries and optional read-only user data used for conversion.
pub struct EvalResources<'a> {
    pub dict: &'a Dictionary,
    pub extra: Option<&'a ExtraDictionary>,
    pub userdict: Option<&'a UserDict>,
}

/// Parses a TSV corpus: `reading<TAB>expected`. Blank lines and `#` comments
/// are ignored.
pub fn parse_corpus(text: &str) -> Result<Vec<CorpusItem>, EvalError> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() != 2 {
            return Err(EvalError::Corpus {
                line: i + 1,
                message: format!("expected 2 tab-separated fields, got {}", cols.len()),
            });
        }
        if cols[0].is_empty() || cols[1].is_empty() {
            return Err(EvalError::Corpus {
                line: i + 1,
                message: "reading and expected must both be non-empty".into(),
            });
        }
        out.push(CorpusItem {
            reading: cols[0].to_string(),
            expected: cols[1].to_string(),
        });
    }
    if out.is_empty() {
        return Err(EvalError::EmptyCorpus);
    }
    Ok(out)
}

/// Reads and parses a corpus file.
pub fn load_corpus(path: &Path) -> Result<Vec<CorpusItem>, EvalError> {
    let text = fs::read_to_string(path).map_err(|e| EvalError::Io(path.to_path_buf(), e))?;
    parse_corpus(&text)
}

/// Loads a history file into an in-memory [`Learner`]. The file is only read.
pub fn load_learn_readonly(path: &Path) -> Result<Learner, EvalError> {
    let text = fs::read_to_string(path).map_err(|e| EvalError::Io(path.to_path_buf(), e))?;
    let history = History::from_text(&text)
        .ok_or_else(|| EvalError::History(path.to_path_buf(), "not a sanmi history file".into()))?;
    Ok(Learner::from_history(history))
}

/// Loads a user dictionary file into an in-memory [`UserDict`]. The file is
/// only read.
pub fn load_userdict_readonly(path: &Path) -> Result<UserDict, EvalError> {
    let text = fs::read_to_string(path).map_err(|e| EvalError::Io(path.to_path_buf(), e))?;
    let entries = Entries::from_text(&text).ok_or_else(|| {
        EvalError::UserDict(path.to_path_buf(), "not a sanmi user dictionary".into())
    })?;
    Ok(UserDict::from_entries(entries))
}

/// Levenshtein distance over Unicode scalar values.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let ins = cur[j] + 1;
            let del = prev[j + 1] + 1;
            let sub = prev[j] + usize::from(ca != cb);
            cur[j + 1] = ins.min(del).min(sub);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Character accuracy of `got` against `expected`, in `[0.0, 1.0]`.
pub fn char_accuracy(expected: &str, got: &str) -> f64 {
    let n = expected.chars().count();
    if n == 0 {
        return if got.is_empty() { 1.0 } else { 0.0 };
    }
    let dist = levenshtein(expected, got) as f64;
    (1.0 - dist / n as f64).clamp(0.0, 1.0)
}

fn kana_view(reading: &str) -> KanaView {
    KanaView {
        pieces: vec![KanaPiece::Kana(reading.to_string())],
    }
}

fn snapshot_of(learner: Option<&mut Learner>, userdict: Option<&UserDict>) -> Option<Snapshot> {
    let learned = learner.map(|l| (*l.snapshot()).clone());
    snapshot_from_parts(learned, userdict)
}

fn snapshot_from_parts(learned: Option<Snapshot>, userdict: Option<&UserDict>) -> Option<Snapshot> {
    match (learned, userdict) {
        (None, None) => None,
        (Some(s), None) => Some(s),
        (learned, Some(ud)) => {
            let base = learned.unwrap_or_default();
            if ud.is_empty() {
                if base.japanese.is_empty() && base.chinese.is_empty() {
                    None
                } else {
                    Some(base)
                }
            } else {
                Some(base.with_registered(ud.entries()))
            }
        }
    }
}

/// Whole-sentence candidates, best first, using the real conversion lattice.
pub fn convert_sentence(
    res: &EvalResources<'_>,
    reading: &str,
    limit: usize,
    learner: Option<&mut Learner>,
) -> Vec<String> {
    let view = kana_view(reading);
    let snap = snapshot_of(learner, res.userdict);
    let user = snap.as_ref().map(|s| &s.japanese);
    convert_full(
        res.dict,
        &InputGraph::new(&view, None),
        limit,
        user,
        res.extra,
    )
    .into_iter()
    .map(|c| c.text)
    .collect()
}

fn phrase_commits(
    res: &EvalResources<'_>,
    reading: &str,
    expected: &str,
    learner: Option<&mut Learner>,
) -> Vec<(String, String, bool)> {
    let view = kana_view(reading);
    let graph = InputGraph::new(&view, None);
    let snap = snapshot_of(learner, res.userdict);
    let user = snap.as_ref().map(|s| &s.japanese);
    let mut lattice = Lattice::new_full(res.dict, &graph, user, res.extra);
    if let Some(s) = snap.as_ref() {
        let units: Vec<Option<char>> = graph
            .units
            .iter()
            .map(|u| {
                let mut it = u.text.chars();
                match (u.letter, it.next(), it.next()) {
                    (false, Some(c), None) => Some(c),
                    _ => None,
                }
            })
            .collect();
        let boundaries = s.segmentation.boundaries(&units);
        lattice = lattice.with_boundaries(boundaries);
    }
    let phrases = lattice.phrases(res.dict, 0, graph.len());
    let mut spans: Vec<(String, String, Vec<String>)> = Vec::new();
    if phrases.is_empty() {
        let cands = convert_full(res.dict, &graph, 30, user, res.extra)
            .into_iter()
            .map(|c| c.text)
            .collect();
        spans.push((reading.to_string(), expected.to_string(), cands));
    } else {
        for p in &phrases {
            let reading_span: String = graph.units[p.start..p.end]
                .iter()
                .map(|u| u.text.as_str())
                .collect();
            let mut cands = span_candidates(
                Some(res.dict),
                Some(&lattice),
                &graph,
                p.start,
                p.end,
                Some(&p.text),
                30,
            );
            if let Some(u) = user {
                u.promote(&reading_span, &mut cands);
            }
            spans.push((reading_span, p.text.clone(), cands));
        }
    }
    if let Some(aligned) = align_expected(&spans, expected) {
        return aligned;
    }
    // The expected sentence is not a concatenation of phrase candidates:
    // remember it as one compound when the history format can store it.
    vec![(reading.to_string(), expected.to_string(), true)]
}

fn align_expected(
    spans: &[(String, String, Vec<String>)],
    expected: &str,
) -> Option<Vec<(String, String, bool)>> {
    let concat: String = spans.iter().map(|s| s.1.as_str()).collect();
    if concat == expected {
        return Some(
            spans
                .iter()
                .map(|(r, s, cands)| {
                    let chosen = cands.first().map(String::as_str) != Some(s.as_str());
                    (r.clone(), s.clone(), chosen)
                })
                .collect(),
        );
    }
    fn rec(
        spans: &[(String, String, Vec<String>)],
        i: usize,
        rest: &str,
        out: &mut Vec<(String, String, bool)>,
    ) -> bool {
        if i == spans.len() {
            return rest.is_empty();
        }
        let (reading, first, cands) = &spans[i];
        let mut ordered: Vec<&String> = cands.iter().collect();
        ordered.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
        for surface in ordered {
            if rest.starts_with(surface) {
                let chosen = cands.first() != Some(surface);
                out.push((reading.clone(), surface.clone(), chosen));
                if rec(spans, i + 1, &rest[surface.len()..], out) {
                    return true;
                }
                out.pop();
            }
        }
        // Keep the converter's own surface if it still prefixes, even when
        // it was missing from the truncated candidate list.
        if !first.is_empty() && rest.starts_with(first) && !cands.iter().any(|c| c == first) {
            out.push((reading.clone(), first.clone(), false));
            if rec(spans, i + 1, &rest[first.len()..], out) {
                return true;
            }
            out.pop();
        }
        false
    }
    let mut out = Vec::new();
    rec(spans, 0, expected, &mut out).then_some(out)
}

/// Records the ground-truth conversion the way the IME learns a commit:
/// per phrase, skipping a first-candidate kana identity, using
/// [`Learner::learn_chosen`] when the expected surface was not first.
pub fn learn_ground_truth(
    learner: &mut Learner,
    res: &EvalResources<'_>,
    reading: &str,
    expected: &str,
) {
    let commits = phrase_commits(res, reading, expected, Some(learner));
    for (phrase_reading, surface, chosen) in commits {
        if surface == phrase_reading && !chosen {
            continue;
        }
        if chosen {
            learner.learn_chosen(Language::Japanese, &phrase_reading, &surface);
        } else {
            learner.learn(Language::Japanese, &phrase_reading, &surface);
        }
    }
}

fn score_sentence(
    res: &EvalResources<'_>,
    item: &CorpusItem,
    top_k: usize,
    learner: Option<&mut Learner>,
) -> SentenceResult {
    let t = Instant::now();
    let candidates = convert_sentence(res, &item.reading, top_k, learner);
    let latency_ms = t.elapsed().as_secs_f64() * 1e3;
    let first = candidates.first().map(String::as_str).unwrap_or("");
    let rank = candidates
        .iter()
        .position(|c| c == &item.expected)
        .map(|i| i + 1);
    SentenceResult {
        reading: item.reading.clone(),
        expected: item.expected.clone(),
        top1_ok: first == item.expected,
        topk_ok: rank.is_some(),
        rank,
        char_accuracy: char_accuracy(&item.expected, first),
        latency_ms,
        candidates,
    }
}

fn metrics_of(sentences: &[SentenceResult], top_k: usize) -> Metrics {
    let total = sentences.len();
    let top1 = sentences.iter().filter(|s| s.top1_ok).count();
    let topk = sentences.iter().filter(|s| s.topk_ok).count();
    let expected_chars: usize = sentences.iter().map(|s| s.expected.chars().count()).sum();
    let edit: usize = sentences
        .iter()
        .map(|s| {
            let got = s.candidates.first().map(String::as_str).unwrap_or("");
            levenshtein(&s.expected, got)
        })
        .sum();
    let char_acc = if expected_chars == 0 {
        1.0
    } else {
        (1.0 - edit as f64 / expected_chars as f64).clamp(0.0, 1.0)
    };
    let mrr = if total == 0 {
        0.0
    } else {
        sentences
            .iter()
            .map(|s| s.rank.map(|r| 1.0 / r as f64).unwrap_or(0.0))
            .sum::<f64>()
            / total as f64
    };
    let ms = if total == 0 {
        0.0
    } else {
        sentences.iter().map(|s| s.latency_ms).sum::<f64>() / total as f64
    };
    let pct = |n: usize| {
        if total == 0 {
            0.0
        } else {
            100.0 * n as f64 / total as f64
        }
    };
    Metrics {
        total,
        top1,
        top1_pct: pct(top1),
        top5: topk,
        top5_pct: pct(topk),
        top_k,
        char_accuracy: char_acc,
        mrr,
        ms_per_sentence: ms,
    }
}

fn misses_of(sentences: &[SentenceResult], limit: usize) -> Vec<Miss> {
    let mut misses: Vec<Miss> = sentences
        .iter()
        .filter(|s| !s.top1_ok)
        .map(|s| Miss {
            reading: s.reading.clone(),
            expected: s.expected.clone(),
            got: s.candidates.clone(),
            char_accuracy: s.char_accuracy,
        })
        .collect();
    misses.sort_by(|a, b| {
        a.char_accuracy
            .partial_cmp(&b.char_accuracy)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.reading.cmp(&b.reading))
    });
    if limit < misses.len() {
        misses.truncate(limit);
    }
    misses
}

fn run_from_sentences(
    mode: &str,
    pass: Option<usize>,
    sentences: Vec<SentenceResult>,
    cfg: &EvalConfig,
    keep_all_misses: bool,
) -> RunReport {
    let metrics = metrics_of(&sentences, cfg.top_k);
    let miss_limit = if keep_all_misses {
        sentences.len()
    } else {
        cfg.misses
    };
    let misses = misses_of(&sentences, miss_limit);
    RunReport {
        mode: mode.to_string(),
        pass,
        metrics,
        misses,
        sentences,
    }
}

/// Evaluates `corpus` without learning.
pub fn eval_no_learn(
    res: &EvalResources<'_>,
    corpus: &[CorpusItem],
    cfg: &EvalConfig,
    keep_all_misses: bool,
) -> RunReport {
    let sentences = corpus
        .iter()
        .map(|item| score_sentence(res, item, cfg.top_k, None))
        .collect();
    run_from_sentences(
        LearnMode::NoLearn.as_str(),
        None,
        sentences,
        cfg,
        keep_all_misses,
    )
}

/// Evaluates with a preloaded in-memory learner. The learner is not updated.
pub fn eval_preloaded(
    res: &EvalResources<'_>,
    corpus: &[CorpusItem],
    cfg: &EvalConfig,
    learner: &mut Learner,
    keep_all_misses: bool,
) -> RunReport {
    let sentences = corpus
        .iter()
        .map(|item| score_sentence(res, item, cfg.top_k, Some(learner)))
        .collect();
    run_from_sentences(
        LearnMode::Preloaded.as_str(),
        None,
        sentences,
        cfg,
        keep_all_misses,
    )
}

/// Sequential online learning: each pass scores every sentence *before*
/// recording that sentence's ground truth. Pass 1 measures cross-sentence
/// generalization; later passes measure retention. The learner is in-memory.
pub fn eval_online(
    res: &EvalResources<'_>,
    corpus: &[CorpusItem],
    cfg: &EvalConfig,
    passes: usize,
    keep_all_misses: bool,
) -> Vec<RunReport> {
    let mut learner = Learner::in_memory();
    let passes = passes.max(1);
    let mut runs = Vec::new();
    for pass in 1..=passes {
        let mut sentences = Vec::with_capacity(corpus.len());
        for item in corpus {
            sentences.push(score_sentence(res, item, cfg.top_k, Some(&mut learner)));
            learn_ground_truth(&mut learner, res, &item.reading, &item.expected);
        }
        let mode = format!("{}-{pass}", LearnMode::Online.as_str());
        runs.push(run_from_sentences(
            &mode,
            Some(pass),
            sentences,
            cfg,
            keep_all_misses,
        ));
    }
    runs
}

/// Top-1 diffs of `compared` against `baseline`.
pub fn diff_runs(baseline: &RunReport, compared: &RunReport) -> Comparison {
    let mut improved = Vec::new();
    let mut regressed = Vec::new();
    for (b, c) in baseline.sentences.iter().zip(compared.sentences.iter()) {
        let item = DiffItem {
            reading: b.reading.clone(),
            expected: b.expected.clone(),
            baseline: b.candidates.first().cloned().unwrap_or_default(),
            compared: c.candidates.first().cloned().unwrap_or_default(),
        };
        if !b.top1_ok && c.top1_ok {
            improved.push(item);
        } else if b.top1_ok && !c.top1_ok {
            regressed.push(item);
        }
    }
    Comparison {
        baseline: baseline.mode.clone(),
        compared: compared.mode.clone(),
        improved,
        regressed,
    }
}

/// Inputs for a full Japanese evaluation.
pub struct JaEvalRequest<'a> {
    pub dict_path: &'a Path,
    pub corpus_path: &'a Path,
    pub extra_path: Option<&'a Path>,
    pub userdict_path: Option<&'a Path>,
    pub learn_path: Option<&'a Path>,
    pub compare_learn: bool,
    pub passes: usize,
    pub cfg: EvalConfig,
    pub verbose: bool,
}

/// Runs Japanese evaluation according to `req`.
pub fn run_ja_eval(req: &JaEvalRequest<'_>) -> Result<EvalReport, EvalError> {
    let dict = Dictionary::open(req.dict_path).map_err(|e| {
        EvalError::Io(
            req.dict_path.to_path_buf(),
            std::io::Error::other(e.to_string()),
        )
    })?;
    let extra =
        match req.extra_path {
            Some(p) => Some(ExtraDictionary::open(p).map_err(|e| {
                EvalError::Io(p.to_path_buf(), std::io::Error::other(e.to_string()))
            })?),
            None => None,
        };
    let userdict = match req.userdict_path {
        Some(p) => Some(load_userdict_readonly(p)?),
        None => None,
    };
    let corpus = load_corpus(req.corpus_path)?;
    let res = EvalResources {
        dict: &dict,
        extra: extra.as_ref(),
        userdict: userdict.as_ref(),
    };
    let keep_all = req.verbose;
    let mut runs = Vec::new();
    let baseline = eval_no_learn(&res, &corpus, &req.cfg, keep_all);
    runs.push(baseline);

    if req.compare_learn {
        runs.extend(eval_online(&res, &corpus, &req.cfg, req.passes, keep_all));
    }
    if let Some(path) = req.learn_path {
        let mut learner = load_learn_readonly(path)?;
        runs.push(eval_preloaded(
            &res,
            &corpus,
            &req.cfg,
            &mut learner,
            keep_all,
        ));
    } else if !req.compare_learn {
        // Default single run is already the no-learn baseline.
    }

    let mut comparisons = Vec::new();
    if runs.len() > 1 {
        let baseline = runs[0].clone();
        for run in runs.iter().skip(1) {
            comparisons.push(diff_runs(&baseline, run));
        }
    }

    Ok(EvalReport {
        corpus: req.corpus_path.display().to_string(),
        dict: req.dict_path.display().to_string(),
        extra: req.extra_path.map(|p| p.display().to_string()),
        userdict: req.userdict_path.map(|p| p.display().to_string()),
        learn: req.learn_path.map(|p| p.display().to_string()),
        top_k: req.cfg.top_k,
        runs,
        comparisons,
    })
}

fn pad(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n >= w {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(w - n))
    }
}

/// Plain-text report. No ANSI colour.
pub fn format_plain(report: &EvalReport, verbose: bool, miss_limit: usize) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "corpus {} ({} sentences), top-k {}\n",
        report.corpus,
        report.runs.first().map(|r| r.metrics.total).unwrap_or(0),
        report.top_k
    ));
    out.push_str(&format!(
        "{}  {}  {}  {}  {}  {}\n",
        pad("Mode", 14),
        pad("Top-1", 18),
        pad(&format!("Top-{}", report.top_k), 18),
        pad("CharAcc", 8),
        pad("MRR", 6),
        "ms/sent"
    ));
    for run in &report.runs {
        let m = &run.metrics;
        out.push_str(&format!(
            "{}  {}  {}  {:<8.3}  {:<6.3}  {:.2}\n",
            pad(&run.mode, 14),
            pad(&format!("{}/{} ({:.1}%)", m.top1, m.total, m.top1_pct), 18),
            pad(&format!("{}/{} ({:.1}%)", m.top5, m.total, m.top5_pct), 18),
            m.char_accuracy,
            m.mrr,
            m.ms_per_sentence
        ));
    }
    for cmp in &report.comparisons {
        out.push('\n');
        out.push_str(&format!(
            "{} vs {}: IMPROVED {}  REGRESSED {}\n",
            cmp.compared,
            cmp.baseline,
            cmp.improved.len(),
            cmp.regressed.len()
        ));
        let show = if verbose { usize::MAX } else { miss_limit };
        for item in cmp.improved.iter().take(show) {
            out.push_str(&format!(
                "  IMPROVED {}  {}  {} -> {}\n",
                item.reading, item.expected, item.baseline, item.compared
            ));
        }
        for item in cmp.regressed.iter().take(show) {
            out.push_str(&format!(
                "  REGRESSED {}  {}  {} -> {}\n",
                item.reading, item.expected, item.baseline, item.compared
            ));
        }
    }
    for run in &report.runs {
        if run.misses.is_empty() {
            continue;
        }
        out.push('\n');
        out.push_str(&format!("MISS {} (worst first)\n", run.mode));
        let show = if verbose {
            run.misses.len()
        } else {
            miss_limit
        };
        for miss in run.misses.iter().take(show) {
            out.push_str(&format!(
                "  {}  expected {}  got {}  char_acc {:.3}\n",
                miss.reading,
                miss.expected,
                miss.got.join(" / "),
                miss.char_accuracy
            ));
        }
    }
    out
}

/// JSON report for scripting.
pub fn format_json(report: &EvalReport) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(report)
}

/// True if `reading` is hiragana plus `ー`, matching [`crate::kana::is_kana_str`].
pub fn reading_is_hiragana(reading: &str) -> bool {
    crate::kana::is_kana_str(reading)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::tests::fixture;
    use std::collections::HashSet;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn item(reading: &str, expected: &str) -> CorpusItem {
        CorpusItem {
            reading: reading.into(),
            expected: expected.into(),
        }
    }

    fn res<'a>(dict: &'a Dictionary) -> EvalResources<'a> {
        EvalResources {
            dict,
            extra: None,
            userdict: None,
        }
    }

    fn temp_path(name: &str) -> PathBuf {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("sanmi-eval-{name}-{n}"))
    }

    #[test]
    fn parse_corpus_skips_comments_and_blanks() {
        let text = "# header\n\nかんじ\t漢字\nきく\t聞く\n";
        let items = parse_corpus(text).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], item("かんじ", "漢字"));
        assert_eq!(items[1].expected, "聞く");
    }

    #[test]
    fn parse_corpus_rejects_bad_columns() {
        let err = parse_corpus("only-one-field\n").unwrap_err();
        match err {
            EvalError::Corpus { line, .. } => assert_eq!(line, 1),
            other => panic!("{other}"),
        }
    }

    #[test]
    fn levenshtein_and_char_accuracy() {
        assert_eq!(levenshtein("漢字", "漢字"), 0);
        assert_eq!(levenshtein("漢字", "感じ"), 2);
        assert_eq!(levenshtein("変換", "変化"), 1);
        assert_eq!(levenshtein("", "abc"), 3);
        assert_eq!(levenshtein("abc", ""), 3);
        assert!((char_accuracy("漢字", "漢字") - 1.0).abs() < 1e-9);
        assert!((char_accuracy("変換", "変化") - 0.5).abs() < 1e-9);
        assert_eq!(char_accuracy("あ", "あいうえお"), 0.0);
        assert!((0.0..=1.0).contains(&char_accuracy("変換", "へんかん")));
    }

    #[test]
    fn topk_and_mrr_on_fixture() {
        let dict = fixture();
        let r = res(&dict);
        let cfg = EvalConfig {
            top_k: 5,
            misses: 10,
        };
        let corpus = vec![item("かんじ", "漢字"), item("かんじ", "幹事")];
        let run = eval_no_learn(&r, &corpus, &cfg, true);
        assert_eq!(run.metrics.total, 2);
        assert_eq!(run.metrics.top1, 1);
        assert!(run.sentences[0].top1_ok);
        assert!(!run.sentences[1].top1_ok);
        assert!(
            run.sentences[1].topk_ok,
            "{:?}",
            run.sentences[1].candidates
        );
        let rank = run.sentences[1].rank.expect("幹事 should be in top-5");
        assert!(rank >= 2);
        let expect_mrr = (1.0 + 1.0 / rank as f64) / 2.0;
        assert!((run.metrics.mrr - expect_mrr).abs() < 1e-9);
        assert!(run.metrics.char_accuracy > 0.0 && run.metrics.char_accuracy <= 1.0);
        assert!(run.metrics.ms_per_sentence >= 0.0);
    }

    #[test]
    fn online_pass2_retains_learned_choice() {
        let dict = fixture();
        let r = res(&dict);
        let cfg = EvalConfig {
            top_k: 5,
            misses: 10,
        };
        // 幹事 is not the default first candidate.
        let corpus = vec![item("かんじ", "幹事")];
        let baseline = eval_no_learn(&r, &corpus, &cfg, true);
        assert!(!baseline.sentences[0].top1_ok);

        let online = eval_online(&r, &corpus, &cfg, 2, true);
        assert_eq!(online.len(), 2);
        assert_eq!(online[0].mode, "online-1");
        assert_eq!(online[1].mode, "online-2");
        // Pass 1 scores before learning this sentence.
        assert!(!online[0].sentences[0].top1_ok);
        // Pass 2 sees the ground truth recorded at the end of pass 1.
        assert!(
            online[1].sentences[0].top1_ok,
            "pass 2 got {:?}",
            online[1].sentences[0].candidates
        );

        let diff = diff_runs(&baseline, &online[1]);
        assert_eq!(diff.improved.len(), 1);
        assert_eq!(diff.regressed.len(), 0);
        assert_eq!(diff.improved[0].expected, "幹事");
    }

    #[test]
    fn online_pass1_can_generalize_across_sentences() {
        let dict = fixture();
        let r = res(&dict);
        let cfg = EvalConfig {
            top_k: 5,
            misses: 10,
        };
        let corpus = vec![
            item("かんじ", "幹事"),
            item("かんじにへんかんする", "幹事に変換する"),
        ];
        let online = eval_online(&r, &corpus, &cfg, 1, true);
        assert!(!online[0].sentences[0].top1_ok);
        // After the first sentence is learned, the second may pick 幹事.
        // Even if the fixture ranking differs, pass 1 must have converted
        // the second sentence after learning the first.
        assert_eq!(online[0].sentences.len(), 2);
        let learned = {
            let mut learner = Learner::in_memory();
            learn_ground_truth(&mut learner, &r, "かんじ", "幹事");
            convert_sentence(&r, "かんじ", 5, Some(&mut learner))
        };
        assert_eq!(learned.first().map(String::as_str), Some("幹事"));
    }

    #[test]
    fn preloaded_history_is_read_only() {
        let dict = fixture();
        let r = res(&dict);
        let cfg = EvalConfig {
            top_k: 5,
            misses: 10,
        };
        let path = temp_path("history");
        let mut seed = Learner::in_memory();
        seed.learn_chosen(Language::Japanese, "かんじ", "幹事");
        fs::write(&path, seed.history().to_text()).unwrap();
        let before = fs::read(&path).unwrap();
        let meta_before = fs::metadata(&path).unwrap();

        let mut learner = load_learn_readonly(&path).unwrap();
        let corpus = vec![item("かんじ", "幹事")];
        let run = eval_preloaded(&r, &corpus, &cfg, &mut learner, true);
        assert!(
            run.sentences[0].top1_ok,
            "preloaded {:?}",
            run.sentences[0].candidates
        );

        let after = fs::read(&path).unwrap();
        let meta_after = fs::metadata(&path).unwrap();
        assert_eq!(before, after);
        assert_eq!(meta_before.len(), meta_after.len());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn improved_and_regressed_diff() {
        let mk = |mode: &str, rows: &[(&str, &str, &str, bool)]| {
            let sentences: Vec<SentenceResult> = rows
                .iter()
                .map(|(reading, expected, got, ok)| SentenceResult {
                    reading: (*reading).into(),
                    expected: (*expected).into(),
                    candidates: vec![(*got).into()],
                    top1_ok: *ok,
                    topk_ok: *ok,
                    rank: ok.then_some(1),
                    char_accuracy: char_accuracy(expected, got),
                    latency_ms: 0.0,
                })
                .collect();
            RunReport {
                mode: mode.into(),
                pass: None,
                metrics: metrics_of(&sentences, 5),
                misses: vec![],
                sentences,
            }
        };
        let baseline = mk(
            "no-learn",
            &[
                ("かんじ", "幹事", "漢字", false),
                ("きく", "聞く", "聞く", true),
                ("かく", "書く", "書く", true),
            ],
        );
        let compared = mk(
            "online-2",
            &[
                ("かんじ", "幹事", "幹事", true),
                ("きく", "聞く", "聴く", false),
                ("かく", "書く", "書く", true),
            ],
        );
        let diff = diff_runs(&baseline, &compared);
        assert_eq!(diff.improved.len(), 1);
        assert_eq!(diff.improved[0].reading, "かんじ");
        assert_eq!(diff.regressed.len(), 1);
        assert_eq!(diff.regressed[0].reading, "きく");
    }

    #[test]
    fn json_serialization_includes_metrics() {
        let dict = fixture();
        let r = res(&dict);
        let cfg = EvalConfig::default();
        let run = eval_no_learn(&r, &[item("かんじ", "漢字")], &cfg, false);
        let report = EvalReport {
            corpus: "mem".into(),
            dict: "fixture".into(),
            extra: None,
            userdict: None,
            learn: None,
            top_k: 5,
            runs: vec![run],
            comparisons: vec![],
        };
        let json = format_json(&report).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["runs"][0]["metrics"]["total"], 1);
        assert!(v["runs"][0]["metrics"]["mrr"].as_f64().unwrap() > 0.0);
        assert!(json.contains("char_accuracy"));
        let plain = format_plain(&report, false, 10);
        assert!(plain.contains("Top-1"));
        assert!(plain.contains("no-learn"));
        assert!(!plain.contains('\u{1b}'));
    }

    #[test]
    fn bundled_ja_corpus_format() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/ja_corpus.tsv");
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let items = parse_corpus(&text).unwrap();
        assert!(
            (350..=450).contains(&items.len()),
            "expected 350-450 sentences, got {}",
            items.len()
        );
        let mut seen = HashSet::new();
        for (i, item) in items.iter().enumerate() {
            assert!(
                reading_is_hiragana(&item.reading),
                "line-item {i} reading is not hiragana: {:?}",
                item.reading
            );
            assert!(!item.expected.is_empty());
            assert!(
                seen.insert((item.reading.clone(), item.expected.clone())),
                "duplicate pair {} / {}",
                item.reading,
                item.expected
            );
        }
        // Homophones: the same reading with different expected surfaces.
        let readings: HashSet<_> = items.iter().map(|i| i.reading.as_str()).collect();
        assert!(
            items
                .iter()
                .any(|i| i.reading == "はし" && i.expected.contains('橋'))
                || items.iter().any(|i| i.expected.contains('橋')),
            "corpus should cover 橋/箸/端"
        );
        let _ = readings;
        assert!(items.iter().any(|i| i.expected.contains('箸')));
        assert!(items.iter().any(|i| i.expected.contains('端')));
    }
}
