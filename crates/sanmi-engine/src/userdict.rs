//! The user dictionary: words the user registered (Ctrl+R while
//! composing, or the settings screen), per language.
//!
//! Unlike the learning history ([`crate::learn`]), registered words are
//! never dropped and always come first for their reading. They are kept in
//! `%APPDATA%\sanmi\user_dict.tsv`: a header line, then
//! `lang TAB reading TAB word TAB added` per word (`lang` is `j`, `z` or
//! `e`; `added` is Unix seconds).
//!
//! The text service runs in many processes, so every change is written
//! under a lock file: re-read, apply, replace atomically (retrying sharing
//! violations), exactly like the history. Other processes pick the result
//! up when the file's stamp changes ([`UserDict::tick`]).
//!
//! The process environment variable `SANMI_USER_DICT` overrides the file,
//! only in that process: unset is the default path; `none`, `-` or empty
//! keeps the dictionary in memory only (nothing read or written; the smoke
//! test uses this); any other value is a path.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::layout::Language;
use crate::learn::{
    backup_corrupt, clean, file_stamp, now_secs, retry_io, FileLock, FileStamp, HistoryLocation,
};

/// First line of the file.
const HEADER: &str = "sanmi-user-dict\t1";
/// Longest reading / word, in characters.
pub const MAX_READING_CHARS: usize = 40;
pub const MAX_WORD_CHARS: usize = 64;
/// Check the file for other processes' changes at most this often.
const RELOAD_CHECK: Duration = Duration::from_secs(3);
/// After a failed save, try again after this long.
const SAVE_RETRY: Duration = Duration::from_secs(30);

fn tag(lang: Language) -> char {
    match lang {
        Language::Japanese => 'j',
        Language::Chinese => 'z',
        Language::English => 'e',
    }
}

fn from_tag(s: &str) -> Option<Language> {
    match s {
        "j" => Some(Language::Japanese),
        "z" => Some(Language::Chinese),
        "e" => Some(Language::English),
        _ => None,
    }
}

/// Short Japanese name of a language (settings screen, composition).
pub fn language_label(lang: Language) -> &'static str {
    match lang {
        Language::Japanese => "日本語",
        Language::Chinese => "中国語",
        Language::English => "英語",
    }
}

/// One registered word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub lang: Language,
    /// Japanese: kana. Chinese: lowercase pinyin letters. English: the
    /// spelling as typed (matched ignoring case).
    pub reading: String,
    pub word: String,
    /// Unix seconds.
    pub added: u64,
}

/// Normalizes a reading the way conversions look it up.
pub fn normalize_reading(lang: Language, reading: &str) -> String {
    match lang {
        Language::Japanese => reading.to_string(),
        Language::Chinese => reading
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_lowercase())
            .collect(),
        Language::English => reading.to_string(),
    }
}

/// Whether `(reading, word)` can be stored.
pub fn storable(lang: Language, reading: &str, word: &str) -> bool {
    let reading_ok = match lang {
        Language::Chinese => !reading.is_empty() && reading.chars().all(|c| c.is_ascii_lowercase()),
        _ => true,
    };
    reading_ok
        && clean(reading, MAX_READING_CHARS)
        && clean(word, MAX_WORD_CHARS)
        && !word.trim().is_empty()
}

/// The registered words, oldest first, each `(lang, reading, word)` once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entries {
    list: Vec<Entry>,
}

impl Entries {
    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Entry> {
        self.list.iter()
    }

    pub fn contains(&self, lang: Language, reading: &str, word: &str) -> bool {
        self.list
            .iter()
            .any(|e| e.lang == lang && e.reading == reading && e.word == word)
    }

    /// Adds a word (normalizing the reading). Registering a word again
    /// moves it to the newest place. Returns false if it cannot be stored.
    pub fn add(&mut self, lang: Language, reading: &str, word: &str, added: u64) -> bool {
        let reading = normalize_reading(lang, reading);
        if !storable(lang, &reading, word) {
            return false;
        }
        self.list
            .retain(|e| !(e.lang == lang && e.reading == reading && e.word == word));
        self.list.push(Entry {
            lang,
            reading,
            word: word.to_string(),
            added,
        });
        self.sort();
        true
    }

