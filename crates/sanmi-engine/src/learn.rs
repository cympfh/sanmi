//! Learning: remembers which surface the user chose for a reading, per
//! language, and feeds it back into conversion.
//!
//! * [`History`] is the pure data: `(language, reading, surface) -> count and
//!   last-used time`, bounded to [`MAX_ENTRIES`] by dropping the least
//!   recently used, with a small text format.
//! * [`Contexts`] records the left-hand surface of each Japanese commit
//!   (`映画を` before `観る`). It lives in a file next to the history
//!   (`history.context`) so the history format itself never changes. Old
//!   history rows without a context are treated as unmatched.
//! * [`WordIndex`] is a read-only snapshot of one language's entries, sorted
//!   best first. The conversion lattices use it as extra dictionary entries
//!   (user-learned compounds) and the candidate lists use it to put learned
//!   surfaces first.
//! * [`Learner`] owns a history file (`%APPDATA%\sanmi\history`). The text
//!   service is loaded into many processes at once, so saving *merges*: under
//!   a lock file it re-reads the file, adds this process's new events, trims
//!   and replaces the file atomically. The lock is not held while the temp
//!   file is flushed to disk, so other processes are not stuck behind
//!   `sync_all`; we re-check the file before replacing it and retry if
//!   someone else saved first. Other processes pick the result up when the
//!   file's stamp changes ([`Learner::tick`]). Replacing the file retries
//!   on sharing violations (Windows: another handle, the indexer,
//!   antivirus). The context file is merged the same way, under the same
//!   lock.
//!
//! The process environment variable `SANMI_HISTORY` overrides the file, and
//! only in that process: unset is the default path; `none`, `-`, or empty
//! disables reading and writing; any other value is a path (tests, smoke).
//!
//! * Segmentation (文節 boundaries) is learned too, from Japanese phrases the
//!   user resized with Shift+←/→: see [`Segmentation`]. Those entries share
//!   the history file and its text format: the reading is a *pattern* (the
//!   committed phrases joined with `|`) and the surface is [`SEG_MARK`].
//!
//! Only Japanese and Chinese conversions are learned. English stays raw.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::layout::Language;

/// Most entries kept (least recently used are dropped first).
pub const MAX_ENTRIES: usize = 10_000;
/// Longest reading / surface learned, in characters.
const MAX_READING_CHARS: usize = 40;
const MAX_SURFACE_CHARS: usize = 64;
/// A count saturates here.
const MAX_COUNT: u32 = 1000;
/// First line of the history file.
const HEADER: &str = "sanmi-history\t1";
/// First line of the left-context file.
const CONTEXT_HEADER: &str = "sanmi-history-context\t1";
/// Most left-context rows kept (several per learned word).
const MAX_CONTEXT_ENTRIES: usize = MAX_ENTRIES * 4;
/// Longest left-context surface stored, in characters.
const MAX_CONTEXT_CHARS: usize = 64;
/// Save at most this often (the first unsaved event starts the clock).
const SAVE_DEBOUNCE: Duration = Duration::from_secs(3);
/// After a failed save to an unwritable location, wait this long before
/// the automatic retry in [`Learner::tick`]. [`Learner::flush`] always tries.
const SAVE_RETRY: Duration = Duration::from_secs(60);
/// After a lock wait timed out, try again this soon (the holder is mid-save).
const LOCK_RETRY: Duration = Duration::from_millis(200);
/// Check the file for changes by other processes at most this often.
const RELOAD_CHECK: Duration = Duration::from_secs(3);
/// A lock file older than this belongs to a crashed process.
const LOCK_STALE: Duration = Duration::from_secs(10);
/// How long to wait for the lock before giving up for now.
const LOCK_WAIT: Duration = Duration::from_millis(1500);
/// Retries for a sharing violation when replacing the history file.
const IO_RETRY: u32 = 12;
const IO_RETRY_START: Duration = Duration::from_millis(5);
const IO_RETRY_MAX: Duration = Duration::from_millis(80);
/// How well used a registered (user dictionary) word counts as.
const REGISTERED_COUNT: u32 = 8;
/// Recency half-life of the ranking score.
const HALF_LIFE_SECS: f64 = 14.0 * 86_400.0;

/// The surface that marks a history entry as a segmentation pattern (its
/// reading is the committed phrases joined by `|`), not a word.
pub const SEG_MARK: &str = "|";

/// The learned languages.
pub fn learns(lang: Language) -> bool {
    matches!(lang, Language::Japanese | Language::Chinese)
}

fn tag(lang: Language) -> Option<char> {
    match lang {
        Language::Japanese => Some('j'),
        Language::Chinese => Some('z'),
        // Only the English words picked from the completion list.
        Language::English => Some('e'),
    }
}

fn from_tag(c: &str) -> Option<Language> {
    match c {
        "j" => Some(Language::Japanese),
        "z" => Some(Language::Chinese),
        "e" => Some(Language::English),
        _ => None,
    }
}

/// Usage of one (reading, surface).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub count: u32,
    /// Unix seconds of the last use.
    pub last: u64,
}

/// Whether `s` is storable in the text format (no tabs or line breaks).
pub(crate) fn clean(s: &str, max_chars: usize) -> bool {
    !s.is_empty() && s.chars().count() <= max_chars && !s.chars().any(|c| c.is_control())
}

type Key = (Language, String, String);

/// The learned entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    map: HashMap<Key, Stat>,
}

impl History {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Every entry: language, reading, surface, usage.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (Language, &str, &str, Stat)> {
        self.map
            .iter()
            .map(|((l, r, s), st)| (*l, r.as_str(), s.as_str(), *st))
    }

    pub fn get(&self, lang: Language, reading: &str, surface: &str) -> Option<Stat> {
        self.map
            .get(&(lang, reading.to_string(), surface.to_string()))
            .copied()
    }

    /// Adds `count` uses ending at `now`. Returns false if the pair cannot
    /// be stored (empty, too long, control characters, English).
    pub fn add(
        &mut self,
        lang: Language,
        reading: &str,
        surface: &str,
        count: u32,
        now: u64,
    ) -> bool {
        if !learns(lang) {
            return false;
        }
        self.add_any(lang, reading, surface, count, now)
    }

    /// [`add`](Self::add) for any language: English is stored only for the
    /// words picked from the completion list (see
    /// [`Learner::learn_completion`]).
    pub(crate) fn add_any(
        &mut self,
        lang: Language,
        reading: &str,
        surface: &str,
        count: u32,
        now: u64,
    ) -> bool {
        if !clean(reading, MAX_READING_CHARS) || !clean(surface, MAX_SURFACE_CHARS) {
            return false;
        }
        let e = self
            .map
            .entry((lang, reading.to_string(), surface.to_string()))
            .or_insert(Stat { count: 0, last: 0 });
        e.count = e.count.saturating_add(count).min(MAX_COUNT);
        e.last = e.last.max(now);
        true
    }

