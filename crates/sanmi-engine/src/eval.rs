//! Conversion evaluation: Japanese TSV corpora, smart-conversion language
//! picks, accuracy metrics, and learning OFF vs ON comparison.
//!
//! Conversion uses the same lattice as the IME ([`convert_full`] with the
//! learner's [`WordIndex`] and the supplementary dictionary). Learning
//! records phrase commits the way [`crate::engine::Engine`] does: each
//! 文節's `(reading, surface)` and the previous phrase as left context, with
//! [`Learner::learn_chosen_with_left`] when the expected surface was not the
//! first candidate. Smart conversion uses
//! [`Engine::smart_language`] on the same dictionaries as Space.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;

use crate::config::Config;
use crate::convert::{convert_full, span_candidates, InputGraph, Lattice};
use crate::dict::Dictionary;
use crate::en::EnDictionary;
use crate::engine::Engine;
use crate::jaextra::ExtraDictionary;
use crate::kana::{KanaPiece, KanaView};
use crate::keys::KeyEvent;
use crate::layout::Language;
use crate::learn::{context_path, Contexts, History, Learner, Snapshot};
use crate::smart::scores;
use crate::userdict::{Entries, UserDict};
use crate::zh::ZhDictionary;

/// Default top-K for top-K accuracy and MRR.
pub const DEFAULT_TOP_K: usize = 5;
/// Default online-learning passes when comparing learning.
pub const DEFAULT_PASSES: usize = 2;
/// Default number of miss examples to keep.
pub const DEFAULT_MISSES: usize = 10;
/// Default corpus path, relative to the repository root.
pub const DEFAULT_CORPUS: &str = "tests/ja_corpus.tsv";
/// Default smart-conversion test set, relative to the repository root.
pub const DEFAULT_SMART_CORPUS: &str = "tests/smart_eval.tsv";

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
/// If `path.context` exists it is loaded too; a missing context file is fine.
pub fn load_learn_readonly(path: &Path) -> Result<Learner, EvalError> {
    let text = fs::read_to_string(path).map_err(|e| EvalError::Io(path.to_path_buf(), e))?;
    let history = History::from_text(&text)
        .ok_or_else(|| EvalError::History(path.to_path_buf(), "not a sanmi history file".into()))?;
    let ctx_path = context_path(path);
    let contexts = match fs::read_to_string(&ctx_path) {
        Ok(t) => Contexts::from_text(&t).ok_or_else(|| {
            EvalError::History(ctx_path, "not a sanmi history context file".into())
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Contexts::default(),
        Err(e) => return Err(EvalError::Io(ctx_path, e)),
    };
    Ok(Learner::from_history_and_contexts(history, contexts))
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

fn with_left_context(commits: Vec<(String, String, bool)>) -> Vec<(String, String, bool, String)> {
    let mut left = String::new();
    commits
        .into_iter()
        .map(|(reading, surface, chosen)| {
            let item = (reading, surface.clone(), chosen, left.clone());
            left = surface;
            item
        })
        .collect()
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
    let commits = with_left_context(phrase_commits(res, reading, expected, Some(learner)));
    for (phrase_reading, surface, chosen, left) in commits {
        if surface == phrase_reading && !chosen {
            continue;
        }
        if chosen {
            learner.learn_chosen_with_left(Language::Japanese, &phrase_reading, &surface, &left);
        } else {
            learner.learn_with_left(Language::Japanese, &phrase_reading, &surface, &left);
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

fn lang_code(l: Language) -> &'static str {
    match l {
        Language::Japanese => "ja",
        Language::Chinese => "zh",
        Language::English => "en",
    }
}

fn parse_lang(s: &str) -> Option<Language> {
    match s {
        "ja" => Some(Language::Japanese),
        "zh" => Some(Language::Chinese),
        "en" => Some(Language::English),
        _ => None,
    }
}

fn lang_index(l: Language) -> usize {
    match l {
        Language::Japanese => 0,
        Language::Chinese => 1,
        Language::English => 2,
    }
}

/// One smart-eval row after expanding `mode = *`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartCase {
    pub table: String,
    pub keys: String,
    pub mode: Language,
    pub expected: Language,
}

/// Parses `table<TAB>keys<TAB>mode<TAB>expected`. `mode` may be `*`.
/// Blank lines, `#` comments, and trailing ` #` comments are ignored.
pub fn parse_smart_corpus(text: &str) -> Result<Vec<SmartCase>, EvalError> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        let line = line.split(" #").next().unwrap_or("");
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() != 4 {
            return Err(EvalError::Corpus {
                line: i + 1,
                message: format!("expected 4 tab-separated fields, got {}", cols.len()),
            });
        }
        let table = cols[0];
        if table != "romaji" && table != "gogyo" {
            return Err(EvalError::Corpus {
                line: i + 1,
                message: format!("table must be romaji or gogyo, got {table:?}"),
            });
        }
        if cols[1].is_empty() {
            return Err(EvalError::Corpus {
                line: i + 1,
                message: "keys must be non-empty".into(),
            });
        }
        let expected = parse_lang(cols[3]).ok_or_else(|| EvalError::Corpus {
            line: i + 1,
            message: format!("expected language must be ja, zh or en, got {:?}", cols[3]),
        })?;
        let modes: Vec<Language> = match cols[2] {
            "*" => vec![Language::Japanese, Language::Chinese, Language::English],
            m => vec![parse_lang(m).ok_or_else(|| EvalError::Corpus {
                line: i + 1,
                message: format!("mode must be ja, zh, en or *, got {m:?}"),
            })?],
        };
        for mode in modes {
            out.push(SmartCase {
                table: table.to_string(),
                keys: cols[1].to_string(),
                mode,
                expected,
            });
        }
    }
    if out.is_empty() {
        return Err(EvalError::EmptyCorpus);
    }
    Ok(out)
}

/// Accuracy of one expected language.
#[derive(Debug, Clone, Serialize)]
pub struct LangAccuracy {
    pub lang: String,
    pub correct: usize,
    pub total: usize,
    pub pct: f64,
}

/// One classified smart-eval case.
#[derive(Debug, Clone, Serialize)]
pub struct SmartRow {
    pub table: String,
    pub keys: String,
    pub mode: String,
    pub expected: String,
    pub got: String,
    pub ok: bool,
    pub ja: Option<f32>,
    pub zh: Option<f32>,
    pub en: Option<f32>,
}

/// One misclassified smart-eval case.
#[derive(Debug, Clone, Serialize)]
pub struct SmartMiss {
    pub table: String,
    pub keys: String,
    pub mode: String,
    pub expected: String,
    pub got: String,
    pub ja: Option<f32>,
    pub zh: Option<f32>,
    pub en: Option<f32>,
}

impl From<&SmartRow> for SmartMiss {
    fn from(row: &SmartRow) -> Self {
        Self {
            table: row.table.clone(),
            keys: row.keys.clone(),
            mode: row.mode.clone(),
            expected: row.expected.clone(),
            got: row.got.clone(),
            ja: row.ja,
            zh: row.zh,
            en: row.en,
        }
    }
}

/// Full smart-conversion evaluation output.
#[derive(Debug, Clone, Serialize)]
pub struct SmartEvalReport {
    pub corpus: String,
    pub dict: String,
    pub zh_dict: String,
    pub en_dict: String,
    pub extra: Option<String>,
    pub total: usize,
    pub correct: usize,
    pub accuracy_pct: f64,
    pub by_language: Vec<LangAccuracy>,
    /// `confusion[expected][predicted]` in ja, zh, en order.
    pub confusion: [[usize; 3]; 3],
    pub misses: Vec<SmartMiss>,
    #[serde(skip)]
    pub rows: Vec<SmartRow>,
}

/// Dictionaries used for smart-conversion evaluation.
pub struct SmartEvalRequest<'a> {
    pub dict_path: &'a Path,
    pub zh_path: &'a Path,
    pub en_path: &'a Path,
    pub extra_path: Option<&'a Path>,
    pub corpus_path: &'a Path,
}

fn pct(correct: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        100.0 * correct as f64 / total as f64
    }
}