    /// Removes a word. Returns whether it was there.
    pub fn remove(&mut self, lang: Language, reading: &str, word: &str) -> bool {
        let n = self.list.len();
        self.list
            .retain(|e| !(e.lang == lang && e.reading == reading && e.word == word));
        self.list.len() != n
    }

    /// Adds every entry of `other` (the later registration time wins).
    pub fn merge(&mut self, other: &Entries) {
        for e in &other.list {
            match self
                .list
                .iter_mut()
                .find(|x| x.lang == e.lang && x.reading == e.reading && x.word == e.word)
            {
                Some(x) => x.added = x.added.max(e.added),
                None => self.list.push(e.clone()),
            }
        }
        self.sort();
    }

    fn sort(&mut self) {
        self.list.sort_by(|a, b| {
            (a.added, tag(a.lang), &a.reading, &a.word).cmp(&(
                b.added,
                tag(b.lang),
                &b.reading,
                &b.word,
            ))
        });
    }

    pub fn to_text(&self) -> String {
        let mut out = String::with_capacity(self.list.len() * 32 + 32);
        out.push_str(HEADER);
        out.push('\n');
        for e in &self.list {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                tag(e.lang),
                e.reading,
                e.word,
                e.added
            ));
        }
        out
    }

    /// Parses [`to_text`](Self::to_text). `None` if the header is wrong;
    /// malformed lines are skipped.
    pub fn from_text(text: &str) -> Option<Entries> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut lines = text.lines();
        if lines.next()?.trim_end() != HEADER {
            return None;
        }
        let mut d = Entries::default();
        for line in lines {
            let line = line.trim_end_matches('\r');
            let mut f = line.split('\t');
            let (Some(l), Some(r), Some(w)) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            let added = f.next().and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
            let Some(lang) = from_tag(l) else { continue };
            d.add(lang, r, w, added);
        }
        Some(d)
    }
}

/// The file name inside the settings directory.
pub fn user_dict_path(config_dir: &Path) -> PathBuf {
    config_dir.join("user_dict.tsv")
}

/// Interprets `SANMI_USER_DICT` (see the module docs).
pub fn location_from_env() -> HistoryLocation {
    crate::learn::history_location(std::env::var("SANMI_USER_DICT").ok().as_deref())
}

enum Read {
    Missing,
    Ok(Entries),
    Corrupt,
}

fn read_file(path: &Path) -> Read {
    match retry_io(|| fs::read(path)) {
        Err(_) => Read::Missing,
        Ok(bytes) => match String::from_utf8(bytes)
            .ok()
            .and_then(|t| Entries::from_text(&t))
        {
            Some(d) => Read::Ok(d),
            None => Read::Corrupt,
        },
    }
}

/// Reads the words in a file (missing or unreadable: none).
pub fn read_entries(path: &Path) -> Entries {
    match read_file(path) {
        Read::Ok(d) => d,
        _ => Entries::default(),
    }
}

/// Reads the file, applies `f` and replaces it atomically, under the lock.
/// Returns the written words.
pub fn update_file(path: &Path, f: impl FnOnce(&mut Entries)) -> Option<Entries> {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let lock = FileLock::acquire(&path.with_extension("lock"))?;
    let mut d = match read_file(path) {
        Read::Ok(d) => d,
        Read::Missing => Entries::default(),
        Read::Corrupt => {
            backup_corrupt(path);
            Entries::default()
        }
    };
    f(&mut d);
    static TMP: AtomicU64 = AtomicU64::new(0);
    let n = TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp{}-{}", std::process::id(), n));
    let written = (|| {
        let mut file = retry_io(|| fs::File::create(&tmp))?;
        file.write_all(d.to_text().as_bytes())?;
        file.sync_all()?;
        drop(file);
        retry_io(|| fs::rename(&tmp, path))
    })();
    drop(lock);
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    Some(d)
}