    /// Records a deliberate choice of `surface` over what was offered first:
    /// it ends up used more than every other surface of the reading, so it
    /// leads next time however often the others were accepted before.
    /// Returns the count added (what to merge into other processes' files),
    /// or `None` if the pair cannot be stored.
    pub fn add_chosen(
        &mut self,
        lang: Language,
        reading: &str,
        surface: &str,
        now: u64,
    ) -> Option<u32> {
        let most_other = self
            .map
            .iter()
            .filter(|((l, r, s), _)| *l == lang && r == reading && s != surface && s != SEG_MARK)
            .map(|(_, st)| st.count)
            .max()
            .unwrap_or(0);
        let before = self.get(lang, reading, surface).map_or(0, |s| s.count);
        let add = (most_other + 1).saturating_sub(before).max(1);
        if !self.add(lang, reading, surface, add, now) {
            return None;
        }
        let after = self.get(lang, reading, surface).map_or(0, |s| s.count);
        Some(after.saturating_sub(before).max(1))
    }

    /// Removes one entry. Returns whether it was there.
    pub fn remove(&mut self, lang: Language, reading: &str, surface: &str) -> bool {
        self.map
            .remove(&(lang, reading.to_string(), surface.to_string()))
            .is_some()
    }

    /// Adds every entry of `other` (counts add up, the later time wins).
    pub fn merge(&mut self, other: &History) {
        for ((l, r, s), st) in &other.map {
            let e = self
                .map
                .entry((*l, r.clone(), s.clone()))
                .or_insert(Stat { count: 0, last: 0 });
            e.count = e.count.saturating_add(st.count).min(MAX_COUNT);
            e.last = e.last.max(st.last);
        }
    }

    /// Drops the least recently used entries beyond `max`.
    pub fn trim(&mut self, max: usize) {
        if self.map.len() <= max {
            return;
        }
        let mut keys: Vec<(u64, u32, char, &str, &str, &Key)> = self
            .map
            .iter()
            .map(|(k, v)| {
                (
                    v.last,
                    v.count,
                    tag(k.0).unwrap_or('?'),
                    k.1.as_str(),
                    k.2.as_str(),
                    k,
                )
            })
            .collect();
        // Oldest first; fewer uses first among equals; the key makes it
        // deterministic.
        keys.sort_unstable_by(|a, b| (a.0, a.1, a.2, a.3, a.4).cmp(&(b.0, b.1, b.2, b.3, b.4)));
        let drop: Vec<Key> = keys[..keys.len() - max]
            .iter()
            .map(|k| k.5.clone())
            .collect();
        for k in drop {
            self.map.remove(&k);
        }
    }

    /// The text format: a header, then `j|z TAB reading TAB surface TAB
    /// count TAB last` per line, oldest first.
    pub fn to_text(&self) -> String {
        let mut rows: Vec<(&Key, &Stat)> = self.map.iter().collect();
        rows.sort_by(|a, b| {
            let ka = (a.1.last, tag(a.0 .0), &a.0 .1, &a.0 .2);
            let kb = (b.1.last, tag(b.0 .0), &b.0 .1, &b.0 .2);
            ka.cmp(&kb)
        });
        let mut out = String::with_capacity(rows.len() * 40 + 32);
        out.push_str(HEADER);
        out.push('\n');
        for ((l, r, s), st) in rows {
            if let Some(t) = tag(*l) {
                out.push_str(&format!("{t}\t{r}\t{s}\t{}\t{}\n", st.count, st.last));
            }
        }
        out
    }

    /// Parses [`to_text`](Self::to_text). `None` if the header is wrong;
    /// malformed lines are skipped.
    pub fn from_text(text: &str) -> Option<History> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let mut h = History::default();
        for line in lines {
            let mut f = line.split('\t');
            let (Some(l), Some(r), Some(s), Some(c), Some(t), None) =
                (f.next(), f.next(), f.next(), f.next(), f.next(), f.next())
            else {
                continue;
            };
            let (Some(lang), Ok(count), Ok(last)) =
                (from_tag(l), c.parse::<u32>(), t.parse::<u64>())
            else {
                continue;
            };
            h.add_any(lang, r, s, count.max(1), last);
        }
        Some(h)
    }
}

type ContextKey = (Language, String, String, String);

/// Left-hand surfaces recorded with Japanese commits.
///
/// Keyed by `(language, reading, surface, left)`. `left` is empty at the
/// start of a sentence. The history file is unchanged; this is a separate
/// table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contexts {
    map: HashMap<ContextKey, Stat>,
}

impl Contexts {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Left-hand surfaces recorded for `(reading, surface)`, any order.
    pub fn lefts(&self, lang: Language, reading: &str, surface: &str) -> Vec<String> {
        self.map
            .iter()
            .filter(|((l, r, s, _), _)| *l == lang && r == reading && s == surface)
            .map(|((_, _, _, left), _)| left.clone())
            .collect()
    }

    /// Records one use of `left` before `(reading, surface)`. `left` may be
    /// empty (sentence start). Returns false if the row cannot be stored.
    pub fn add(
        &mut self,
        lang: Language,
        reading: &str,
        surface: &str,
        left: &str,
        count: u32,
        now: u64,
    ) -> bool {
        if lang != Language::Japanese {
            return false;
        }
        if !clean(reading, MAX_READING_CHARS) || !clean(surface, MAX_SURFACE_CHARS) {
            return false;
        }
        if surface == SEG_MARK {
            return false;
        }
        if !left.is_empty() && !clean(left, MAX_CONTEXT_CHARS) {
            return false;
        }
        let e = self
            .map
            .entry((
                lang,
                reading.to_string(),
                surface.to_string(),
                left.to_string(),
            ))
            .or_insert(Stat { count: 0, last: 0 });
        e.count = e.count.saturating_add(count).min(MAX_COUNT);
        e.last = e.last.max(now);
        true
    }

    /// Drops every context of `(reading, surface)`.
    pub fn remove_word(&mut self, lang: Language, reading: &str, surface: &str) {
        self.map
            .retain(|(l, r, s, _), _| !(*l == lang && r == reading && s == surface));
    }

    /// Adds every row of `other` (counts add up, the later time wins).
    pub fn merge(&mut self, other: &Contexts) {
        for (k, st) in &other.map {
            let e = self
                .map
                .entry(k.clone())
                .or_insert(Stat { count: 0, last: 0 });
            e.count = e.count.saturating_add(st.count).min(MAX_COUNT);
            e.last = e.last.max(st.last);
        }
    }

    /// Drops rows whose word is gone from `history`.
    pub fn retain_history(&mut self, history: &History) {
        self.map
            .retain(|(l, r, s, _), _| history.get(*l, r, s).is_some());
    }

    /// Drops the least recently used rows beyond `max`.
    pub fn trim(&mut self, max: usize) {
        if self.map.len() <= max {
            return;
        }
        let mut keys: Vec<(u64, u32, &str, &str, &str, &ContextKey)> = self
            .map
            .iter()
            .map(|(k, v)| (v.last, v.count, k.1.as_str(), k.2.as_str(), k.3.as_str(), k))
            .collect();
        keys.sort_unstable_by(|a, b| (a.0, a.1, a.2, a.3, a.4).cmp(&(b.0, b.1, b.2, b.3, b.4)));
        let drop: Vec<ContextKey> = keys[..keys.len() - max]
            .iter()
            .map(|k| k.5.clone())
            .collect();
        for k in drop {
            self.map.remove(&k);
        }
    }