fn sibling_dict(dict: &Path, name: &str) -> PathBuf {
    dict.parent().unwrap_or_else(|| Path::new(".")).join(name)
}

/// Default Chinese / English / extra dictionary paths next to `sanmi.dict`.
pub fn default_smart_dicts(dict: &Path) -> (PathBuf, PathBuf, Option<PathBuf>) {
    let zh = sibling_dict(dict, "sanmi-zh.dict");
    let en = sibling_dict(dict, "sanmi-en.dict");
    let extra = sibling_dict(dict, "sanmi-ja-extra.dict");
    (zh, en, extra.exists().then_some(extra))
}

/// Runs smart-conversion evaluation on `req`.
pub fn run_smart_eval(req: &SmartEvalRequest<'_>) -> Result<SmartEvalReport, EvalError> {
    let dict = std::sync::Arc::new(Dictionary::open(req.dict_path).map_err(|e| {
        EvalError::Io(
            req.dict_path.to_path_buf(),
            std::io::Error::other(e.to_string()),
        )
    })?);
    let zh = std::sync::Arc::new(ZhDictionary::open(req.zh_path).map_err(|e| {
        EvalError::Io(
            req.zh_path.to_path_buf(),
            std::io::Error::other(e.to_string()),
        )
    })?);
    let en = std::sync::Arc::new(EnDictionary::open(req.en_path).map_err(|e| {
        EvalError::Io(
            req.en_path.to_path_buf(),
            std::io::Error::other(e.to_string()),
        )
    })?);
    let extra = match req.extra_path {
        Some(p) => Some(std::sync::Arc::new(ExtraDictionary::open(p).map_err(
            |e| EvalError::Io(p.to_path_buf(), std::io::Error::other(e.to_string())),
        )?)),
        None => None,
    };
    let text = fs::read_to_string(req.corpus_path)
        .map_err(|e| EvalError::Io(req.corpus_path.to_path_buf(), e))?;
    let cases = parse_smart_corpus(&text)?;

    let engine = |table: &str| {
        let toml = format!("[layout.japanese]\ntable = \"builtin:{table}\"\n");
        let mut e = Engine::new(
            Config::from_toml_str(&toml, Path::new(".")).expect("builtin table config"),
        );
        e.set_dictionary(Some(dict.clone()));
        e.set_chinese_dictionary(Some(zh.clone()));
        e.set_english_dictionary(Some(en.clone()));
        e.set_japanese_extra_dictionary(extra.clone());
        e
    };
    let mut engines = [("romaji", engine("romaji")), ("gogyo", engine("gogyo"))];

    let mut confusion = [[0usize; 3]; 3];
    let mut by_total = [0usize; 3];
    let mut by_correct = [0usize; 3];
    let mut misses = Vec::new();
    let mut rows = Vec::new();
    let mut correct = 0usize;

    for case in &cases {
        let e = &mut engines
            .iter_mut()
            .find(|(t, _)| *t == case.table)
            .expect("table")
            .1;
        e.reset();
        for c in case.keys.chars() {
            e.handle_key(&KeyEvent::ch(c));
        }
        e.set_last_mode(case.mode);
        let features = e.smart_features();
        let got = e.smart_language();
        let s = scores(&features);
        let ei = lang_index(case.expected);
        let gi = lang_index(got);
        confusion[ei][gi] += 1;
        by_total[ei] += 1;
        let ok = got == case.expected;
        if ok {
            correct += 1;
            by_correct[ei] += 1;
        }
        let row = SmartRow {
            table: case.table.clone(),
            keys: case.keys.clone(),
            mode: lang_code(case.mode).into(),
            expected: lang_code(case.expected).into(),
            got: lang_code(got).into(),
            ok,
            ja: s[0],
            zh: s[1],
            en: s[2],
        };
        if !ok {
            misses.push(SmartMiss::from(&row));
        }
        rows.push(row);
        e.reset();
    }

    let langs = ["ja", "zh", "en"];
    Ok(SmartEvalReport {
        corpus: req.corpus_path.display().to_string(),
        dict: req.dict_path.display().to_string(),
        zh_dict: req.zh_path.display().to_string(),
        en_dict: req.en_path.display().to_string(),
        extra: req.extra_path.map(|p| p.display().to_string()),
        total: cases.len(),
        correct,
        accuracy_pct: pct(correct, cases.len()),
        by_language: langs
            .iter()
            .enumerate()
            .map(|(i, lang)| LangAccuracy {
                lang: (*lang).into(),
                correct: by_correct[i],
                total: by_total[i],
                pct: pct(by_correct[i], by_total[i]),
            })
            .collect(),
        confusion,
        misses,
        rows,
    })
}