/// Adds a word to the file (the settings screen).
pub fn add_to_file(path: &Path, lang: Language, reading: &str, word: &str) -> bool {
    if !storable(lang, &normalize_reading(lang, reading), word) {
        return false;
    }
    let now = now_secs();
    update_file(path, |d| {
        d.add(lang, reading, word, now);
    })
    .is_some()
}

/// Removes a word from the file (the settings screen).
pub fn remove_from_file(path: &Path, lang: Language, reading: &str, word: &str) -> bool {
    update_file(path, |d| {
        d.remove(lang, reading, word);
    })
    .is_some()
}

/// Distinguishes dictionary states across instances (for caches).
static GENERATION: AtomicU64 = AtomicU64::new(1);

fn next_generation() -> u64 {
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// The user dictionary as one process uses it. Share it as
/// [`SharedUserDict`].
#[derive(Debug)]
pub struct UserDict {
    path: Option<PathBuf>,
    /// The file's words plus `pending`.
    merged: Entries,
    /// Registered here but not written yet (a failed save).
    pending: Entries,
    stamp: FileStamp,
    last_check: Instant,
    retry_after: Option<Instant>,
    generation: u64,
}

pub type SharedUserDict = Arc<Mutex<UserDict>>;

impl UserDict {
    /// A dictionary that never touches a file.
    pub fn in_memory() -> UserDict {
        UserDict {
            path: None,
            merged: Entries::default(),
            pending: Entries::default(),
            stamp: None,
            last_check: Instant::now(),
            retry_after: None,
            generation: next_generation(),
        }
    }

    /// An in-memory dictionary holding `entries`. Never reads or writes a file.
    pub fn from_entries(entries: Entries) -> UserDict {
        let mut d = UserDict::in_memory();
        d.merged = entries;
        d
    }

    /// Opens (and reads) the file. Missing: empty; corrupt: ignored (set
    /// aside on the next write).
    pub fn open(path: &Path) -> UserDict {
        let mut d = UserDict::in_memory();
        d.path = Some(path.to_path_buf());
        d.reload();
        d
    }

    pub fn shared(self) -> SharedUserDict {
        Arc::new(Mutex::new(self))
    }

    pub fn entries(&self) -> &Entries {
        &self.merged
    }

    pub fn len(&self) -> usize {
        self.merged.len()
    }

    pub fn is_empty(&self) -> bool {
        self.merged.is_empty()
    }

    /// Changes whenever the words change.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn has_unsaved(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Registers a word and writes it to the file right away. Returns false
    /// if it cannot be stored (empty, too long, a tab...). A failed write
    /// keeps the word in memory and retries later.
    pub fn register(&mut self, lang: Language, reading: &str, word: &str) -> bool {
        let now = now_secs();
        if !self.merged.add(lang, reading, word, now) {
            return false;
        }
        self.pending.add(lang, reading, word, now);
        self.generation = next_generation();
        self.save();
        true
    }

    /// Forgets a word, in memory and in the file.
    pub fn remove(&mut self, lang: Language, reading: &str, word: &str) -> bool {
        let had = self.merged.remove(lang, reading, word);
        self.pending.remove(lang, reading, word);
        self.generation = next_generation();
        match self.path.clone() {
            Some(p) => {
                let ok = remove_from_file(&p, lang, reading, word);
                self.stamp = file_stamp(&p);
                had && ok
            }
            None => had,
        }
    }

    fn reload(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        self.stamp = file_stamp(&path);
        let mut d = match read_file(&path) {
            Read::Ok(d) => d,
            _ => Entries::default(),
        };
        d.merge(&self.pending);
        if d != self.merged {
            self.merged = d;
            self.generation = next_generation();
        }
    }

    /// Writes the unsaved words now. Returns whether everything is saved.
    pub fn save(&mut self) -> bool {
        let Some(path) = self.path.clone() else {
            self.pending = Entries::default();
            return true;
        };
        if self.pending.is_empty() {
            return true;
        }
        let pending = self.pending.clone();
        match update_file(&path, |d| d.merge(&pending)) {
            Some(d) => {
                self.stamp = file_stamp(&path);
                if d != self.merged {
                    self.merged = d;
                    self.generation = next_generation();
                }
                self.pending = Entries::default();
                self.retry_after = None;
                true
            }
            None => {
                self.retry_after = Some(Instant::now() + SAVE_RETRY);
                false
            }
        }
    }

    /// Cheap housekeeping for every key: retries a failed save and picks up
    /// other processes' changes. Returns whether the words changed.
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();
        if !self.pending.is_empty() && self.retry_after.is_none_or(|r| now >= r) {
            self.save();
        }
        if self.path.is_some() && now.duration_since(self.last_check) >= RELOAD_CHECK {
            self.last_check = now;
            let stamp = self.path.as_deref().and_then(file_stamp);
            if stamp != self.stamp {
                let before = self.generation;
                self.reload();
                return self.generation != before;
            }
        }
        false
    }

    /// Re-reads the file now (tests, the settings screen).
    pub fn refresh(&mut self) {
        self.reload();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const J: Language = Language::Japanese;
    const Z: Language = Language::Chinese;
    const E: Language = Language::English;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sanmi-userdict-{name}-{}-{}",
            std::process::id(),
            now_secs()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn text_round_trip_and_normalization() {
        let mut d = Entries::default();
        assert!(d.add(J, "さんみ", "sanmi", 10));
        assert!(d.add(Z, "san'Mi", "三米", 11));
        assert!(d.add(E, "Nagato", "Nagato", 12));
        assert!(!d.add(J, "", "x", 1));
        assert!(!d.add(J, "a", "", 1));
        assert!(!d.add(J, "a", "x\ty", 1));
        assert!(!d.add(Z, "''", "x", 1));
        assert!(d.contains(Z, "sanmi", "三米"));
        let t = d.to_text();
        assert!(t.starts_with("sanmi-user-dict\t1\n"));
        assert_eq!(Entries::from_text(&t), Some(d.clone()));
        assert_eq!(Entries::from_text("nope\n"), None);
        // Again: one entry, newest time.
        assert!(d.add(J, "さんみ", "sanmi", 20));
        assert_eq!(d.len(), 3);
        assert_eq!(d.iter().last().unwrap().added, 20);
    }

    #[test]
    fn persists_and_merges_across_processes() {
        let dir = temp_dir("merge");
        let path = user_dict_path(&dir);
        let mut a = UserDict::open(&path);
        let mut b = UserDict::open(&path);
        assert!(a.register(J, "さんみ", "sanmi"));
        assert!(b.register(Z, "nihao", "你好呀"));
        // b's write merged a's.
        let file = read_entries(&path);
        assert_eq!(file.len(), 2);
        let c = UserDict::open(&path);
        assert!(c.entries().contains(J, "さんみ", "sanmi"));
        assert!(c.entries().contains(Z, "nihao", "你好呀"));
        // Removing from the file (settings screen) reaches the others.
        assert!(remove_from_file(&path, J, "さんみ", "sanmi"));
        let g = a.generation();
        a.refresh();
        assert!(!a.entries().contains(J, "さんみ", "sanmi"));
        assert_ne!(a.generation(), g);
        assert!(add_to_file(&path, E, "Nagato", "Nagato"));
        b.refresh();
        assert!(b.entries().contains(E, "Nagato", "Nagato"));
        assert!(b.remove(E, "Nagato", "Nagato"));
        assert!(!read_entries(&path).contains(E, "Nagato", "Nagato"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_set_aside() {
        let dir = temp_dir("corrupt");
        let path = user_dict_path(&dir);
        fs::write(&path, "garbage").unwrap();
        let mut d = UserDict::open(&path);
        assert!(d.is_empty());
        assert!(d.register(J, "あ", "亜"));
        assert_eq!(read_entries(&path).len(), 1);
        let bad = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".bad-"));
        assert!(bad);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_memory_never_writes() {
        let mut d = UserDict::in_memory();
        assert!(d.register(J, "あ", "亜"));
        assert!(!d.has_unsaved());
        assert_eq!(d.len(), 1);
        assert!(d.remove(J, "あ", "亜"));
        assert!(d.is_empty());
    }
}