    /// The text format: a header, then `j TAB reading TAB surface TAB left
    /// TAB count TAB last` per line. An empty `left` is the sentence start.
    pub fn to_text(&self) -> String {
        let mut rows: Vec<(&ContextKey, &Stat)> = self.map.iter().collect();
        rows.sort_by(|a, b| {
            let ka = (a.1.last, &a.0 .1, &a.0 .2, &a.0 .3);
            let kb = (b.1.last, &b.0 .1, &b.0 .2, &b.0 .3);
            ka.cmp(&kb)
        });
        let mut out = String::with_capacity(rows.len() * 48 + 32);
        out.push_str(CONTEXT_HEADER);
        out.push('\n');
        for ((l, r, s, left), st) in rows {
            if *l == Language::Japanese {
                out.push_str(&format!("j\t{r}\t{s}\t{left}\t{}\t{}\n", st.count, st.last));
            }
        }
        out
    }

    /// Parses [`to_text`](Self::to_text). `None` if the header is wrong;
    /// malformed lines are skipped.
    pub fn from_text(text: &str) -> Option<Contexts> {
        let mut lines = text.lines();
        if lines.next()? != CONTEXT_HEADER {
            return None;
        }
        let mut c = Contexts::default();
        for line in lines {
            let mut f = line.split('\t');
            let (Some(l), Some(r), Some(s), Some(left), Some(n), Some(t), None) = (
                f.next(),
                f.next(),
                f.next(),
                f.next(),
                f.next(),
                f.next(),
                f.next(),
            ) else {
                continue;
            };
            let (Some(lang), Ok(count), Ok(last)) =
                (from_tag(l), n.parse::<u32>(), t.parse::<u64>())
            else {
                continue;
            };
            c.add(lang, r, s, left, count.max(1), last);
        }
        Some(c)
    }
}

/// One learned surface of a reading, with its ranking score.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub surface: String,
    pub count: u32,
    pub score: f64,
    /// Left-hand surfaces this word was committed after. Empty means no
    /// recorded context (an old history row, or a registration).
    pub contexts: Vec<String>,
    /// User-dictionary words keep the full learning bonus in every context.
    pub registered: bool,
}

/// A language's learned entries by reading, best first. Read-only; cheap to
/// share between conversions.
#[derive(Debug, Clone, Default)]
pub struct WordIndex {
    map: BTreeMap<String, Vec<Word>>,
}

impl WordIndex {
    fn build(h: &History, lang: Language, now: u64) -> WordIndex {
        Self::build_with(h, None, lang, now)
    }

    fn build_with(h: &History, ctx: Option<&Contexts>, lang: Language, now: u64) -> WordIndex {
        let mut map: BTreeMap<String, Vec<Word>> = BTreeMap::new();
        for ((l, r, s), st) in &h.map {
            if *l != lang || s == SEG_MARK {
                continue;
            }
            let age = now.saturating_sub(st.last) as f64;
            // Frequency (log) plus a recency term that outweighs one use
            // for the first weeks, so the most recent choice wins ties.
            let score = (1.0 + st.count as f64).ln() + 2.0 * (-age / HALF_LIFE_SECS).exp2();
            let contexts = ctx.map(|c| c.lefts(lang, r, s)).unwrap_or_default();
            map.entry(r.clone()).or_default().push(Word {
                surface: s.clone(),
                count: st.count,
                score,
                contexts,
                registered: false,
            });
        }
        for v in map.values_mut() {
            v.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.surface.cmp(&b.surface))
            });
        }
        WordIndex { map }
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The learned surfaces of exactly `reading`, best first.
    pub fn get(&self, reading: &str) -> &[Word] {
        self.map.get(reading).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The readings that start with `prefix`, with their words (best first).
    pub fn with_prefix<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a [Word])> {
        self.map
            .range(prefix.to_string()..)
            .take_while(move |(k, _)| k.starts_with(prefix))
            .map(|(k, v)| (k.as_str(), v.as_slice()))
    }

    /// Whether some reading starts with `prefix`.
    pub fn has_prefix(&self, prefix: &str) -> bool {
        self.map
            .range(prefix.to_string()..)
            .next()
            .is_some_and(|(k, _)| k.starts_with(prefix))
    }

    /// Makes `surface` the first word of `reading` (a registered word).
    fn put_first(&mut self, reading: &str, surface: &str) {
        let v = self.map.entry(reading.to_string()).or_default();
        v.retain(|w| w.surface != surface);
        v.insert(
            0,
            Word {
                surface: surface.to_string(),
                count: REGISTERED_COUNT,
                score: f64::MAX,
                contexts: Vec::new(),
                registered: true,
            },
        );
    }

    /// Puts the learned surfaces of `reading` first in `candidates`, best
    /// first (adding the ones that are missing).
    pub fn promote(&self, reading: &str, candidates: &mut Vec<String>) {
        let words = self.get(reading);
        if words.is_empty() {
            return;
        }
        let mut front: Vec<String> = words.iter().map(|w| w.surface.clone()).collect();
        // Every registered word stays; at most five learned ones.
        let registered = words.iter().filter(|w| w.score == f64::MAX).count();
        front.truncate(5.max(registered));
        candidates.retain(|c| !front.contains(c));
        front.append(candidates);
        *candidates = front;
    }
}

/// Both languages' snapshots (plus the English words of the user
/// dictionary, which only affect Ctrl+E).
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub japanese: WordIndex,
    pub chinese: WordIndex,
    /// The Japanese phrase boundaries the user taught.
    pub segmentation: crate::seg::Segmentation,
    /// English user-dictionary words by lowercase reading.
    pub english: WordIndex,
    /// Lowercase spellings that are registered English words (never
    /// offered a spelling correction).
    pub english_words: std::collections::BTreeSet<String>,
    /// English words picked from the completion list, by lowercase word.
    pub completion: WordIndex,
}

impl Snapshot {
    pub fn get(&self, lang: Language) -> Option<&WordIndex> {
        match lang {
            Language::Japanese => Some(&self.japanese),
            Language::Chinese => Some(&self.chinese),
            Language::English => None,
        }
    }

    /// This snapshot with the user dictionary's words on top: each is
    /// the first surface of its reading (newest registration first) and
    /// counts as well used, so the lattices also prefer it inside longer
    /// input.
    pub fn with_registered(&self, entries: &crate::userdict::Entries) -> Snapshot {
        let mut s = self.clone();
        for e in entries.iter() {
            match e.lang {
                Language::Japanese => s.japanese.put_first(&e.reading, &e.word),
                Language::Chinese => s.chinese.put_first(&e.reading, &e.word),
                Language::English => {
                    s.english.put_first(&e.reading.to_lowercase(), &e.word);
                    s.english_words.insert(e.word.to_lowercase());
                }
            }
        }
        s
    }
}

pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `(modified, length)` of the history file.
pub(crate) type FileStamp = Option<(Option<SystemTime>, u64)>;

pub(crate) fn file_stamp(path: &Path) -> FileStamp {
    fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| (m.modified().ok(), m.len()))
}

/// The history file name inside the settings directory.
pub fn history_path(config_dir: &Path) -> PathBuf {
    config_dir.join("history")
}