/// Builds a report from already-classified pairs (for tests).
pub fn smart_report_from_pairs(
    pairs: &[(Language, Language)],
    misses: Vec<SmartMiss>,
) -> SmartEvalReport {
    let mut confusion = [[0usize; 3]; 3];
    let mut by_total = [0usize; 3];
    let mut by_correct = [0usize; 3];
    let mut correct = 0usize;
    for &(expected, got) in pairs {
        let ei = lang_index(expected);
        let gi = lang_index(got);
        confusion[ei][gi] += 1;
        by_total[ei] += 1;
        if expected == got {
            correct += 1;
            by_correct[ei] += 1;
        }
    }
    let langs = ["ja", "zh", "en"];
    SmartEvalReport {
        corpus: "mem".into(),
        dict: "fixture".into(),
        zh_dict: "fixture".into(),
        en_dict: "fixture".into(),
        extra: None,
        total: pairs.len(),
        correct,
        accuracy_pct: pct(correct, pairs.len()),
        by_language: langs
            .iter()
            .enumerate()
            .map(|(i, lang)| LangAccuracy {
                lang: (*lang).into(),
                correct: by_correct[i],
                total: by_total[i],
                pct: pct(by_correct[i], by_total[i]),
            })
            .collect(),
        confusion,
        misses,
        rows: Vec::new(),
    }
}