/// Left-context file next to a history file (`history` → `history.context`).
pub fn context_path(history: &Path) -> PathBuf {
    let mut p = history.as_os_str().to_os_string();
    p.push(".context");
    PathBuf::from(p)
}

/// Where this process should keep the learning history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryLocation {
    /// `%APPDATA%\sanmi\history` (or the settings directory next to the DLL).
    Default,
    /// Do not read or write a file (in-memory only, or no learner).
    Disabled,
    /// A specific file.
    Path(PathBuf),
}

/// Interprets the `SANMI_HISTORY` environment variable (see the module docs).
pub fn history_location_from_env() -> HistoryLocation {
    history_location(std::env::var("SANMI_HISTORY").ok().as_deref())
}

/// Same rules as [`history_location_from_env`], for a value already read.
pub fn history_location(var: Option<&str>) -> HistoryLocation {
    match var {
        None => HistoryLocation::Default,
        Some(v) if v.is_empty() || v.eq_ignore_ascii_case("none") || v == "-" => {
            HistoryLocation::Disabled
        }
        Some(p) => HistoryLocation::Path(PathBuf::from(p)),
    }
}

fn is_transient_io(err: &std::io::Error) -> bool {
    match err.raw_os_error() {
        // Win32: ACCESS_DENIED, SHARING_VIOLATION, LOCK_VIOLATION, USER_MAPPED_FILE.
        Some(5 | 32 | 33 | 1224) => true,
        // errno: EINTR, EAGAIN/EWOULDBLOCK, EBUSY, ETXTBSY.
        Some(4 | 11 | 16 | 26) => true,
        _ => matches!(
            err.kind(),
            std::io::ErrorKind::PermissionDenied
                | std::io::ErrorKind::Interrupted
                | std::io::ErrorKind::WouldBlock
                | std::io::ErrorKind::TimedOut
        ),
    }
}

/// Runs `f` again after a short backoff when the error looks like a
/// sharing violation or a similar brief lock (Windows especially).
pub(crate) fn retry_io<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut delay = IO_RETRY_START;
    let mut last = None;
    for _ in 0..IO_RETRY {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) if is_transient_io(&e) => {
                last = Some(e);
                std::thread::sleep(delay);
                delay = (delay * 2).min(IO_RETRY_MAX);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("retry loop"))
}

/// A lock file next to the history file, removed on drop.
pub(crate) struct FileLock {
    path: PathBuf,
}

impl FileLock {
    pub(crate) fn acquire(path: &Path) -> Option<FileLock> {
        let start = Instant::now();
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(_) => {
                    return Some(FileLock {
                        path: path.to_path_buf(),
                    })
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > LOCK_STALE);
                    if stale {
                        let _ = fs::remove_file(path);
                        continue;
                    }
                    if start.elapsed() > LOCK_WAIT {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                // Windows: creating a lock file that another holder is just
                // deleting fails with ACCESS_DENIED (delete pending).
                // Retry those like a held lock.
                Err(e) if is_transient_io(&e) && start.elapsed() <= LOCK_WAIT => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return None,
            }
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// What reading the file found.
enum Read {
    Missing,
    Ok(History),
    Corrupt,
}

fn read_file(path: &Path) -> Read {
    match retry_io(|| fs::read(path)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Read::Missing,
        Err(_) => Read::Missing,
        Ok(bytes) => match String::from_utf8(bytes)
            .ok()
            .and_then(|t| History::from_text(&t))
        {
            Some(h) => Read::Ok(h),
            None => Read::Corrupt,
        },
    }
}

enum ReadContexts {
    Missing,
    Ok(Contexts),
    Corrupt,
}

fn read_context_file(path: &Path) -> ReadContexts {
    match retry_io(|| fs::read(path)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ReadContexts::Missing,
        Err(_) => ReadContexts::Missing,
        Ok(bytes) => match String::from_utf8(bytes)
            .ok()
            .and_then(|t| Contexts::from_text(&t))
        {
            Some(c) => ReadContexts::Ok(c),
            None => ReadContexts::Corrupt,
        },
    }
}

fn load_contexts_for_update(path: &Path) -> Contexts {
    match read_context_file(path) {
        ReadContexts::Ok(c) => c,
        ReadContexts::Missing => Contexts::default(),
        ReadContexts::Corrupt => {
            backup_corrupt(path);
            Contexts::default()
        }
    }
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    static TMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = {
        let mut t = path.as_os_str().to_os_string();
        t.push(format!(".tmp{}-{}", std::process::id(), n));
        PathBuf::from(t)
    };
    let written = retry_io(|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(())
    });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return written;
    }
    if retry_io(|| fs::rename(&tmp, path)).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(std::io::Error::other("rename"));
    }
    Ok(())
}

/// Merges `pending` into the context file and drops rows whose word is
/// gone from `history`. Uses the history lock file so a history save and a
/// context save do not interleave.
fn update_context_file(
    history_path: &Path,
    history: &History,
    pending: &Contexts,
    forgotten: &[Key],
) -> Result<Contexts, UpdateError> {
    let path = context_path(history_path);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let lock_path = history_path.with_extension("lock");
    let Some(_lock) = FileLock::acquire(&lock_path) else {
        return Err(UpdateError::Busy);
    };
    let mut c = load_contexts_for_update(&path);
    for (l, r, s) in forgotten {
        c.remove_word(*l, r, s);
    }
    c.merge(pending);
    c.retain_history(history);
    c.trim(MAX_CONTEXT_ENTRIES);
    if c.is_empty() {
        let _ = fs::remove_file(&path);
        return Ok(c);
    }
    write_atomic(&path, &c.to_text()).map_err(|_| UpdateError::Io)?;
    Ok(c)
}

/// Keeps a corrupt file as `history.bad-<time>` (the newest three).
pub(crate) fn backup_corrupt(path: &Path) {
    let Some(dir) = path.parent() else { return };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let _ = fs::rename(path, dir.join(format!("{name}.bad-{}", now_secs())));
    let prefix = format!("{name}.bad-");
    if let Ok(rd) = fs::read_dir(dir) {
        let mut bad: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
            })
            .collect();
        bad.sort();
        while bad.len() > 3 {
            let _ = fs::remove_file(bad.remove(0));
        }
    }
}

/// Why writing the history file did not complete.
enum UpdateError {
    /// The lock file was held until [`LOCK_WAIT`] ran out.
    Busy,
    Io,
}

enum UpdateOnce {
    Written(History),
    /// Another process saved after we read and before we replaced.
    Conflict,
    Fail(UpdateError),
}

fn load_for_update(path: &Path) -> History {
    match read_file(path) {
        Read::Ok(h) => h,
        Read::Missing => History::default(),
        Read::Corrupt => {
            backup_corrupt(path);
            History::default()
        }
    }
}

/// Reads the file, applies `f` to it and writes it back atomically.
///
/// The lock is held only to read a consistent snapshot and later to
/// replace the file. `write` + `sync_all` of the temp file happens
/// without the lock so other processes are not queued behind a disk
/// flush (Windows CI was losing that wait in 1.5s). If someone else
/// saved in the gap, we throw the temp file away and try again.
fn update_file(path: &Path, mut f: impl FnMut(&mut History)) -> Result<History, UpdateError> {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    for _ in 0..8 {
        match update_file_once(path, &mut f) {
            UpdateOnce::Written(h) => return Ok(h),
            UpdateOnce::Conflict => continue,
            UpdateOnce::Fail(e) => return Err(e),
        }
    }
    Err(UpdateError::Busy)
}

fn update_file_once(path: &Path, f: &mut impl FnMut(&mut History)) -> UpdateOnce {
    let lock_path = path.with_extension("lock");
    let (base, h) = {
        let Some(_lock) = FileLock::acquire(&lock_path) else {
            return UpdateOnce::Fail(UpdateError::Busy);
        };
        let base = load_for_update(path);
        let mut h = base.clone();
        f(&mut h);
        h.trim(MAX_ENTRIES);
        (base, h)
    };
    // Include a unique suffix: several threads in one process would otherwise
    // share the same tmp name (the lock usually prevents that; uniqueness is
    // cheap insurance).
    static TMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp{}-{}", std::process::id(), n));
    let text = h.to_text();
    let written = retry_io(|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(())
    });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return UpdateOnce::Fail(UpdateError::Io);
    }

    let Some(_lock) = FileLock::acquire(&lock_path) else {
        let _ = fs::remove_file(&tmp);
        return UpdateOnce::Fail(UpdateError::Busy);
    };
    let now = match read_file(path) {
        Read::Ok(h) => h,
        Read::Missing => History::default(),
        Read::Corrupt => {
            backup_corrupt(path);
            let _ = fs::remove_file(&tmp);
            return UpdateOnce::Conflict;
        }
    };
    if now != base {
        let _ = fs::remove_file(&tmp);
        return UpdateOnce::Conflict;
    }
    // Replacing an existing file fails on Windows if another process (or
    // this process's `fs::read` in open/reload) still has it open, or if
    // the indexer / AV has a brief lock. Retry those.
    if retry_io(|| fs::rename(&tmp, path)).is_err() {
        let _ = fs::remove_file(&tmp);
        return UpdateOnce::Fail(UpdateError::Io);
    }
    UpdateOnce::Written(h)
}

/// Empties the history file (the settings screen's "clear" button).
/// Also removes the left-context file next to it.
pub fn clear_file(path: &Path) -> bool {
    let ok = update_file(path, |h| *h = History::default()).is_ok();
    let ctx = context_path(path);
    let _ = fs::remove_file(&ctx);
    ok
}

/// A learning history bound to a file. One per process; share it as
/// [`SharedLearner`].
#[derive(Debug)]
pub struct Learner {
    path: Option<PathBuf>,
    /// The file's content merged with `pending`.
    merged: History,
    /// Events not saved yet (counts are the new uses only).
    pending: History,
    /// Entries forgotten here that the file may still hold: removed from it
    /// on every save until one succeeds.
    forgotten: Vec<Key>,
    stamp: FileStamp,
    /// Left contexts merged with `pending_ctx`.
    merged_ctx: Contexts,
    /// Context rows not saved yet.
    pending_ctx: Contexts,
    ctx_stamp: FileStamp,
    snapshot: Option<Arc<Snapshot>>,
    dirty_since: Option<Instant>,
    retry_after: Option<Instant>,
    last_check: Instant,
    clock: fn() -> u64,
}

/// The learner as the engines of a process share it.
pub type SharedLearner = Arc<Mutex<Learner>>;

impl Learner {
    /// An in-memory learner that never touches a file.
    pub fn in_memory() -> Learner {
        Learner {
            path: None,
            merged: History::default(),
            pending: History::default(),
            forgotten: Vec::new(),
            stamp: None,
            merged_ctx: Contexts::default(),
            pending_ctx: Contexts::default(),
            ctx_stamp: None,
            snapshot: None,
            dirty_since: None,
            retry_after: None,
            last_check: Instant::now(),
            clock: now_secs,
        }
    }

    /// An in-memory learner holding `history`. Never reads or writes a file.
    pub fn from_history(history: History) -> Learner {
        Self::from_history_and_contexts(history, Contexts::default())
    }

    /// An in-memory learner holding `history` and left contexts. Never
    /// reads or writes a file.
    pub fn from_history_and_contexts(history: History, contexts: Contexts) -> Learner {
        let mut l = Learner::in_memory();
        l.merged = history;
        l.merged_ctx = contexts;
        l
    }

    /// Opens (and reads) the history file. A missing file is empty; a
    /// corrupt one is ignored (and set aside on the next save).
    pub fn open(path: &Path) -> Learner {
        let mut l = Learner::in_memory();
        l.path = Some(path.to_path_buf());
        l.reload();
        l
    }

    pub fn shared(self) -> SharedLearner {
        Arc::new(Mutex::new(self))
    }

    /// Replaces the clock (tests).
    pub fn with_clock(mut self, clock: fn() -> u64) -> Learner {
        self.clock = clock;
        self.snapshot = None;
        self
    }

    pub fn len(&self) -> usize {
        self.merged.len()
    }

    pub fn is_empty(&self) -> bool {
        self.merged.is_empty()
    }

    pub fn history(&self) -> &History {
        &self.merged
    }

    pub fn contexts(&self) -> &Contexts {
        &self.merged_ctx
    }

    pub fn has_unsaved(&self) -> bool {
        !self.pending.is_empty() || !self.forgotten.is_empty() || !self.pending_ctx.is_empty()
    }

    /// Records one use of `surface` for `reading`.
    pub fn learn(&mut self, lang: Language, reading: &str, surface: &str) -> bool {
        let now = (self.clock)();
        self.learn_at(lang, reading, surface, now)
    }

    pub fn learn_at(&mut self, lang: Language, reading: &str, surface: &str, now: u64) -> bool {
        if !self.merged.add(lang, reading, surface, 1, now) {
            return false;
        }
        self.recorded(lang, reading, surface, 1, now);
        true
    }

    /// [`learn`](Self::learn) and the left-hand surface of the committed
    /// phrase (`""` at the start of a sentence). Japanese only records the
    /// context; other languages ignore `left`.
    pub fn learn_with_left(
        &mut self,
        lang: Language,
        reading: &str,
        surface: &str,
        left: &str,
    ) -> bool {
        let now = (self.clock)();
        if !self.learn_at(lang, reading, surface, now) {
            return false;
        }
        self.record_left(lang, reading, surface, left, 1, now);
        true
    }

    /// Records that `word` (as the word list spells it) was picked from the
    /// English completion list: it is listed first next time.
    pub fn learn_completion(&mut self, word: &str) -> bool {
        let now = (self.clock)();
        let reading = word.to_lowercase();
        if !self
            .merged
            .add_any(Language::English, &reading, word, 1, now)
        {
            return false;
        }
        self.recorded(Language::English, &reading, word, 1, now);
        true
    }

    /// Records that the user deliberately picked `surface` over the first
    /// candidate (see [`History::add_chosen`]).
    pub fn learn_chosen(&mut self, lang: Language, reading: &str, surface: &str) -> bool {
        let now = (self.clock)();
        let Some(added) = self.merged.add_chosen(lang, reading, surface, now) else {
            return false;
        };
        self.recorded(lang, reading, surface, added, now);
        true
    }