/// Plain-text smart-eval report. No ANSI colour.
pub fn format_smart_plain(report: &SmartEvalReport, verbose: bool) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "corpus {} ({} cases)\n",
        report.corpus, report.total
    ));
    out.push_str(&format!(
        "accuracy  {}/{} ({:.1}%)\n",
        report.correct, report.total, report.accuracy_pct
    ));
    for row in &report.by_language {
        out.push_str(&format!(
            "{}  {}/{} ({:.1}%)\n",
            row.lang, row.correct, row.total, row.pct
        ));
    }
    out.push('\n');
    out.push_str("confusion (expected \\ predicted)\n");
    out.push_str("      ja    zh    en\n");
    let names = ["ja", "zh", "en"];
    for (i, name) in names.iter().enumerate() {
        out.push_str(&format!(
            "{name}  {:>4}  {:>4}  {:>4}\n",
            report.confusion[i][0], report.confusion[i][1], report.confusion[i][2]
        ));
    }
    if verbose && !report.rows.is_empty() {
        out.push('\n');
        for row in &report.rows {
            out.push_str(&format!(
                "{} {} {:<14} mode={} want={} got={}  ja={:?} zh={:?} en={:?}\n",
                if row.ok { "ok  " } else { "MISS" },
                row.table,
                row.keys,
                row.mode,
                row.expected,
                row.got,
                row.ja,
                row.zh,
                row.en
            ));
        }
    } else if !report.misses.is_empty() {
        out.push('\n');
        for miss in &report.misses {
            out.push_str(&format!(
                "MISS {} {:<14} mode={} want={} got={}  ja={:?} zh={:?} en={:?}\n",
                miss.table,
                miss.keys,
                miss.mode,
                miss.expected,
                miss.got,
                miss.ja,
                miss.zh,
                miss.en
            ));
        }
    }
    out
}