    /// [`learn_chosen`](Self::learn_chosen) with the left-hand surface.
    pub fn learn_chosen_with_left(
        &mut self,
        lang: Language,
        reading: &str,
        surface: &str,
        left: &str,
    ) -> bool {
        let now = (self.clock)();
        let Some(added) = self.merged.add_chosen(lang, reading, surface, now) else {
            return false;
        };
        self.recorded(lang, reading, surface, added, now);
        self.record_left(lang, reading, surface, left, added, now);
        true
    }

    /// Forgets what was learned for `surface` as the conversion of `reading`
    /// (the entry only: dictionary words are never touched), in memory and,
    /// right away, in the history file. Returns whether there was such an
    /// entry here.
    pub fn forget(&mut self, lang: Language, reading: &str, surface: &str) -> bool {
        if surface == SEG_MARK {
            return false;
        }
        let was = self.merged.remove(lang, reading, surface);
        let was = self.pending.remove(lang, reading, surface) || was;
        self.merged_ctx.remove_word(lang, reading, surface);
        self.pending_ctx.remove_word(lang, reading, surface);
        if self.path.is_some() {
            self.forgotten
                .push((lang, reading.to_string(), surface.to_string()));
        }
        self.snapshot = None;
        self.dirty_since.get_or_insert_with(Instant::now);
        self.save();
        was
    }

    /// Records a segmentation pattern (phrase readings joined by `|`, see
    /// [`crate::seg`]) as just learned. Japanese only.
    pub fn learn_segmentation(&mut self, pattern: &str) -> bool {
        self.learn(Language::Japanese, pattern, SEG_MARK)
    }

    fn recorded(&mut self, lang: Language, reading: &str, surface: &str, count: u32, now: u64) {
        self.pending.add_any(lang, reading, surface, count, now);
        // The unsaved part never needs to outgrow the file.
        self.pending.trim(MAX_ENTRIES);
        self.merged.trim(MAX_ENTRIES);
        self.merged_ctx.retain_history(&self.merged);
        self.snapshot = None;
        self.dirty_since.get_or_insert_with(Instant::now);
    }

    fn record_left(
        &mut self,
        lang: Language,
        reading: &str,
        surface: &str,
        left: &str,
        count: u32,
        now: u64,
    ) {
        if !self
            .merged_ctx
            .add(lang, reading, surface, left, count, now)
        {
            return;
        }
        self.pending_ctx
            .add(lang, reading, surface, left, count, now);
        self.pending_ctx.trim(MAX_CONTEXT_ENTRIES);
        self.merged_ctx.trim(MAX_CONTEXT_ENTRIES);
        self.snapshot = None;
        self.dirty_since.get_or_insert_with(Instant::now);
    }

    /// The current entries for conversion. Rebuilt after any change.
    pub fn snapshot(&mut self) -> Arc<Snapshot> {
        if let Some(s) = &self.snapshot {
            return s.clone();
        }
        let now = (self.clock)();
        let s = Arc::new(Snapshot {
            japanese: WordIndex::build_with(
                &self.merged,
                Some(&self.merged_ctx),
                Language::Japanese,
                now,
            ),
            chinese: WordIndex::build(&self.merged, Language::Chinese, now),
            segmentation: crate::seg::Segmentation::build(&self.merged, Language::Japanese),
            completion: WordIndex::build(&self.merged, Language::English, now),
            ..Snapshot::default()
        });
        self.snapshot = Some(s.clone());
        s
    }

    /// Re-reads the file and applies the unsaved events on top.
    fn reload(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        self.stamp = file_stamp(&path);
        let ctx_path = context_path(&path);
        self.ctx_stamp = file_stamp(&ctx_path);
        let mut h = match read_file(&path) {
            Read::Ok(h) => h,
            Read::Missing | Read::Corrupt => History::default(),
        };
        for (l, r, s) in &self.forgotten {
            h.remove(*l, r, s);
        }
        h.merge(&self.pending);
        h.trim(MAX_ENTRIES);
        let mut ctx = match read_context_file(&ctx_path) {
            ReadContexts::Ok(c) => c,
            ReadContexts::Missing | ReadContexts::Corrupt => Contexts::default(),
        };
        for (l, r, s) in &self.forgotten {
            ctx.remove_word(*l, r, s);
        }
        ctx.merge(&self.pending_ctx);
        ctx.retain_history(&h);
        ctx.trim(MAX_CONTEXT_ENTRIES);
        self.merged = h;
        self.merged_ctx = ctx;
        self.snapshot = None;
    }

    /// Saves the unsaved events now, merging with whatever the other
    /// processes saved. Returns whether everything is saved.
    pub fn save(&mut self) -> bool {
        let Some(path) = self.path.clone() else {
            return !self.has_unsaved();
        };
        if !self.has_unsaved() {
            return true;
        }
        let pending = self.pending.clone();
        let pending_ctx = self.pending_ctx.clone();
        let forgotten = self.forgotten.clone();
        let saved = update_file(&path, |h| {
            for (l, r, s) in &forgotten {
                h.remove(*l, r, s);
            }
            h.merge(&pending)
        });
        match saved {
            Ok(h) => match update_context_file(&path, &h, &pending_ctx, &forgotten) {
                Ok(ctx) => {
                    self.stamp = file_stamp(&path);
                    self.ctx_stamp = file_stamp(&context_path(&path));
                    self.merged = h;
                    self.merged_ctx = ctx;
                    self.pending = History::default();
                    self.pending_ctx = Contexts::default();
                    self.forgotten.clear();
                    self.snapshot = None;
                    self.dirty_since = None;
                    self.retry_after = None;
                    true
                }
                Err(UpdateError::Busy) => {
                    self.stamp = file_stamp(&path);
                    self.merged = h;
                    self.pending = History::default();
                    self.retry_after = Some(Instant::now() + LOCK_RETRY);
                    false
                }
                Err(UpdateError::Io) => {
                    self.stamp = file_stamp(&path);
                    self.merged = h;
                    self.pending = History::default();
                    self.retry_after = Some(Instant::now() + SAVE_RETRY);
                    false
                }
            },
            Err(UpdateError::Busy) => {
                // The holder is mid-save; try again soon. Do not use the
                // minute-long backoff meant for a read-only profile, or a
                // following flush (focus change, shutdown) would skip.
                self.retry_after = Some(Instant::now() + LOCK_RETRY);
                false
            }
            Err(UpdateError::Io) => {
                self.retry_after = Some(Instant::now() + SAVE_RETRY);
                false
            }
        }
    }

    /// Housekeeping, cheap enough to call on every key: saves after the
    /// debounce, and reloads when another process changed the file. Returns
    /// whether the entries changed.
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();
        if let Some(t) = self.dirty_since {
            let due =
                now.duration_since(t) >= SAVE_DEBOUNCE && self.retry_after.is_none_or(|r| now >= r);
            if due {
                self.save();
            }
        }
        if self.path.is_some() && now.duration_since(self.last_check) >= RELOAD_CHECK {
            self.last_check = now;
            let stamp = self.path.as_deref().and_then(file_stamp);
            let ctx_stamp = self
                .path
                .as_deref()
                .map(context_path)
                .as_deref()
                .and_then(file_stamp);
            if stamp != self.stamp || ctx_stamp != self.ctx_stamp {
                self.reload();
                return true;
            }
        }
        false
    }

    /// Saves now regardless of the debounce and of a previous failed
    /// attempt's backoff (focus change, shutdown).
    pub fn flush(&mut self) {
        self.save();
    }

    /// Forgets everything, in memory and in the file.
    pub fn clear(&mut self) -> bool {
        self.pending = History::default();
        self.pending_ctx = Contexts::default();
        self.forgotten.clear();
        self.merged = History::default();
        self.merged_ctx = Contexts::default();
        self.snapshot = None;
        self.dirty_since = None;
        match self.path.clone() {
            Some(p) => {
                let ok = clear_file(&p);
                self.stamp = file_stamp(&p);
                ok
            }
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_dir(name: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sanmi-learn-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const J: Language = Language::Japanese;
    const Z: Language = Language::Chinese;

    #[test]
    fn learned_surface_ranks_first_and_recent_wins() {
        let mut l = Learner::in_memory().with_clock(|| 2_500);
        l.learn_at(J, "かんじ", "幹事", 1_000);
        l.learn_at(J, "かんじ", "感じ", 2_000);
        let s = l.snapshot();
        let mut c = vec!["漢字".to_string(), "感じ".into(), "幹事".into()];
        s.japanese.promote("かんじ", &mut c);
        // Equal counts: the more recent choice leads.
        assert_eq!(c, ["感じ", "幹事", "漢字"]);
        // More uses beat recency.
        l.learn_at(J, "かんじ", "幹事", 2_100);
        l.learn_at(J, "かんじ", "幹事", 2_200);
        let mut c = vec!["漢字".to_string()];
        l.snapshot().japanese.promote("かんじ", &mut c);
        assert_eq!(c[0], "幹事");
        assert_eq!(c.last().unwrap(), "漢字");
        // Other readings and languages are untouched.
        let mut c = vec!["x".to_string()];
        l.snapshot().chinese.promote("かんじ", &mut c);
        assert_eq!(c, ["x"]);
    }

    #[test]
    fn a_deliberate_pick_beats_any_number_of_accepted_defaults() {
        let mut l = Learner::in_memory().with_clock(|| 5_000);
        for t in 0..6 {
            l.learn_at(J, "しかん", "士官", 1_000 + t);
        }
        assert!(l.learn_chosen(J, "しかん", "史観"));
        let mut c = vec!["士官".to_string(), "史観".into()];
        l.snapshot().japanese.promote("しかん", &mut c);
        assert_eq!(c[0], "史観");
        // Choosing the old one back flips it again, and it persists as such.
        assert!(l.learn_chosen(J, "しかん", "士官"));
        let mut c = vec!["史観".to_string(), "士官".into()];
        l.snapshot().japanese.promote("しかん", &mut c);
        assert_eq!(c[0], "士官");
        // A lone pick is just a count of one.
        assert!(l.learn_chosen(J, "あ", "亜"));
        assert_eq!(l.history().get(J, "あ", "亜").unwrap().count, 1);
    }

    #[test]
    fn deliberate_pick_merges_across_processes() {
        let dir = temp_dir("chosen");
        let path = history_path(&dir);
        let mut a = Learner::open(&path);
        let mut b = Learner::open(&path);
        for t in 0..4 {
            a.learn_at(J, "r", "x", 10 + t);
        }
        assert!(a.save());
        b.learn_at(J, "r", "y", 20);
        assert!(b.learn_chosen(J, "r", "y"));
        assert!(b.save());
        let c = Learner::open(&path);
        // b never saw a's four uses of x when it picked y, but the merge
        // keeps both and the later pick still leads by recency.
        assert!(c.history().get(J, "r", "x").unwrap().count >= 4);
        assert!(c.history().get(J, "r", "y").is_some());
    }

    #[test]
    fn rejects_unstorable_entries() {
        let mut l = Learner::in_memory();
        assert!(!l.learn_at(Language::English, "abc", "abc", 1));
        assert!(!l.learn_at(J, "", "x", 1));
        assert!(!l.learn_at(J, "あ", "a\tb", 1));
        assert!(!l.learn_at(J, "あ", "a\nb", 1));
        assert!(!l.learn_at(J, &"あ".repeat(100), "x", 1));
        assert!(l.is_empty());
    }

    #[test]
    fn text_round_trip() {
        let mut h = History::default();
        h.add(J, "かんじ", "漢字", 3, 100);
        h.add(Z, "beijing", "北京", 1, 200);
        let back = History::from_text(&h.to_text()).unwrap();
        assert_eq!(back, h);
        assert_eq!(back.get(J, "かんじ", "漢字").unwrap().count, 3);
        assert!(History::from_text("garbage\n").is_none());
        // Malformed lines are skipped, good ones kept.
        let t = format!("{HEADER}\nj\tあ\tx\t1\t5\nbad line\nz\ta\tb\tNaN\t1\n");
        assert_eq!(History::from_text(&t).unwrap().len(), 1);
    }

    #[test]
    fn bounded_by_least_recently_used() {
        let mut h = History::default();
        for i in 0..50u64 {
            h.add(J, &format!("r{i}"), "s", 1, i);
        }
        h.trim(10);
        assert_eq!(h.len(), 10);
        assert!(h.get(J, "r49", "s").is_some());
        assert!(h.get(J, "r40", "s").is_some());
        assert!(h.get(J, "r39", "s").is_none());
        assert!(h.get(J, "r0", "s").is_none());
    }

    #[test]
    fn persists_across_instances() {
        let dir = temp_dir("persist");
        let path = history_path(&dir);
        let mut a = Learner::open(&path);
        assert!(a.is_empty());
        a.learn_at(J, "かんじ", "幹事", 100);
        a.learn_at(Z, "beijing", "北京", 100);
        assert!(a.has_unsaved());
        assert!(a.save());
        assert!(!a.has_unsaved());
        let b = Learner::open(&path);
        assert_eq!(b.len(), 2);
        assert_eq!(b.history().get(J, "かんじ", "幹事").unwrap().count, 1);
        assert!(b.history().get(Z, "beijing", "北京").is_some());
        // No leftovers besides the history itself.
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["history"]);
    }

    #[test]
    fn corrupt_file_is_ignored_and_backed_up() {
        let dir = temp_dir("corrupt");
        let path = history_path(&dir);
        fs::write(&path, b"\xff\xfe not a history").unwrap();
        let mut l = Learner::open(&path);
        assert!(l.is_empty());
        l.learn_at(J, "あ", "亜", 1);
        assert!(l.save());
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().any(|n| n.starts_with("history.bad-")),
            "{names:?}"
        );
        assert_eq!(Learner::open(&path).len(), 1);
    }

    #[test]
    fn two_processes_merge_instead_of_overwriting() {
        let dir = temp_dir("merge");
        let path = history_path(&dir);
        let mut a = Learner::open(&path);
        let mut b = Learner::open(&path);
        a.learn_at(J, "かんじ", "漢字", 100);
        b.learn_at(J, "かんじ", "漢字", 200);
        b.learn_at(J, "かな", "仮名", 150);
        assert!(a.save());
        assert!(b.save());
        // b saw a's entry when it merged; a sees b's after a reload.
        assert_eq!(b.history().get(J, "かんじ", "漢字").unwrap().count, 2);
        a.reload();
        assert_eq!(a.history().get(J, "かんじ", "漢字").unwrap().count, 2);
        assert_eq!(a.history().get(J, "かんじ", "漢字").unwrap().last, 200);
        assert!(a.history().get(J, "かな", "仮名").is_some());
        // Unsaved events survive a reload.
        a.learn_at(J, "x", "y", 300);
        a.reload();
        assert!(a.history().get(J, "x", "y").is_some());
    }

    /// Retries a save until it succeeds or `limit` elapses. A single
    /// `save` may return false when the lock is busy; the events stay
    /// pending and must still land.
    fn save_until_it_sticks(l: &mut Learner, limit: Duration) {
        let start = Instant::now();
        loop {
            if l.save() {
                return;
            }
            assert!(
                start.elapsed() < limit,
                "save kept failing for {limit:?}; pending left unsaved"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn concurrent_saves_lose_nothing() {
        let dir = temp_dir("concurrent");
        let path = history_path(&dir);
        let threads: Vec<_> = (0..6)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut l = Learner::open(&path);
                    for i in 0..8 {
                        l.learn_at(J, &format!("t{t}"), &format!("s{i}"), 10 + i);
                        l.learn_at(J, "shared", "word", 10 + i);
                        save_until_it_sticks(&mut l, Duration::from_secs(20));
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let l = Learner::open(&path);
        for t in 0..6 {
            for i in 0..8 {
                assert!(
                    l.history()
                        .get(J, &format!("t{t}"), &format!("s{i}"))
                        .is_some(),
                    "lost t{t} s{i}"
                );
            }
        }
        assert_eq!(l.history().get(J, "shared", "word").unwrap().count, 48);
    }

    #[test]
    fn stale_lock_is_broken() {
        let dir = temp_dir("stale");
        let path = history_path(&dir);
        let lock = path.with_extension("lock");
        fs::write(&lock, b"").unwrap();
        let old = SystemTime::now() - Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&lock)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let mut l = Learner::open(&path);
        l.learn_at(J, "あ", "亜", 1);
        assert!(l.save());
        assert!(!lock.exists());
    }

    #[test]
    fn tick_reloads_other_processes_changes() {
        let dir = temp_dir("tick");
        let path = history_path(&dir);
        let mut a = Learner::open(&path);
        let mut b = Learner::open(&path);
        b.learn_at(J, "あ", "亜", 1);
        assert!(b.save());
        // The check is rate limited; pretend time passed.
        a.last_check = Instant::now() - Duration::from_secs(60);
        assert!(a.tick());
        assert!(a.history().get(J, "あ", "亜").is_some());
        assert!(!a.tick());
    }

    #[test]
    fn clear_empties_memory_and_file() {
        let dir = temp_dir("clear");
        let path = history_path(&dir);
        let mut a = Learner::open(&path);
        a.learn_at(J, "あ", "亜", 1);
        a.save();
        assert!(a.clear());
        assert!(a.is_empty());
        assert!(Learner::open(&path).is_empty());
        assert!(clear_file(&path));
    }

    #[test]
    fn flush_retries_even_during_backoff() {
        let dir = temp_dir("flush-backoff");
        let path = history_path(&dir);
        let mut l = Learner::open(&path);
        l.learn_at(J, "あ", "亜", 1);
        l.retry_after = Some(Instant::now() + Duration::from_secs(60));
        l.flush();
        assert!(!l.has_unsaved());
        assert!(Learner::open(&path).history().get(J, "あ", "亜").is_some());
    }

    #[test]
    fn unwritable_location_keeps_events_in_memory() {
        let dir = temp_dir("ro");
        // A file where the directory should be: every write fails.
        let blocker = dir.join("blocker");
        fs::write(&blocker, b"x").unwrap();
        let mut l = Learner::open(&history_path(&blocker));
        l.learn_at(J, "あ", "亜", 1);
        assert!(!l.save());
        assert!(l.has_unsaved());
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn history_location_from_the_environment_value() {
        use HistoryLocation::*;
        assert_eq!(history_location(None), Default);
        assert_eq!(history_location(Some("")), Disabled);
        assert_eq!(history_location(Some("none")), Disabled);
        assert_eq!(history_location(Some("NONE")), Disabled);
        assert_eq!(history_location(Some("-")), Disabled);
        assert_eq!(
            history_location(Some("/tmp/sanmi-history")),
            Path(PathBuf::from("/tmp/sanmi-history"))
        );
    }

    #[test]
    fn sharing_violations_are_transient() {
        let share = std::io::Error::from_raw_os_error(32);
        let access = std::io::Error::from_raw_os_error(5);
        let missing = std::io::Error::from_raw_os_error(2);
        assert!(is_transient_io(&share));
        assert!(is_transient_io(&access));
        assert!(!is_transient_io(&missing));
    }

    #[test]
    fn left_context_round_trip_and_history_format_unchanged() {
        let dir = temp_dir("context");
        let path = history_path(&dir);
        let mut a = Learner::open(&path);
        a.learn_with_left(J, "みる", "観る", "映画を");
        assert!(a.save());
        let history = fs::read_to_string(&path).unwrap();
        assert!(history.starts_with(HEADER), "{history}");
        assert!(!history.contains("映画を"), "{history}");
        let ctx = fs::read_to_string(context_path(&path)).unwrap();
        assert!(ctx.starts_with(CONTEXT_HEADER), "{ctx}");
        assert!(ctx.contains("映画を"), "{ctx}");
        let b = Learner::open(&path);
        assert_eq!(
            b.contexts().lefts(J, "みる", "観る"),
            vec!["映画を".to_string()]
        );
        assert_eq!(b.history().get(J, "みる", "観る").unwrap().count, 1);
    }

    #[test]
    fn context_merges_across_processes_and_forget_drops_it() {
        let dir = temp_dir("context-merge");
        let path = history_path(&dir);
        let mut a = Learner::open(&path);
        let mut b = Learner::open(&path);
        a.learn_with_left(J, "みる", "観る", "映画を");
        b.learn_with_left(J, "みる", "観る", "ドラマを");
        assert!(a.save());
        assert!(b.save());
        let c = Learner::open(&path);
        let mut lefts = c.contexts().lefts(J, "みる", "観る");
        lefts.sort();
        assert_eq!(lefts, vec!["ドラマを".to_string(), "映画を".to_string()]);
        let mut d = Learner::open(&path);
        assert!(d.forget(J, "みる", "観る"));
        let e = Learner::open(&path);
        assert!(e.history().get(J, "みる", "観る").is_none());
        assert!(e.contexts().lefts(J, "みる", "観る").is_empty());
    }

    #[test]
    fn prefix_queries() {
        let mut l = Learner::in_memory();
        l.learn_at(J, "きょうは", "今日は", 1);
        let s = l.snapshot();
        assert!(s.japanese.has_prefix("きょ"));
        assert!(s.japanese.has_prefix("きょうは"));
        assert!(!s.japanese.has_prefix("きょうは。"));
        assert!(!s.japanese.has_prefix("か"));
        assert!(s.get(Language::English).is_none());
    }
}