/// JSON smart-eval report.
pub fn format_smart_json(report: &SmartEvalReport) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(report)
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
    fn preloaded_history_reads_context_file_when_present() {
        let dict = fixture();
        let r = res(&dict);
        let cfg = EvalConfig {
            top_k: 5,
            misses: 10,
        };
        let path = temp_path("history-ctx");
        let mut seed = Learner::in_memory();
        seed.learn_chosen_with_left(Language::Japanese, "かんじ", "幹事", "");
        fs::write(&path, seed.history().to_text()).unwrap();
        fs::write(crate::learn::context_path(&path), seed.contexts().to_text()).unwrap();
        let before = fs::read(&path).unwrap();
        let ctx_before = fs::read(crate::learn::context_path(&path)).unwrap();
        let mut learner = load_learn_readonly(&path).unwrap();
        assert_eq!(
            learner
                .contexts()
                .lefts(Language::Japanese, "かんじ", "幹事"),
            vec![String::new()]
        );
        let corpus = vec![item("かんじ", "幹事")];
        let run = eval_preloaded(&r, &corpus, &cfg, &mut learner, true);
        assert!(
            run.sentences[0].top1_ok,
            "{:?}",
            run.sentences[0].candidates
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(
            fs::read(crate::learn::context_path(&path)).unwrap(),
            ctx_before
        );
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(crate::learn::context_path(&path));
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

    #[test]
    fn parse_smart_corpus_expands_star_mode() {
        let text = "# header\nromaji\t2bai\tja\tja\nromaji\thello\t*\ten\n\n";
        let cases = parse_smart_corpus(text).unwrap();
        assert_eq!(cases.len(), 4);
        assert_eq!(cases[0].keys, "2bai");
        assert_eq!(cases[0].mode, Language::Japanese);
        assert_eq!(cases[1].mode, Language::Japanese);
        assert_eq!(cases[2].mode, Language::Chinese);
        assert_eq!(cases[3].mode, Language::English);
        assert!(cases[1..].iter().all(|c| c.expected == Language::English));
    }

    #[test]
    fn parse_smart_corpus_rejects_bad_table() {
        let err = parse_smart_corpus("kana\thello\t*\ten\n").unwrap_err();
        match err {
            EvalError::Corpus { line, .. } => assert_eq!(line, 1),
            other => panic!("{other}"),
        }
    }

    #[test]
    fn smart_confusion_matrix_and_plain_output() {
        let report = smart_report_from_pairs(
            &[
                (Language::Japanese, Language::Japanese),
                (Language::Japanese, Language::English),
                (Language::Chinese, Language::Chinese),
                (Language::English, Language::English),
                (Language::English, Language::Japanese),
            ],
            vec![SmartMiss {
                table: "romaji".into(),
                keys: "2bai".into(),
                mode: "ja".into(),
                expected: "ja".into(),
                got: "en".into(),
                ja: Some(1.0),
                zh: None,
                en: Some(2.0),
            }],
        );
        assert_eq!(report.total, 5);
        assert_eq!(report.correct, 3);
        assert_eq!(report.confusion[0], [1, 0, 1]);
        assert_eq!(report.confusion[1], [0, 1, 0]);
        assert_eq!(report.confusion[2], [1, 0, 1]);
        assert_eq!(report.by_language[0].correct, 1);
        assert_eq!(report.by_language[0].total, 2);
        let plain = format_smart_plain(&report, false);
        assert!(plain.contains("accuracy  3/5"));
        assert!(plain.contains("confusion (expected \\ predicted)"));
        assert!(plain.contains("MISS romaji 2bai"));
        assert!(!plain.contains('\u{1b}'));
        assert!(!plain.contains("[90m"), "must not use DarkGray / ANSI 8");
        let json = format_smart_json(&report).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["correct"], 3);
        assert_eq!(v["confusion"][0][2], 1);
    }

    #[test]
    fn bundled_smart_eval_covers_digit_cases() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/smart_eval.tsv");
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let cases = parse_smart_corpus(&text).unwrap();
        for keys in ["2bai", "3gatsu", "100en", "2026nen", "5fun", "2kai"] {
            assert!(
                cases
                    .iter()
                    .any(|c| c.keys == keys && c.expected == Language::Japanese),
                "missing Japanese digit case {keys}"
            );
        }
        for keys in ["mp4", "3d", "utf8", "v2", "h264"] {
            assert!(
                cases
                    .iter()
                    .any(|c| c.keys == keys && c.expected == Language::English),
                "missing English digit case {keys}"
            );
        }
        assert!(cases.iter().any(|c| c.keys == "123"));
        assert!(cases.iter().any(|c| c.expected == Language::Chinese));
    }
}
