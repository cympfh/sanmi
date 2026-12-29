//! The composition state machine.
//!
//! The raw keystroke sequence is the only state. Every language derives its
//! own view from it on demand ([`Engine::views`]), so the same keys can be
//! read as gogyo/romaji Japanese, pinyin and English, and Backspace simply
//! removes the last keystroke.

use std::cell::RefCell;
use std::sync::Arc;

use crate::completion;
use crate::config::{Action, Bindings, Config, DisplayMode, HintMode, ShiftPreview};
use crate::convert::{span_candidates, InputGraph, Lattice};
use crate::dict::Dictionary;
use crate::emoji::{self, is_name_char};
use crate::en::EnDictionary;
use crate::jaextra::ExtraDictionary;
use crate::kana::{to_halfwidth_katakana, to_katakana, KanaView};
use crate::keys::{Key, KeyEvent, KeySpec};
use crate::layout::{Language, Layouts};
use crate::learn::{SharedLearner, Snapshot, WordIndex};
use crate::numerals;
use crate::punct::{self, PunctSettings};
use crate::userdict::SharedUserDict;
use crate::words_en::SanmiEnglish;
use crate::zh::{ZhDictionary, ZhLattice};

/// The raw keystrokes of the current composition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Composition {
    raw: Vec<char>,
}

impl Composition {
    pub fn raw(&self) -> &[char] {
        &self.raw
    }

    pub fn raw_string(&self) -> String {
        self.raw.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }

    pub fn push(&mut self, c: char) {
        self.raw.push(c);
    }

    pub fn pop(&mut self) -> Option<char> {
        self.raw.pop()
    }

    pub fn clear(&mut self) {
        self.raw.clear();
    }
}

/// What each language reads from the same raw keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Views {
    /// Raw keys after the Japanese keymap.
    pub japanese_keys: String,
    /// Japanese: table output mixed with pending letters.
    pub japanese: KanaView,
    /// Chinese: raw keys after the Chinese keymap (pinyin letters).
    pub chinese: String,
    /// English: raw keys after the English keymap.
    pub english: String,
}

impl Views {
    pub fn get(&self, lang: Language) -> String {
        match lang {
            Language::Japanese => self.japanese.to_string(),
            Language::Chinese => self.chinese.clone(),
            Language::English => self.english.clone(),
        }
    }
}

/// Floating hints shown next to the composition (display only; never part
/// of the composition text and never committed). `above` is the Chinese
/// first candidate (Ctrl+K), `below` the Japanese one (Ctrl+J) or the kana
/// reading, like vim's k/j.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Hints {
    pub above: Option<String>,
    pub below: Option<String>,
}

impl Hints {
    pub fn is_empty(&self) -> bool {
        self.above.is_none() && self.below.is_none()
    }
}

/// Cached first-candidate / kana readings for the current raw keys.
#[derive(Debug, Clone)]
struct HintCache {
    raw: Vec<char>,
    /// The user dictionary generation it was computed with.
    dict_gen: u64,
    /// Pointer of the learned snapshot it was computed with (0 if none).
    learned: usize,
    ja: Option<String>,
    zh: Option<String>,
    kana: Option<String>,
}

/// Skip the first-candidate lookup on very long runs so typing stays
/// responsive. With the full dictionaries, a keystroke at ~40 letters
/// is already a few milliseconds; 32 is a long word and keeps that work
/// off the hot path.
const HINT_MAX_KEYS: usize = 32;

/// The result of feeding a key to the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// The key is not for the IME; let the application handle it.
    NotHandled,
    /// The key was consumed; show `display` as the composition text.
    /// `converted` is true while a conversion candidate is shown.
    Update { display: String, converted: bool },
    /// Commit `text` and end the composition.
    Commit { text: String },
    /// Commit `text`, then start a new composition showing `display`
    /// (typing while a candidate is selected).
    CommitAndUpdate { text: String, display: String },
    /// End the composition without inserting anything.
    Cancel,
}

/// The IME engine. Platform independent; the TSF layer owns one per text
/// service instance.
#[derive(Debug, Clone)]
pub struct Engine {
    layouts: Layouts,
    bindings: Bindings,
    toggle_ime: Vec<KeySpec>,
    toggle_ime_label: Option<String>,
    display_default: DisplayMode,
    shift_preview: ShiftPreview,
    /// Shift was held for the key being handled (what Shift+Enter commits
    /// follows the Shift preview).
    shift_key: bool,
    hint: HintMode,
    syllable_separator: Option<char>,
    punct: PunctSettings,
    mode_indicator: bool,
    toggle_indicator: bool,
    toggle_indicator_ms: i64,
    comp: Composition,
    dict: Option<Arc<Dictionary>>,
    zh_dict: Option<Arc<ZhDictionary>>,
    en_dict: Option<Arc<EnDictionary>>,
    ja_extra: Option<Arc<ExtraDictionary>>,
    /// `sanmi-dict.dict`, ranked below everything else.
    sanmi_dict: Option<Arc<ExtraDictionary>>,
    /// The Chinese words of sanmi-dict (`sanmi-dict-zh.dict`).
    sanmi_zh: Option<Arc<ExtraDictionary>>,
    /// The English words of sanmi-dict (`sanmi-dict-en.dict`) and their index.
    sanmi_en: Option<(Arc<ExtraDictionary>, Arc<SanmiEnglish>)>,
    use_sanmi_dict: bool,
    /// `[emoji] kana` / `[emoji] shortcode`.
    emoji_kana: bool,
    emoji_shortcode: bool,
    /// The emoji picked (arrow keys) from the `:name` list, an index into
    /// [`Engine::sc_matches`]. `None`: nothing picked, Enter commits the
    /// keys as typed.
    sc_sel: Option<usize>,
    /// `[english] completion`.
    en_completion: bool,
    /// The list last computed (see [`Engine::popup`]), by what it depends on.
    popup_cache: RefCell<Option<(PopupKey, Option<Arc<Popup>>)>>,
    conv: Option<Conversion>,
    hint_cache: RefCell<Option<HintCache>>,
    learner: Option<SharedLearner>,
    learning: bool,
    private: bool,
    user_dict: Option<SharedUserDict>,
    /// The learned words with the user dictionary on top, rebuilt when
    /// either changes.
    snap_cache: RefCell<Option<SnapCache>>,
    /// The language of the last conversion of this composition (Ctrl+R
    /// registers into it).
    last_lang: Option<Language>,
    /// The language converted in last, across compositions (the taskbar
    /// mode). Smart conversion (Space) leans towards it.
    mode: Language,
    /// The language the last key used without leaving a conversion
    /// behind (Space committing English). Cleared by every key.
    used_lang: Option<Language>,
    /// `[smart_convert] mode_bias`.
    smart_mode_bias: f32,
    /// `[smart_convert] space_cjk_to_en`.
    space_cjk_to_en: bool,
    /// `[smart_convert] space_en_to_cjk`.
    space_en_to_cjk: bool,
    /// The last character sanmi committed to the document, while nothing
    /// else has changed it (see [`Engine::forget_context`]).
    prev_tail: Option<char>,
    /// `space_en_to_cjk` is off and a space is owed before the next word
    /// if it turns out not to be Japanese / Chinese.
    owed_space: bool,
    /// Registrations in progress, innermost last (Ctrl+R; see
    /// [`Registration`]).
    reg: Vec<Registration>,
}

#[derive(Debug, Clone)]
struct SnapCache {
    learned: Option<Arc<Snapshot>>,
    dict: usize,
    generation: u64,
    snap: Arc<Snapshot>,
}

/// A registration in progress (SKK style): the composition shows
/// `[登録] reading：word`, the user types `word` with all the usual keys,
/// Enter registers it and commits it, Escape goes back to the composition
/// that was there before Ctrl+R.
#[derive(Debug, Clone)]
struct Registration {
    lang: Language,
    /// The reading as stored.
    reading: String,
    /// The reading as shown.
    shown: String,
    /// The word typed so far (what inner compositions committed).
    word: String,
    saved_comp: Composition,
    saved_conv: Option<Conversion>,
    saved_last_lang: Option<Language>,
    /// What stays in the document if the composition is ended from
    /// outside (focus loss): the text shown before the outermost Ctrl+R.
    fallback: String,
}

/// What the list shown while typing is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopupKind {
    /// The emoji of a `:name`.
    Emoji,
    /// English words that start with the word being typed.
    Words,
}

/// A list shown in the candidate window while typing (no conversion).
#[derive(Debug, Clone)]
struct Popup {
    kind: PopupKind,
    /// Where the word (the `:` of a `:name`) starts in the keys.
    start: usize,
    items: Vec<PopupItem>,
}

#[derive(Debug, Clone)]
struct PopupItem {
    /// What picking it commits.
    text: String,
    /// The left column (the emoji; empty for words).
    label: String,
    /// The right column.
    shown: String,
    /// The word to learn when it is committed (words only).
    learn: Option<String>,
}

/// What [`Engine::popup`] depends on besides the settings. The shared
/// parts are held (and compared by identity), so a freed snapshot's address
/// can never be mistaken for a new one.
#[derive(Clone)]
struct PopupKey {
    raw: Vec<char>,
    snap: Option<Arc<Snapshot>>,
    en: Option<Arc<EnDictionary>>,
    sanmi: Option<Arc<SanmiEnglish>>,
    private: bool,
    mode: Language,
}

fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl std::fmt::Debug for PopupKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopupKey")
            .field("raw", &self.raw)
            .finish_non_exhaustive()
    }
}

impl PartialEq for PopupKey {
    fn eq(&self, o: &Self) -> bool {
        self.raw == o.raw
            && same(&self.snap, &o.snap)
            && same(&self.en, &o.en)
            && same(&self.sanmi, &o.sanmi)
            && self.private == o.private
            && self.mode == o.mode
    }
}

/// One phrase (文節) of an active conversion: input units `start..end`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Segment {
    pub start: usize,
    pub end: usize,
    pub candidates: Vec<String>,
    pub index: usize,
    /// The user sized this phrase with Shift+←/→ (Japanese). Committing it
    /// teaches the engine where they want boundaries.
    pub resized: bool,
    /// The language this phrase alone was switched to (Ctrl+J / Ctrl+K /
    /// Ctrl+E while converting), read from its own typed keys. `None`: the
    /// conversion's language.
    pub lang: Option<Language>,
    /// The candidates and selection the phrase had in the conversion's
    /// language before it was switched (restored when switched back).
    base: Option<(Vec<String>, usize)>,
}

impl Segment {
    pub fn current(&self) -> &str {
        &self.candidates[self.index]
    }

    /// The language this phrase is converted as within `c`.
    pub fn language_in(&self, c: &Conversion) -> Language {
        self.lang.unwrap_or(c.language)
    }
}

/// An active conversion: the input split into phrases, one focused.
#[derive(Debug, Clone)]
pub struct Conversion {
    /// The language this conversion reads the keys as.
    pub language: Language,
    graph: InputGraph,
    lattice: Option<Lattice>,
    /// Chinese conversions: the pinyin lattice (`graph` is empty then and
    /// segment positions count pinyin letters).
    zh: Option<ZhLattice>,
    pub segments: Vec<Segment>,
    pub focus: usize,
    /// The user's learned words as of the start of this conversion.
    user: Option<Arc<Snapshot>>,
    /// Japanese: the reading with a pending tail resolved (`n` -> `ん`), one
    /// char per input unit (empty if that does not line up).
    finished: Vec<char>,
    /// Punctuation maps (so conversion can offer typographic alternatives).
    punct: PunctSettings,
    /// The raw keystrokes this conversion was made from. A phrase switched
    /// to another language reads its own share of them again (see
    /// [`Engine::segment_raw`]), so `shi` and `si` stay apart.
    raw: Vec<char>,
    /// Japanese: offer emoji among the candidates (`[emoji] kana`).
    emoji: bool,
    /// An English conversion that Space started (not Ctrl+E): a space is
    /// owed after the word, typed only when the next key starts another
    /// word (see [`Engine::continues_after_space`]).
    by_space: bool,
}

impl Conversion {
    /// The learned words of this conversion's language.
    fn user_words(&self) -> Option<&WordIndex> {
        self.user.as_deref().and_then(|u| u.get(self.language))
    }

    /// What the user typed for `start..end`, in the form learned words are
    /// keyed by: Japanese kana (none if letters remain), Chinese lowercase
    /// pinyin letters.
    fn learn_reading(&self, start: usize, end: usize) -> Option<String> {
        match self.language {
            Language::Japanese => {
                let chars = self.finished.get(start..end)?;
                if chars.is_empty() || !chars.iter().all(|c| !c.is_ascii()) {
                    return None;
                }
                Some(chars.iter().collect())
            }
            Language::Chinese => {
                let r = self.zh.as_ref()?.reading(start, end);
                (!r.is_empty() && r.chars().all(|c| c.is_ascii_lowercase())).then_some(r)
            }
            Language::English => None,
        }
    }

    /// The segmentation patterns (see [`crate::seg`]) to learn from the
    /// phrases the user sized: for each, its reading with its neighbours'
    /// (so a cut is learned with its context) and on its own (so a join is
    /// found again inside longer input). Japanese only.
    fn segmentation_patterns(&self) -> Vec<String> {
        const MAX_CHARS: usize = 40;
        let mut out: Vec<String> = Vec::new();
        if self.language != Language::Japanese {
            return out;
        }
        let part = |k: usize, touching: usize, before: bool| -> Option<String> {
            let seg = self.segments.get(k)?;
            let adjacent = if before {
                seg.end == touching
            } else {
                seg.start == touching
            };
            if !adjacent {
                return None;
            }
            self.learn_reading(seg.start, seg.end)
        };
        for (i, seg) in self.segments.iter().enumerate() {
            if !seg.resized {
                continue;
            }
            let Some(mid) = self.learn_reading(seg.start, seg.end) else {
                continue;
            };
            let prev = i.checked_sub(1).and_then(|k| part(k, seg.start, true));
            let next = part(i + 1, seg.end, false);
            // The widest window that fits the storable length.
            let fits = |parts: &[&String]| {
                parts.iter().map(|p| p.chars().count()).sum::<usize>() + parts.len() - 1
                    <= MAX_CHARS
            };
            let windows: [Vec<&String>; 3] = [
                [prev.as_ref(), Some(&mid), next.as_ref()]
                    .into_iter()
                    .flatten()
                    .collect(),
                [Some(&mid), next.as_ref()].into_iter().flatten().collect(),
                [prev.as_ref(), Some(&mid)].into_iter().flatten().collect(),
            ];
            if let Some(w) = windows.iter().find(|w| w.len() > 1 && fits(w)) {
                out.push(crate::seg::pattern_text(w));
            }
            if mid.chars().count() >= 2 && mid.chars().count() <= MAX_CHARS {
                out.push(mid.clone());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Puts what the user learned for this phrase's reading first.
    fn promote(&self, seg: &mut Segment) {
        let Some(user) = self.user_words() else {
            return;
        };
        if user.is_empty() {
            return;
        }
        if let Some(r) = self.learn_reading(seg.start, seg.end) {
            user.promote(&r, &mut seg.candidates);
            seg.index = 0;
        }
    }

    /// The whole converted text.
    pub fn text(&self) -> String {
        self.segments.iter().map(|s| s.current()).collect()
    }

    pub fn focused(&self) -> &Segment {
        &self.segments[self.focus]
    }

    /// The candidates of the focused phrase (the candidate window).
    pub fn candidates(&self) -> &[String] {
        &self.focused().candidates
    }

    /// The typed reading of units `start..end` (kana mixed with letters).
    fn reading(&self, start: usize, end: usize) -> String {
        self.graph.units[start..end]
            .iter()
            .map(|u| u.text.as_str())
            .collect()
    }
}

/// One phrase of the converted text, for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentView {
    pub text: String,
    pub focused: bool,
}

/// One page of the focused phrase's candidates, for the candidate window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidatePage {
    /// (label, candidate) pairs of this page.
    pub items: Vec<(String, String)>,
    /// Index of the selected item within `items`; `None` while nothing is
    /// picked yet (a `:name` list).
    pub selected: Option<usize>,
    /// 0-based page number and page count.
    pub page: usize,
    pub pages: usize,
}

/// How many candidates a conversion offers.
const CANDIDATE_LIMIT: usize = 30;

impl Default for Engine {
    fn default() -> Self {
        Engine::new(Config::default())
    }
}

impl Engine {
    pub fn new(config: Config) -> Self {
        Engine {
            layouts: config.layouts,
            bindings: config.bindings,
            toggle_ime: config.toggle_ime,
            toggle_ime_label: config.toggle_ime_label,
            display_default: config.display_default,
            shift_preview: config.shift_preview,
            shift_key: false,
            hint: config.hint,
            syllable_separator: config.syllable_separator,
            punct: config.punct,
            mode_indicator: config.mode_indicator,
            toggle_indicator: config.toggle_indicator,
            toggle_indicator_ms: config.toggle_indicator_ms,
            comp: Composition::default(),
            dict: None,
            zh_dict: None,
            en_dict: None,
            ja_extra: None,
            sanmi_dict: None,
            sanmi_zh: None,
            sanmi_en: None,
            use_sanmi_dict: config.sanmi_dict,
            emoji_kana: config.emoji_kana,
            emoji_shortcode: config.emoji_shortcode,
            sc_sel: None,
            en_completion: config.en_completion,
            popup_cache: RefCell::new(None),
            conv: None,
            hint_cache: RefCell::new(None),
            learner: None,
            learning: config.learning,
            private: false,
            user_dict: None,
            snap_cache: RefCell::new(None),
            last_lang: None,
            mode: Language::Japanese,
            used_lang: None,
            smart_mode_bias: config.smart_mode_bias,
            space_cjk_to_en: config.space_cjk_to_en,
            space_en_to_cjk: config.space_en_to_cjk,
            prev_tail: None,
            owed_space: false,
            reg: Vec::new(),
        }
    }

    /// Shares the user dictionary with this engine. Without one, Ctrl+R
    /// still lets the user type and commit the word, but nothing is kept.
    pub fn set_user_dict(&mut self, dict: Option<SharedUserDict>) {
        self.user_dict = dict;
        self.snap_cache.borrow_mut().take();
        self.hint_cache.borrow_mut().take();
    }

    pub fn user_dict(&self) -> Option<&SharedUserDict> {
        self.user_dict.as_ref()
    }

    fn user_dict_generation(&self) -> u64 {
        self.user_dict.as_ref().map_or(0, |d| {
            d.lock().unwrap_or_else(|e| e.into_inner()).generation()
        })
    }

    /// Identity of the current learned snapshot (0 if learning is off).
    /// Hint cache must include this so a shared learner's new choices
    /// are not hidden behind a stale first-candidate.
    fn learned_stamp(&self) -> usize {
        if !self.learning {
            return 0;
        }
        self.learner
            .as_ref()
            .map(|l| {
                let snap = l.lock().unwrap_or_else(|e| e.into_inner()).snapshot();
                std::sync::Arc::as_ptr(&snap) as usize
            })
            .unwrap_or(0)
    }

    /// Shares a learning history with this engine. Without one nothing is
    /// learned and conversions use only the dictionaries.
    pub fn set_learner(&mut self, learner: Option<SharedLearner>) {
        self.learner = learner;
        self.hint_cache.borrow_mut().take();
    }

    pub fn learner(&self) -> Option<&SharedLearner> {
        self.learner.as_ref()
    }

    /// Marks the focused field as private (a password): nothing typed in it
    /// is learned.
    pub fn set_private(&mut self, private: bool) {
        self.private = private;
    }

    /// The learned words to convert with (none if learning is off).
    /// The learned words (if learning is on) with the user dictionary's
    /// words on top (always).
    fn user_snapshot(&self) -> Option<Arc<Snapshot>> {
        let learned = if self.learning {
            self.learner
                .as_ref()
                .map(|l| l.lock().unwrap_or_else(|e| e.into_inner()).snapshot())
        } else {
            None
        };
        let Some(ud) = self.user_dict.as_ref() else {
            return learned;
        };
        let d = ud.lock().unwrap_or_else(|e| e.into_inner());
        if d.is_empty() {
            return learned;
        }
        let dict = Arc::as_ptr(ud) as usize;
        if let Some(c) = self.snap_cache.borrow().as_ref() {
            let same_learned = match (&c.learned, &learned) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if same_learned && c.dict == dict && c.generation == d.generation() {
                return Some(c.snap.clone());
            }
        }
        let empty = Snapshot::default();
        let snap = Arc::new(
            learned
                .as_deref()
                .unwrap_or(&empty)
                .with_registered(d.entries()),
        );
        *self.snap_cache.borrow_mut() = Some(SnapCache {
            learned,
            dict,
            generation: d.generation(),
            snap: snap.clone(),
        });
        Some(snap)
    }

    /// Remembers the choices of the active conversion (reading -> chosen
    /// surface, per phrase) as the user commits it. Call just before the
    /// conversion is committed; the key handlers do this themselves.
    /// Does nothing during a registration (the conversion shown there is
    /// not what ends up in the document).
    pub fn learn_conversion(&mut self) {
        if !self.reg.is_empty() {
            return;
        }
        self.learn_now();
    }

    fn learn_now(&mut self) {
        if !self.learning || self.private {
            return;
        }
        if self.conv.is_none() {
            self.learn_completion();
            return;
        }
        let (Some(learner), Some(c)) = (self.learner.as_ref(), self.conv.as_ref()) else {
            return;
        };
        // (reading, surface, deliberately picked over the first candidate,
        // left-hand phrase surface, empty at the start)
        let mut items: Vec<(String, String, bool, String)> = Vec::new();
        for (i, seg) in c.segments.iter().enumerate() {
            let left = if i == 0 {
                String::new()
            } else {
                c.segments[i - 1].current().to_string()
            };
            // A phrase switched to another language is not learned (its
            // reading is the conversion's language's).
            if seg.lang.is_some() {
                continue;
            }
            // A symbol or bracket: remember a deliberate pick (not the
            // first candidate) for next time.
            if let Some(typed) = learnable_symbol_key(c, i) {
                if seg.index != 0 {
                    items.push((
                        punct::symbol_reading(typed),
                        seg.current().to_string(),
                        true,
                        left,
                    ));
                }
                continue;
            }
            let Some(reading) = c.learn_reading(seg.start, seg.end) else {
                continue;
            };
            let surface = seg.current();
            // Emoji stay where they are offered; picking one is not learned
            // (it would come first next time).
            if c.emoji && emoji::data().offers(&reading, surface) {
                continue;
            }
            // Taking the default unchanged as plain text says nothing.
            if surface == reading && (seg.index == 0 || c.language == Language::Chinese) {
                continue;
            }
            items.push((reading, surface.to_string(), seg.index != 0, left));
        }
        let patterns = c.segmentation_patterns();
        if items.is_empty() && patterns.is_empty() {
            return;
        }
        let lang = c.language;
        let mut l = learner.lock().unwrap_or_else(|e| e.into_inner());
        for (reading, surface, chosen, left) in items {
            if lang == Language::Japanese {
                if chosen {
                    l.learn_chosen_with_left(lang, &reading, &surface, &left);
                } else {
                    l.learn_with_left(lang, &reading, &surface, &left);
                }
            } else if chosen {
                l.learn_chosen(lang, &reading, &surface);
            } else {
                l.learn(lang, &reading, &surface);
            }
        }
        for p in patterns {
            l.learn_segmentation(&p);
        }
        drop(l);
        self.hint_cache.borrow_mut().take();
    }

    /// Remembers the English word picked from the completion list (it is
    /// listed first next time). Emoji picks are not learned.
    fn learn_completion(&mut self) {
        let Some(word) = self
            .popup()
            .and_then(|p| p.items.get(self.sc_sel?).and_then(|m| m.learn.clone()))
        else {
            return;
        };
        let shown = self.popup();
        if let Some(l) = self.learner.as_ref() {
            l.lock()
                .unwrap_or_else(|e| e.into_inner())
                .learn_completion(&word);
        }
        self.hint_cache.borrow_mut().take();
        // The list being committed stays as it is until the keys change
        // (the pick must not move under the commit that follows).
        let key = self.popup_key();
        *self.popup_cache.borrow_mut() = Some((key, shown));
    }

    /// Sets the kana-kanji dictionary. Without one, conversion offers only
    /// hiragana and katakana.
    pub fn set_dictionary(&mut self, dict: Option<Arc<Dictionary>>) {
        self.dict = dict;
        self.hint_cache.borrow_mut().take();
    }

    pub fn dictionary(&self) -> Option<&Arc<Dictionary>> {
        self.dict.as_ref()
    }

    /// Sets the supplementary Japanese dictionary (SudachiDict words the
    /// main dictionary lacks). Used only with a main dictionary it fits.
    pub fn set_japanese_extra_dictionary(&mut self, dict: Option<Arc<ExtraDictionary>>) {
        self.ja_extra = dict;
        self.hint_cache.borrow_mut().take();
    }

    pub fn japanese_extra_dictionary(&self) -> Option<&Arc<ExtraDictionary>> {
        self.ja_extra.as_ref()
    }

    /// Sets `sanmi-dict.dict`, the user's own word list for words that
    /// neither the main nor the supplementary dictionary has. Its words
    /// rank below every other candidate of their reading (see
    /// [`Lattice::new_with_words`]). Used only if `[dict] sanmi_dict` is on.
    pub fn set_sanmi_dictionary(&mut self, dict: Option<Arc<ExtraDictionary>>) {
        self.sanmi_dict = dict;
        self.hint_cache.borrow_mut().take();
    }

    pub fn sanmi_dictionary(&self) -> Option<&Arc<ExtraDictionary>> {
        self.sanmi_dict.as_ref()
    }

    /// Sets the Chinese words of sanmi-dict (`sanmi-dict-zh.dict`): peers of
    /// the Chinese dictionary's words, ranked by their own cost. The user's
    /// registered and learned words still come first.
    pub fn set_sanmi_chinese_dictionary(&mut self, dict: Option<Arc<ExtraDictionary>>) {
        self.sanmi_zh = dict;
        self.hint_cache.borrow_mut().take();
    }

    pub fn sanmi_chinese_dictionary(&self) -> Option<&Arc<ExtraDictionary>> {
        self.sanmi_zh.as_ref()
    }

    /// Sets the English words of sanmi-dict (`sanmi-dict-en.dict`): offered
    /// after the typed spelling and the user's registered words, and counted
    /// as registered English words (never corrected; smart Space reads them
    /// as English).
    pub fn set_sanmi_english_dictionary(&mut self, dict: Option<Arc<ExtraDictionary>>) {
        self.sanmi_en = dict.map(|d| {
            let idx = Arc::new(SanmiEnglish::from_extra(&d));
            (d, idx)
        });
        self.hint_cache.borrow_mut().take();
    }

    pub fn sanmi_english_dictionary(&self) -> Option<&Arc<ExtraDictionary>> {
        self.sanmi_en.as_ref().map(|(d, _)| d)
    }

    fn sanmi_english(&self) -> Option<&SanmiEnglish> {
        self.sanmi_en
            .as_ref()
            .filter(|_| self.use_sanmi_dict)
            .map(|(_, i)| i.as_ref())
    }

    /// Sets the Chinese (pinyin) dictionary. Without one, Chinese conversion
    /// offers only the typed letters.
    pub fn set_chinese_dictionary(&mut self, dict: Option<Arc<ZhDictionary>>) {
        self.zh_dict = dict;
        self.hint_cache.borrow_mut().take();
    }

    pub fn chinese_dictionary(&self) -> Option<&Arc<ZhDictionary>> {
        self.zh_dict.as_ref()
    }

    /// Sets the English word list. Without one, Ctrl+E offers only the
    /// typed spelling.
    pub fn set_english_dictionary(&mut self, dict: Option<Arc<EnDictionary>>) {
        self.en_dict = dict;
    }

    pub fn english_dictionary(&self) -> Option<&Arc<EnDictionary>> {
        self.en_dict.as_ref()
    }

    /// The active conversion, if any.
    pub fn conversion(&self) -> Option<&Conversion> {
        self.conv.as_ref()
    }

    /// Replaces the settings, keeping the current composition.
    pub fn set_config(&mut self, config: Config) {
        self.layouts = config.layouts;
        self.bindings = config.bindings;
        self.toggle_ime = config.toggle_ime;
        self.toggle_ime_label = config.toggle_ime_label;
        self.display_default = config.display_default;
        self.shift_preview = config.shift_preview;
        self.hint = config.hint;
        self.syllable_separator = config.syllable_separator;
        self.learning = config.learning;
        self.punct = config.punct;
        self.mode_indicator = config.mode_indicator;
        self.toggle_indicator = config.toggle_indicator;
        self.toggle_indicator_ms = config.toggle_indicator_ms;
        self.use_sanmi_dict = config.sanmi_dict;
        self.emoji_kana = config.emoji_kana;
        self.emoji_shortcode = config.emoji_shortcode;
        self.en_completion = config.en_completion;
        self.popup_cache.borrow_mut().take();
        self.sc_sel = None;
        self.smart_mode_bias = config.smart_mode_bias;
        self.space_cjk_to_en = config.space_cjk_to_en;
        self.space_en_to_cjk = config.space_en_to_cjk;
        self.hint_cache.borrow_mut().take();
    }

    /// Whether `ev` is a `[keys] toggle_ime` key (turns the IME on or off).
    /// The text service checks this before anything else, and while the
    /// IME is off it is the only key it looks at.
    pub fn is_toggle_ime(&self, ev: &KeyEvent) -> bool {
        self.toggle_ime.iter().any(|spec| spec.matches(ev))
    }

    /// The first `toggle_ime` key, as written in the settings.
    pub fn toggle_ime_label(&self) -> Option<&str> {
        self.toggle_ime_label.as_deref()
    }

    pub fn layouts(&self) -> &Layouts {
        &self.layouts
    }

    pub fn composition(&self) -> &Composition {
        &self.comp
    }

    /// Whether the taskbar mode icon follows the conversion language
    /// (`[taskbar] mode_indicator`).
    pub fn mode_indicator(&self) -> bool {
        self.mode_indicator
    }

    /// Whether turning the IME on or off shows the balloon by the caret
    /// (`[ui] toggle_indicator`).
    pub fn toggle_indicator(&self) -> bool {
        self.toggle_indicator
    }

    /// How long the balloon of the on/off toggle stays (`[ui]
    /// toggle_indicator_ms`): milliseconds, or 0 or less for "until the
    /// next key".
    pub fn toggle_indicator_ms(&self) -> i64 {
        self.toggle_indicator_ms
    }

    /// The language of the conversion in progress (none unless converting).
    pub fn conversion_language(&self) -> Option<Language> {
        self.conv.as_ref().map(|c| c.language)
    }

    /// The language the last key converted in: the conversion in progress,
    /// or English when Space just committed the keys as English. `None`:
    /// the key used no language (the mode stays as it was).
    pub fn language_used(&self) -> Option<Language> {
        self.conversion_language().or(self.used_lang)
    }

    /// The language converted in last (the taskbar mode), which smart
    /// conversion (Space) leans towards.
    pub fn last_mode(&self) -> Language {
        self.mode
    }

    /// Sets the language converted in last, e.g. from another thread or
    /// the previous session (the taskbar mode is shared by every app).
    pub fn set_last_mode(&mut self, mode: Language) {
        self.mode = mode;
    }

    pub fn is_composing(&self) -> bool {
        !self.comp.is_empty() || !self.reg.is_empty()
    }

    /// Whether a registration (Ctrl+R) is in progress.
    pub fn is_registering(&self) -> bool {
        !self.reg.is_empty()
    }

    /// Drops the composition (e.g. when the application ended it),
    /// including any registration in progress.
    pub fn reset(&mut self) {
        self.clear_input();
        self.reg.clear();
    }

    /// Forgets what sanmi last committed: the document may have changed
    /// under it (arrow keys, Enter as a newline, Backspace, typing by the
    /// application, a focus or context change). The spaces between English
    /// and Japanese / Chinese depend on it.
    pub fn forget_context(&mut self) {
        self.prev_tail = None;
        self.owed_space = false;
    }

    /// The text just before the caret ends with: the registration's word
    /// so far, else the last commit.
    fn tail_char(&self) -> Option<char> {
        match self.reg.last() {
            Some(r) => r.word.chars().last(),
            None => self.prev_tail,
        }
    }

    /// `text` (committed by a step) with the spaces between English and
    /// Japanese / Chinese. `english_conversion`: it is what an English
    /// conversion showed; `owed`: a space was owed before this word (see
    /// `owed_space`).
    fn spaced(&self, text: String, english_conversion: bool, owed: bool) -> String {
        let Some(first) = text.chars().next() else {
            return text;
        };
        let word = !is_cjk(first) && (first.is_alphanumeric() || matches!(first, '(' | '[' | '{'));
        let lead = if owed {
            // The space after English; Japanese / Chinese goes without.
            !is_cjk(first)
        } else {
            english_conversion
                && self.space_cjk_to_en
                && word
                && self.tail_char().is_some_and(is_cjk)
        };
        if lead {
            format!(" {text}")
        } else {
            text
        }
    }

    /// Drops the keys and conversion being typed (inside a registration:
    /// only the word's current piece).
    fn clear_input(&mut self) {
        self.comp.clear();
        self.sc_sel = None;
        self.conv = None;
        self.last_lang = None;
    }

    /// The text to leave in the document when the composition is ended
    /// from outside (focus loss, the application): what is shown, or
    /// during a registration what was shown before Ctrl+R (the
    /// registration line itself never reaches the document).
    pub fn final_text(&self) -> String {
        match self.reg.first() {
            Some(r) => r.fallback.clone(),
            None => self.display(),
        }
    }

    /// `[登録] reading：word` for the innermost registration (more brackets
    /// when nested, like SKK).
    fn registration_prefix(&self) -> Option<String> {
        let r = self.reg.last()?;
        let depth = self.reg.len();
        let tag = match r.lang {
            Language::Japanese => "",
            Language::Chinese => " 中",
            Language::English => " 英",
        };
        Some(format!(
            "{}登録{tag}{} {}：{}",
            "[".repeat(depth),
            "]".repeat(depth),
            r.shown,
            r.word
        ))
    }

    /// Every language's view of the current raw keys.
    pub fn views(&self) -> Views {
        self.views_of(self.comp.raw())
    }

    /// Every language's view of `raw`.
    fn views_of(&self, raw: &[char]) -> Views {
        let jkeys = self.layouts.japanese.keymap.apply(raw);
        let japanese = match &self.layouts.japanese.table {
            Some(t) => t.convert_ex(&jkeys, false, self.syllable_separator),
            None => KanaView {
                pieces: jkeys.chars().map(crate::kana::KanaPiece::Literal).collect(),
            },
        };
        Views {
            japanese_keys: jkeys,
            japanese,
            chinese: self.layouts.chinese.keymap.apply(raw),
            english: self.layouts.english.keymap.apply(raw),
        }
    }

    /// The text shown in the composition: the conversion while converting,
    /// otherwise the keys as typed (or the kana reading, see
    /// `display_default`). Hints are separate ([`hints`](Self::hints)).
    pub fn display(&self) -> String {
        self.preview_text(false)
    }

    /// Which floating hints are shown.
    pub fn hint_mode(&self) -> HintMode {
        self.hint
    }

    fn view_text(&self, mode: DisplayMode) -> String {
        match mode {
            DisplayMode::Raw => self.views().english,
            DisplayMode::Kana => self.views().japanese.to_string(),
        }
    }

    /// Conversion candidates for the current keys.
    pub fn candidates(&self) -> Vec<String> {
        let view = self.views().japanese;
        crate::convert::candidates(
            self.dict.as_deref(),
            &view,
            self.layouts.japanese.table.as_ref(),
            CANDIDATE_LIMIT,
        )
    }

    /// The phrases of the active conversion, for display.
    pub fn segment_view(&self) -> Option<Vec<SegmentView>> {
        if let Some(c) = self.conv.as_ref() {
            let prefix = self.registration_prefix().map(|text| SegmentView {
                text,
                focused: false,
            });
            return Some(
                prefix
                    .into_iter()
                    .chain(c.segments.iter().enumerate().map(|(i, s)| SegmentView {
                        text: s.current().to_string(),
                        focused: i == c.focus,
                    }))
                    .collect(),
            );
        }
        // A `:name` listed: what comes before it, then the name (or the
        // emoji picked) as the focused phrase.
        if let Some(colon) = self.popup().map(|p| p.start) {
            let prefix = self.sc_prefix(colon);
            let focused = match self.sc_selected() {
                Some(e) => e,
                None => self.views_of(&self.comp.raw()[colon..]).english,
            };
            let mut out = Vec::new();
            if !prefix.is_empty() {
                out.push(SegmentView {
                    text: prefix,
                    focused: false,
                });
            }
            out.push(SegmentView {
                text: focused,
                focused: true,
            });
            return Some(out);
        }
        // Registration with an inner composition: the word after `：` is
        // the buffer; the part still being typed is underlined.
        if !self.reg.is_empty() && !self.comp.is_empty() {
            let prefix = self.registration_prefix().unwrap_or_default();
            return Some(vec![
                SegmentView {
                    text: prefix,
                    focused: false,
                },
                SegmentView {
                    text: self.view_text(self.mode(false)),
                    focused: true,
                },
            ]);
        }
        None
    }

    /// The `:name` being typed, if the keys end in one (see
    /// [`emoji::tail_of`]): the position of its colon and the name so far.
    /// Not while converting or registering, nor with `[emoji] shortcode`
    /// off.
    fn sc_tail(&self) -> Option<(usize, String)> {
        if !self.emoji_shortcode || self.conv.is_some() || !self.reg.is_empty() {
            return None;
        }
        emoji::tail_of(self.comp.raw())
    }

    /// The list shown in the candidate window while typing, if any: the
    /// emoji of a `:name` (first), or the English words that start with the
    /// word being typed ([`completion`]).
    fn popup(&self) -> Option<Arc<Popup>> {
        if self.conv.is_some() || !self.reg.is_empty() || self.comp.is_empty() {
            return None;
        }
        let key = self.popup_key();
        if let Some((k, p)) = self.popup_cache.borrow().as_ref() {
            if *k == key {
                return p.clone();
            }
        }
        let p = self.compute_popup().map(Arc::new);
        *self.popup_cache.borrow_mut() = Some((key, p.clone()));
        p
    }

    fn popup_key(&self) -> PopupKey {
        PopupKey {
            raw: self.comp.raw().to_vec(),
            snap: self.user_snapshot(),
            en: self.en_dict.clone(),
            sanmi: self.sanmi_en.as_ref().map(|(_, e)| e.clone()),
            private: self.private,
            mode: self.mode,
        }
    }

    fn compute_popup(&self) -> Option<Popup> {
        // A `:name` being typed is the emoji's, listed or not.
        if let Some((colon, name)) = self.sc_tail() {
            if name.chars().count() < emoji::SHORTCODE_MIN_CHARS {
                return None;
            }
            let items: Vec<PopupItem> = emoji::data()
                .by_prefix(&name)
                .into_iter()
                .map(|m| PopupItem {
                    text: m.emoji.to_string(),
                    label: m.emoji.to_string(),
                    shown: format!(":{}:", m.name),
                    learn: None,
                })
                .collect();
            return (!items.is_empty()).then_some(Popup {
                kind: PopupKind::Emoji,
                start: colon,
                items,
            });
        }
        self.completion_popup()
    }

    /// The English word completion list (see [`completion`]). Not in
    /// password fields, nor while the taskbar mode is Chinese (pinyin is
    /// typed there), nor for keys that read as kana under the Japanese
    /// table in use.
    fn completion_popup(&self) -> Option<Popup> {
        if !self.en_completion || self.private || self.mode == Language::Chinese {
            return None;
        }
        let raw = self.comp.raw();
        let english: Vec<char> = self.views_of(raw).english.chars().collect();
        if english.len() != raw.len() {
            return None;
        }
        // The word: the letters (and `'`) at the end of the keys, after
        // anything that is not a letter or digit.
        let mut start = english.len();
        while start > 0 && (english[start - 1].is_ascii_alphabetic() || english[start - 1] == '\'')
        {
            start -= 1;
        }
        while start < english.len() && english[start] == '\'' {
            start += 1;
        }
        if start > 0 && english[start - 1].is_ascii_digit() {
            return None;
        }
        let word: String = english[start..].iter().collect();
        if !completion::is_word_prefix(&word) {
            return None;
        }
        // Romaji (or gogyo, ...) that becomes kana is Japanese being typed.
        let kana = self.kana_text_of(&raw[start..]);
        if !kana.chars().any(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        let snap = self.user_snapshot();
        let items: Vec<PopupItem> = completion::matches(
            &word,
            self.en_dict.as_deref(),
            snap.as_deref().map(|s| &s.completion),
            self.sanmi_english(),
        )
        .into_iter()
        .map(|m| PopupItem {
            text: m.shown.clone(),
            label: String::new(),
            shown: m.shown.clone(),
            learn: Some(m.surface),
        })
        .collect();
        (!items.is_empty()).then_some(Popup {
            kind: PopupKind::Words,
            start,
            items,
        })
    }

    /// Whether a list (`:name` emoji or English words) is shown.
    fn sc_active(&self) -> bool {
        self.popup().is_some()
    }

    /// The text of the item picked from the list, if any.
    fn sc_selected(&self) -> Option<String> {
        let i = self.sc_sel?;
        self.popup()?.items.get(i).map(|m| m.text.clone())
    }

    /// The picked item with the position where its word starts.
    fn sc_pick(&self) -> Option<(usize, String)> {
        let p = self.popup()?;
        let text = p.items.get(self.sc_sel?)?.text.clone();
        Some((p.start, text))
    }

    /// What was typed before the word, as the composition shows it.
    fn sc_prefix(&self, colon: usize) -> String {
        let before = &self.comp.raw()[..colon];
        match self.mode(false) {
            DisplayMode::Raw => self.views_of(before).english,
            DisplayMode::Kana => self.views_of(before).japanese.to_string(),
        }
    }

    /// What replacing the word with `item` commits: the text before it
    /// (finished, like Enter would) and the item.
    fn sc_text(&self, colon: usize, item: &str) -> String {
        let before = &self.comp.raw()[..colon];
        let head = match self.mode(false) {
            DisplayMode::Raw => self.views_of(before).english,
            DisplayMode::Kana => self.kana_text_of(before),
        };
        head + item
    }

    /// The composition text while a list is shown: the text before the
    /// word, then the word as typed or the item picked.
    fn sc_display(&self) -> Option<String> {
        let p = self.popup()?;
        let tail = match self.sc_selected() {
            Some(e) => e,
            None => self.views_of(&self.comp.raw()[p.start..]).english,
        };
        Some(self.sc_prefix(p.start) + &tail)
    }

    /// The candidate window of the list.
    fn sc_page(&self) -> Option<CandidatePage> {
        let p = self.popup()?;
        let size = self.page_size();
        let page = self.sc_sel.map_or(0, |i| i / size);
        let items = p
            .items
            .iter()
            .skip(page * size)
            .take(size)
            .map(|m| (m.label.clone(), m.shown.clone()))
            .collect();
        Some(CandidatePage {
            items,
            selected: self.sc_sel.map(|i| i - page * size),
            page,
            pages: p.items.len().div_ceil(size),
        })
    }

    /// A character typed while a `:name` is being typed. `Some`: it was
    /// dealt with here.
    ///
    /// - With an emoji picked: `:` confirms it, a name character goes on
    ///   with the name (the pick is dropped), anything else commits it and
    ///   starts a new composition with that character.
    /// - Otherwise a closing `:` after a complete name (`:heart:`) commits
    ///   that emoji; any other character, or a `:` after a name that is not
    ///   one, is typed as usual.
    fn shortcode_key(&mut self, c: char) -> Option<Response> {
        if let (Some(p), Some(i)) = (self.popup(), self.sc_sel) {
            if let Some(item) = p.items.get(i) {
                let goes_on = match p.kind {
                    PopupKind::Emoji => is_name_char(c),
                    PopupKind::Words => c.is_ascii_alphabetic() || c == '\'',
                };
                if goes_on {
                    self.sc_sel = None;
                    return None;
                }
                self.learn_now();
                let text = self.sc_text(p.start, &item.text);
                self.clear_input();
                if c == ':' && p.kind == PopupKind::Emoji {
                    return Some(Response::Commit { text });
                }
                self.comp.push(c);
                return Some(Response::CommitAndUpdate {
                    text,
                    display: self.display(),
                });
            }
        }
        let (colon, name) = self.sc_tail()?;
        if c == ':' {
            if let Some(emoji) = emoji::data().exact(&name) {
                let text = self.sc_text(colon, emoji);
                self.clear_input();
                return Some(Response::Commit { text });
            }
        }
        None
    }

    /// The keys that move through (or leave) the `:name` list; `None` for
    /// everything else, and when no list is shown.
    fn shortcode_action(&mut self, action: Action) -> Option<Response> {
        let n = self.popup().map_or(0, |p| p.items.len());
        if n == 0 {
            return None;
        }
        let size = self.page_size();
        match action {
            Action::NextCandidate => {
                self.sc_sel = Some(self.sc_sel.map_or(0, |i| (i + 1) % n));
            }
            Action::PrevCandidate => {
                self.sc_sel = Some(self.sc_sel.map_or(n - 1, |i| (i + n - 1) % n));
            }
            Action::NextPage | Action::PrevPage => {
                let pages = n.div_ceil(size);
                let page = self.sc_sel.map_or(0, |i| i / size);
                let page = if action == Action::NextPage {
                    (page + 1) % pages
                } else {
                    (page + pages - 1) % pages
                };
                self.sc_sel = Some(page * size);
            }
            // Back to the typed name first, like leaving a conversion.
            Action::Backspace | Action::Cancel if self.sc_sel.is_some() => {
                self.sc_sel = None;
            }
            _ => return None,
        }
        Some(self.update())
    }

    /// Candidates per page (the number of `select_candidate` keys).
    fn page_size(&self) -> usize {
        self.bindings.select_labels().len().max(1)
    }

    /// The candidate window contents while converting.
    pub fn candidate_page(&self) -> Option<CandidatePage> {
        let Some(c) = self.conv.as_ref() else {
            return self.sc_page();
        };
        let seg = c.focused();
        let size = self.page_size();
        let labels = self.bindings.select_labels();
        let page = seg.index / size;
        let pages = seg.candidates.len().div_ceil(size);
        let items = seg
            .candidates
            .iter()
            .enumerate()
            .skip(page * size)
            .take(size)
            .map(|(i, cand)| {
                let label = labels.get(i - page * size).cloned().unwrap_or_default();
                (label, cand.clone())
            })
            .collect();
        Some(CandidatePage {
            items,
            selected: Some(seg.index - page * size),
            page,
            pages,
        })
    }

    /// Whether holding Shift changes what is shown (`shift_preview` is not
    /// `off`).
    pub fn shift_preview(&self) -> bool {
        self.shift_preview != ShiftPreview::Off
    }

    /// The display mode (without the Shift preview).
    fn mode(&self, _shift_held: bool) -> DisplayMode {
        self.display_default
    }

    /// The Shift preview in effect: only while Shift is held, with the
    /// setting on, and typing plainly (a conversion, or a list in the
    /// candidate window, keeps what it shows).
    fn active_shift_preview(&self, shift_held: bool) -> Option<ShiftPreview> {
        (shift_held
            && self.shift_preview != ShiftPreview::Off
            && self.conv.is_none()
            && !self.comp.is_empty()
            && !self.sc_active())
        .then_some(self.shift_preview)
    }

    /// The first candidate Space would give for the current keys (smart
    /// conversion, in the current mode), as text, without changing state.
    /// English is the first candidate of the Ctrl+E conversion, which is
    /// always the keys as typed (spelling corrections follow it).
    fn smart_preview(&self) -> String {
        let converted = match self.smart_language() {
            Language::Japanese => self.japanese_conversion().map(|c| c.text()),
            Language::Chinese => self.chinese_conversion().map(|c| c.text()),
            Language::English => None,
        };
        converted.unwrap_or_else(|| self.views().english)
    }

    /// The text of the unconverted composition while Shift is (or is not)
    /// held: what the composition shows, and what finishing it commits.
    /// `finish` resolves the kana's pending tail (what is committed).
    fn shown_text(&self, shift_held: bool, finish: bool) -> String {
        let kana = |finish: bool| {
            if finish {
                self.kana_text()
            } else {
                self.views().japanese.to_string()
            }
        };
        match self.active_shift_preview(shift_held) {
            Some(ShiftPreview::Convert) => self.smart_preview(),
            Some(ShiftPreview::Raw) => self.views().english,
            Some(ShiftPreview::Kana) => kana(finish),
            _ => match self.display_default {
                DisplayMode::Raw => self.views().english,
                DisplayMode::Kana => kana(finish),
            },
        }
    }

    /// Text to show in the composition. While Shift is held (and
    /// `shift_preview` is on) the other view is shown: the kana reading by
    /// default. A conversion is always shown as converted. Does not change
    /// engine state.
    pub fn preview_text(&self, shift_held: bool) -> String {
        let inner = match &self.conv {
            Some(c) => c.text(),
            None => self
                .sc_display()
                .unwrap_or_else(|| self.shown_text(shift_held, false)),
        };
        match self.registration_prefix() {
            Some(p) => p + &inner,
            None => inner,
        }
    }

    /// Floating hints for the unconverted composition. Empty while
    /// converting, when nothing is composed, or with `hint = "off"`. A side
    /// equal to the typed keys (or to what is already shown) is omitted.
    pub fn hints(&self, shift_held: bool) -> Hints {
        if self.hint == HintMode::Off || self.comp.is_empty() {
            return Hints::default();
        }
        if self.conv.is_some() {
            return self.registration_hint();
        }
        if self.sc_active() {
            return Hints::default();
        }
        let shown = self.preview_text(shift_held);
        let parts = self.hint_parts();
        let keep = |s: Option<String>| s.filter(|s| *s != shown);
        let (above, below) = match self.hint {
            HintMode::Off => (None, None),
            HintMode::JaZh => (parts.zh, parts.ja),
            HintMode::Ja => (None, parts.ja),
            HintMode::Zh => (parts.zh, None),
            HintMode::Kana => (None, parts.kana),
        };
        Hints {
            above: keep(above),
            below: keep(below),
        }
    }

    /// While converting: "Ctrl+R で登録" above the composition when the
    /// dictionaries have nothing for it (Japanese: only kana; Chinese: only
    /// the letters).
    fn registration_hint(&self) -> Hints {
        let Some(c) = self.conv.as_ref() else {
            return Hints::default();
        };
        let Some(key) = self
            .bindings
            .entries()
            .iter()
            .find(|(_, a)| *a == Action::Register)
            .map(|(k, _)| k.to_string())
        else {
            return Hints::default();
        };
        let plain = |s: &str| match c.language {
            Language::Japanese => s.chars().all(|ch| {
                ch.is_ascii()
                    || ('\u{3040}'..='\u{30ff}').contains(&ch)
                    || ('\u{ff61}'..='\u{ff9f}').contains(&ch)
            }),
            Language::Chinese => s.is_ascii(),
            Language::English => false,
        };
        let nothing = c
            .segments
            .iter()
            .all(|seg| seg.candidates.iter().all(|x| plain(x)));
        if !nothing {
            return Hints::default();
        }
        Hints {
            above: Some(format!("{key} で登録")),
            below: None,
        }
    }

    fn hint_parts(&self) -> HintCache {
        let dict_gen = self.user_dict_generation();
        let learned = self.learned_stamp();
        if self.comp.raw().len() > HINT_MAX_KEYS {
            return HintCache {
                raw: self.comp.raw().to_vec(),
                dict_gen,
                learned,
                ja: None,
                zh: None,
                kana: None,
            };
        }
        if let Some(c) = self.hint_cache.borrow().as_ref() {
            if c.raw == self.comp.raw() && c.dict_gen == dict_gen && c.learned == learned {
                return c.clone();
            }
        }
        let views = self.views();
        let raw = views.english.as_str();
        let useful = |s: String| {
            if s.is_empty() || s == raw {
                None
            } else {
                Some(s)
            }
        };
        let kana = useful(views.japanese.to_string());
        let want_ja = matches!(self.hint, HintMode::JaZh | HintMode::Ja);
        let want_zh = matches!(self.hint, HintMode::JaZh | HintMode::Zh);
        let ja = if want_ja {
            useful(self.first_japanese_candidate().unwrap_or_default())
        } else {
            None
        };
        let zh = if want_zh {
            useful(self.first_chinese_candidate().unwrap_or_default())
        } else {
            None
        };
        let c = HintCache {
            raw: self.comp.raw().to_vec(),
            dict_gen,
            learned,
            ja,
            zh,
            kana,
        };
        *self.hint_cache.borrow_mut() = Some(c.clone());
        c
    }

    /// The first candidate Ctrl+J would produce for the current keys.
    /// A digit run's first candidate is the digits themselves, which
    /// `useful` would drop; the positional numeral is shown instead.
    fn first_japanese_candidate(&self) -> Option<String> {
        let typed = self.views().japanese.to_string();
        let c = self.japanese_conversion()?;
        if numerals::is_digit_run(&typed) {
            c.segments
                .first()?
                .candidates
                .iter()
                .find(|s| *s != &typed)
                .cloned()
        } else {
            Some(c.text())
        }
    }

    /// The first candidate Ctrl+K would produce for the current keys.
    /// A digit run's first candidate is the digits themselves, which
    /// `useful` would drop; the positional numeral is shown instead.
    fn first_chinese_candidate(&self) -> Option<String> {
        let pinyin = self.views().chinese;
        if pinyin.is_empty() {
            return None;
        }
        let c = self.chinese_conversion()?;
        if numerals::is_digit_run(&pinyin) {
            c.segments
                .first()?
                .candidates
                .iter()
                .find(|s| *s != &pinyin)
                .cloned()
        } else {
            let text = c.text();
            (text != pinyin).then_some(text)
        }
    }

    /// The text that ends up in the document when the composition is
    /// finished as shown (Enter, Space, focus loss): the conversion, the raw
    /// keys, or the kana reading with its pending tail resolved.
    pub fn finish_text(&self, shift_held: bool) -> String {
        if let Some((colon, item)) = self.sc_pick() {
            return self.sc_text(colon, &item);
        }
        match &self.conv {
            Some(c) => c.text(),
            None => self.shown_text(shift_held, true),
        }
    }

    /// The Japanese reading with its pending tail resolved.
    pub fn kana_text(&self) -> String {
        self.kana_text_of(self.comp.raw())
    }

    /// [`kana_text`](Self::kana_text) of `raw`.
    fn kana_text_of(&self, raw: &[char]) -> String {
        let jkeys = self.layouts.japanese.keymap.apply(raw);
        match &self.layouts.japanese.table {
            Some(t) => t
                .convert_ex(&jkeys, true, self.syllable_separator)
                .to_string(),
            None => jkeys,
        }
    }

    /// Classifies a key without changing state. Must agree with
    /// [`handle_key`](Self::handle_key) on whether the key is consumed.
    pub fn test_key(&self, ev: &KeyEvent) -> bool {
        // A registration eats every key: nothing may edit the document
        // around it.
        !self.reg.is_empty() || self.classify(ev).is_some()
    }

    fn classify(&self, ev: &KeyEvent) -> Option<Step> {
        if let (Some(c), Key::Char(k)) = (self.conv.as_ref(), ev.key) {
            // After `hello` + Space the next character ends the word. Even
            // the number keys: they would pick a candidate otherwise.
            if c.by_space
                && c.language == Language::English
                && !ev.mods.has_command()
                && is_input_char(k)
            {
                return Some(Step::AfterSpaceEnglish(k));
            }
        }
        if self.is_composing() {
            let converting = self.conv.is_some();
            // While a `:name` is listed, only the keys that move through
            // the list work as in a conversion; the others (the number
            // keys especially: `:100:`) keep typing.
            let listing = !converting && self.sc_active();
            let mut bound = false;
            for a in self.bindings.lookup_all(ev) {
                if converting || !a.needs_conversion() || (listing && a.moves_selection()) {
                    return Some(Step::Action(a));
                }
                bound = true;
            }
            // A chord bound to a conversion-only action (Ctrl+N/P) does
            // nothing before converting, and must not reach the
            // application while composing either.
            if bound && ev.mods.has_command() {
                return Some(Step::Ignore);
            }
        }
        // With nothing typed, Space (smart conversion too) belongs to the
        // application: it types its own space.
        if ev.mods.has_command() {
            return None;
        }
        match ev.key {
            Key::Char(c) if is_input_char(c) => Some(Step::Insert(c)),
            // Unbound Space (and Shift+Space always): finish what is
            // shown, then type ' '.
            Key::Space if self.is_composing() => Some(Step::Space(ev.mods.shift)),
            // Unbound Alt keys always belong to the application (menus,
            // AltGr and user shortcuts).
            Key::LAlt | Key::RAlt => None,
            // While composing, swallow other plain keys so they do not move
            // the caret out of the composition.
            _ if self.is_composing() => Some(Step::Ignore),
            _ => None,
        }
    }

    /// Feeds a key press.
    pub fn handle_key(&mut self, ev: &KeyEvent) -> Response {
        self.used_lang = None;
        self.shift_key = ev.mods.shift;
        let r = if !self.reg.is_empty() {
            self.registration_key(ev)
        } else if let Some(step) = self.classify(ev) {
            self.run_step(step)
        } else {
            Response::NotHandled
        };
        match &r {
            // The application gets the key and changes the document.
            Response::NotHandled => self.forget_context(),
            Response::Commit { text } | Response::CommitAndUpdate { text, .. } => {
                if let Some(c) = text.chars().last() {
                    self.prev_tail = Some(c);
                }
            }
            _ => {}
        }
        r
    }

    fn run_step(&mut self, step: Step) -> Response {
        let english_conversion = self
            .conv
            .as_ref()
            .is_some_and(|c| c.language == Language::English);
        let owed = std::mem::take(&mut self.owed_space);
        let r = self.run_step_inner(step);
        let r = match r {
            Response::Commit { text } => Response::Commit {
                text: self.spaced(text, english_conversion, owed),
            },
            Response::CommitAndUpdate { text, display } => Response::CommitAndUpdate {
                text: self.spaced(text, english_conversion, owed),
                display,
            },
            other => {
                // Still typing the word the space is owed before.
                self.owed_space |= owed && !self.comp.is_empty();
                other
            }
        };
        if let Some(c) = &self.conv {
            self.mode = c.language;
        }
        if let Some(l) = self.used_lang {
            self.mode = l;
        }
        if self.comp.is_empty() {
            self.last_lang = None;
        } else if let Some(c) = &self.conv {
            self.last_lang = Some(c.language);
        }
        r
    }

    fn run_step_inner(&mut self, step: Step) -> Response {
        match step {
            Step::Insert(c) => {
                if let Some(conv) = self.conv.take() {
                    // Typing while a candidate is selected commits it.
                    self.conv = Some(conv);
                    self.learn_now();
                    let conv = self.conv.take().expect("conversion was just put back");
                    let text = conv.text();
                    self.clear_input();
                    self.comp.push(c);
                    return Response::CommitAndUpdate {
                        text,
                        display: self.display(),
                    };
                }
                if let Some(r) = self.shortcode_key(c) {
                    return r;
                }
                self.comp.push(c);
                self.sc_sel = None;
                self.update()
            }
            Step::Space(shift) => self.space(shift),
            Step::AfterSpaceEnglish(c) => {
                self.learn_now();
                let conv = self.conv.take().expect("a Space-started conversion");
                let mut text = conv.text();
                if self.continues_after_space(c) {
                    if self.space_en_to_cjk {
                        text.push(' ');
                    } else {
                        // Typed later, unless the word turns out Japanese
                        // or Chinese.
                        self.owed_space = true;
                    }
                }
                self.clear_input();
                self.comp.push(c);
                Response::CommitAndUpdate {
                    text,
                    display: self.display(),
                }
            }
            Step::Ignore => self.update(),
            Step::Action(a) => self.act(a),
        }
    }

    /// Whether the key `c` starts another word after an English word that
    /// Space ended: a letter, a digit or an opening bracket (as the English
    /// layout types it) get the space owed; any other symbol (`. , ! ? ; :`,
    /// closing brackets, quotes, `-`, `/`, ...) follows the word directly.
    fn continues_after_space(&self, c: char) -> bool {
        let typed = self.layouts.english.keymap.get(c);
        typed.is_alphanumeric() || matches!(typed, '(' | '[' | '{')
    }

    /// Space as a plain space: finish what is shown, then type ' '.
    fn space(&mut self, shift: bool) -> Response {
        self.learn_now();
        let text = self.finish_text(shift) + " ";
        self.clear_input();
        Response::Commit { text }
    }

    /// Smart conversion (Space): converts the keys as the language they
    /// read best as (see [`crate::smart`]). English (and symbols only)
    /// starts the same conversion as Ctrl+E: the typed spelling first, then
    /// its spelling corrections. Nothing is committed and no space typed
    /// yet: the conversion is marked as started by Space, and the next key
    /// decides (see [`Engine::continues_after_space`]). While converting:
    /// next candidate, the same as [`Action::NextCandidate`] (wraps around
    /// at the end).
    ///
    /// With a `:name` emoji list shown, nothing picked: English commits the
    /// keys as typed followed by a space (an emoji picked is committed with
    /// a space). With an English word list shown: nothing picked is as
    /// without the list; a word picked moves to the next word (Enter
    /// commits it).
    fn smart_convert(&mut self) -> Response {
        if self.comp.is_empty() {
            return self.space(false);
        }
        if self.sc_selected().is_some() {
            if self.popup().is_some_and(|p| p.kind == PopupKind::Words) {
                return self
                    .shortcode_action(Action::NextCandidate)
                    .unwrap_or_else(|| self.update());
            }
            return self.space(false);
        }
        if self.conv.is_some() {
            self.cycle(true);
            return self.update();
        }
        let emoji_listed = self.popup().is_some_and(|p| p.kind == PopupKind::Emoji);
        match self.smart_language() {
            Language::Japanese => {
                self.start_conversion();
            }
            Language::Chinese => {
                self.start_chinese_conversion();
            }
            Language::English if !emoji_listed => {
                self.start_english_conversion();
                if let Some(c) = self.conv.as_mut() {
                    c.by_space = true;
                }
            }
            Language::English => {}
        }
        if self.conv.is_some() {
            return self.update();
        }
        let text = self.views().english + " ";
        self.clear_input();
        self.used_lang = Some(Language::English);
        Response::Commit { text }
    }

    /// The language smart conversion (Space) would convert the current
    /// keys as.
    pub fn smart_language(&self) -> Language {
        crate::smart::classify(&self.smart_features(), self.mode, self.smart_mode_bias)
    }

    /// How each language reads the current keys (see [`crate::smart`]).
    pub fn smart_features(&self) -> crate::smart::Features {
        use crate::smart::{EnFeatures, Features, JaFeatures, ZhFeatures};
        let views = self.views();
        let raw = self.comp.raw_string();
        let kana = self.kana_text();
        let clean = !kana.chars().any(|c| c.is_ascii_alphabetic());
        let ja = self.japanese_conversion().map(|c| {
            match (self.dict.as_deref(), c.lattice.as_ref()) {
                (Some(d), Some(l)) => {
                    let st = l.best_stats(d).unwrap_or_default();
                    JaFeatures {
                        clean,
                        // Punctuation and digits are subtracted in `best_stats`.
                        units: st.units,
                        words: st.words,
                        unknown_units: st.unknown_units,
                        cost: Some(st.cost),
                    }
                }
                _ => JaFeatures {
                    clean,
                    units: c.graph.len(),
                    words: 1,
                    unknown_units: 0,
                    cost: None,
                },
            }
        });
        let zh = self.zh_dict.as_deref().and_then(|d| {
            let c = self.chinese_conversion()?;
            let st = c.zh.as_ref()?.best_stats();
            let letters: String = views
                .chinese
                .chars()
                .map(|c| {
                    if Some(c) == self.syllable_separator || !c.is_ascii_alphabetic() {
                        '\''
                    } else {
                        c.to_ascii_lowercase()
                    }
                })
                .collect();
            Some(ZhFeatures {
                letters: st.letters,
                syllables: crate::smart::full_syllables(&letters, |s| d.is_syllable(s)),
                words: st.words,
                unknown_letters: st.unknown_letters,
                cost: st.cost,
                vowels: letters.chars().filter(|c| "aeiouv".contains(*c)).count(),
            })
        });
        // Only the keys as a whole are a word: `;a` (gogyo は) is not `a`.
        let lower = views.english.to_lowercase();
        let is_word = lower.chars().all(|c| c.is_ascii_lowercase() || c == '\'');
        let registered = self
            .user_snapshot()
            .is_some_and(|s| s.english_words.contains(&lower))
            || self
                .sanmi_english()
                .is_some_and(|e| e.is_registered(&lower));
        let en = EnFeatures {
            letters: raw.chars().filter(|c| c.is_ascii_alphabetic()).count(),
            upper: raw.chars().any(|c| c.is_ascii_uppercase()),
            freq: self
                .en_dict
                .as_deref()
                .filter(|_| is_word)
                .and_then(|d| d.freq(&lower)),
            registered,
        };
        Features { ja, zh, en }
    }

    fn update(&self) -> Response {
        Response::Update {
            display: self.display(),
            // The `:name` list is shown like a conversion (a focused phrase
            // and the candidate window).
            converted: self.conv.is_some() || self.sc_active(),
        }
    }

    fn start_conversion(&mut self) {
        if let Some(conv) = self.japanese_conversion() {
            self.conv = Some(conv);
        }
    }

    /// The conversion Ctrl+J would start for the current keys. Shared with
    /// the floating hint so the two never disagree.
    fn japanese_conversion(&self) -> Option<Conversion> {
        self.japanese_conversion_of(self.comp.raw())
    }

    /// The Japanese conversion of the keys `raw`.
    fn japanese_conversion_of(&self, raw: &[char]) -> Option<Conversion> {
        let view = self.views_of(raw).japanese;
        let graph = InputGraph::new(&view, self.layouts.japanese.table.as_ref());
        if graph.is_empty() {
            return None;
        }
        let dict = self.dict.clone();
        let user = self.user_snapshot();
        let finished: Vec<char> = self.kana_text_of(raw).chars().collect();
        let finished = if finished.len() == graph.len() {
            finished
        } else {
            Vec::new()
        };
        let boundaries = user.as_deref().map(|u| {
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
            u.segmentation.boundaries(&units)
        });
        let lattice = dict.as_deref().map(|d| {
            let l = Lattice::new_with_words(
                d,
                &graph,
                user.as_deref().map(|u| &u.japanese),
                self.ja_extra.as_deref(),
                self.sanmi_dict.as_deref().filter(|_| self.use_sanmi_dict),
            );
            match boundaries {
                Some(b) => l.with_boundaries(b),
                None => l,
            }
        });
        let mut conv = Conversion {
            language: Language::Japanese,
            graph,
            lattice,
            zh: None,
            segments: Vec::new(),
            focus: 0,
            user,
            finished,
            punct: self.punct.clone(),
            raw: raw.to_vec(),
            emoji: self.emoji_kana,
            by_space: false,
        };
        let n = conv.graph.len();
        conv.segments = segment_range(dict.as_deref(), &conv, 0, n);
        (!conv.segments.is_empty()).then_some(conv)
    }

    /// Converts the Chinese view (pinyin) into words, like Japanese phrases:
    /// ←/→ move between them, Shift+←/→ resize, each offers the N best.
    fn start_chinese_conversion(&mut self) {
        if let Some(conv) = self.chinese_conversion() {
            self.conv = Some(conv);
        }
    }

    /// The conversion Ctrl+K would start for the current keys. Shared with
    /// the floating hint so the two never disagree.
    fn chinese_conversion(&self) -> Option<Conversion> {
        self.chinese_conversion_of(self.comp.raw())
    }

    /// The Chinese conversion of the keys `raw`.
    fn chinese_conversion_of(&self, raw: &[char]) -> Option<Conversion> {
        let pinyin = self.views_of(raw).chinese;
        let user = self.user_snapshot();
        let zh = ZhLattice::with_extra(
            self.zh_dict.as_deref(),
            &pinyin,
            self.syllable_separator,
            user.as_deref().map(|u| &u.chinese),
            Some(&self.punct.zh),
            self.sanmi_zh.as_deref().filter(|_| self.use_sanmi_dict),
        )?;
        let graph = InputGraph::new(&KanaView { pieces: Vec::new() }, None);
        let mut conv = Conversion {
            language: Language::Chinese,
            graph,
            lattice: None,
            zh: Some(zh),
            segments: Vec::new(),
            focus: 0,
            user,
            finished: Vec::new(),
            punct: self.punct.clone(),
            raw: raw.to_vec(),
            emoji: false,
            by_space: false,
        };
        conv.segments = zh_segments(&conv, 0, conv.zh.as_ref().map_or(0, |z| z.len()));
        (!conv.segments.is_empty()).then_some(conv)
    }

    /// English: one phrase. The typed spelling is the first candidate (and
    /// the default); spelling corrections, if any, follow.
    fn start_english_conversion(&mut self) {
        let raw = self.views().english;
        if raw.is_empty() {
            return;
        }
        let graph = InputGraph::new(&KanaView { pieces: Vec::new() }, None);
        self.conv = Some(Conversion {
            language: Language::English,
            graph,
            lattice: None,
            zh: None,
            segments: vec![Segment {
                start: 0,
                end: 0,
                candidates: self.english_candidates(&raw),
                index: 0,
                resized: false,
                ..Default::default()
            }],
            focus: 0,
            user: None,
            finished: Vec::new(),
            punct: self.punct.clone(),
            raw: self.comp.raw().to_vec(),
            emoji: false,
            by_space: false,
        });
    }

    /// Ctrl+E candidates: the typed spelling, then its registered words,
    /// then spelling corrections, unless the spelling is itself a
    /// registered word (then it is never corrected).
    fn english_candidates(&self, raw: &str) -> Vec<String> {
        let mut out = crate::en::candidates(self.en_dict.as_deref(), raw, CANDIDATE_LIMIT);
        let snap = self.user_snapshot();
        let sanmi = self.sanmi_english();
        if snap.is_none() && sanmi.is_none() {
            return out;
        }
        let lower = raw.to_lowercase();
        let core = lower.trim_matches(|c: char| !c.is_alphanumeric());
        let user_registered = snap
            .as_ref()
            .is_some_and(|s| s.english_words.contains(&lower) || s.english_words.contains(core));
        let sanmi_registered =
            sanmi.is_some_and(|e| e.is_registered(&lower) || e.is_registered(core));
        if user_registered || sanmi_registered {
            out.truncate(1);
        }
        // The user's registered words first, then sanmi-dict's.
        let mut registered: Vec<String> = snap
            .as_ref()
            .map(|s| {
                s.english
                    .get(&lower)
                    .iter()
                    .map(|w| w.surface.clone())
                    .filter(|w| w != raw)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(e) = sanmi {
            for s in e.surfaces(&lower) {
                if s != raw && !registered.iter().any(|r| r == s) {
                    registered.push(s.to_string());
                }
            }
        }
        out.retain(|c| !registered.contains(c));
        let rest = out.split_off(1.min(out.len()));
        out.extend(registered);
        out.extend(rest);
        out
    }

    /// Makes the whole word one phrase showing `text` (selected among
    /// its candidates). Nothing is committed.
    fn convert_whole(&mut self, text: String) {
        self.conv = None;
        self.start_conversion();
        let dict = self.dict.clone();
        let Some(c) = self.conv.as_mut() else { return };
        let n = c.graph.len();
        c.segments = vec![Segment {
            start: 0,
            end: n,
            candidates: span_candidates(
                dict.as_deref(),
                c.lattice.as_ref(),
                &c.graph,
                0,
                n,
                None,
                CANDIDATE_LIMIT,
            ),
            index: 0,
            resized: false,
            ..Default::default()
        }];
        c.focus = 0;
        select_text(&mut c.segments[0], text);
    }

    /// Katakana conversion: while converting Japanese, the focused phrase
    /// becomes `f(reading)`; otherwise the whole word becomes one phrase
    /// showing `f(kana reading)` (letters with no kana stay as typed). The
    /// text is selected among the phrase's candidates; nothing is committed.
    fn convert_kana(&mut self, f: fn(&str) -> String) {
        if !self.converting_as(Language::Japanese) {
            self.convert_whole(f(&self.kana_text()));
            return;
        }
        self.restore_segment();
        if let Some(c) = self.conv.as_mut() {
            let seg = &c.segments[c.focus];
            let text = f(&c.reading(seg.start, seg.end));
            select_text(&mut c.segments[c.focus], text);
        }
    }

    /// Converts the whole input as `lang`. While already converting all
    /// of it as `lang` (no phrase switched): nothing changes.
    fn convert_all(&mut self, lang: Language) {
        let plain = self
            .conv
            .as_ref()
            .is_some_and(|c| c.language == lang && c.segments.iter().all(|s| s.lang.is_none()));
        if plain {
            return;
        }
        self.conv = None;
        match lang {
            Language::Japanese => self.start_conversion(),
            Language::Chinese => self.start_chinese_conversion(),
            Language::English => self.start_english_conversion(),
        }
    }

    /// While converting: converts the focused phrase alone as `lang`, from
    /// its own typed keys. The conversion (and the input mode) keeps its
    /// language. A phrase that already reads as `lang` stays as it is
    /// (the current candidate too); `lang` being the conversion's own
    /// language brings back the phrase's original candidates.
    fn switch_segment(&mut self, lang: Language) {
        let Some(c) = self.conv.as_ref() else { return };
        let seg = c.focused();
        if seg.language_in(c) == lang {
            return;
        }
        if lang == c.language {
            self.restore_segment();
            return;
        }
        let raw = self.segment_raw(c, c.focus);
        let cands = self.candidates_as(lang, &raw);
        if cands.is_empty() {
            return;
        }
        let Some(c) = self.conv.as_mut() else { return };
        let seg = &mut c.segments[c.focus];
        if seg.base.is_none() {
            seg.base = Some((std::mem::take(&mut seg.candidates), seg.index));
        }
        seg.candidates = cands;
        seg.index = 0;
        seg.lang = Some(lang);
        refresh_punct_closers(c);
    }

    /// Puts the focused phrase back into the conversion's language.
    fn restore_segment(&mut self) {
        let dict = self.dict.clone();
        let english = self
            .conv
            .as_ref()
            .filter(|c| c.language == Language::English)
            .map(|c| self.english_candidates(&self.views_of(&c.raw).english));
        let Some(c) = self.conv.as_mut() else { return };
        let focus = c.focus;
        let seg = &c.segments[focus];
        if seg.lang.is_none() {
            return;
        }
        let (start, end) = (seg.start, seg.end);
        let (cands, index) = match c.segments[focus].base.take() {
            Some(b) => b,
            None => (
                match c.language {
                    Language::English => english.unwrap_or_default(),
                    _ => base_candidates(dict.as_deref(), c, start, end),
                },
                0,
            ),
        };
        if cands.is_empty() {
            return;
        }
        let seg = &mut c.segments[focus];
        seg.index = index.min(cands.len() - 1);
        seg.candidates = cands;
        seg.lang = None;
        refresh_punct_closers(c);
    }

    /// The candidates of the keys `raw` read as `lang` on their own (a
    /// switched phrase): the best conversion first, then the candidates
    /// for the keys as one word.
    fn candidates_as(&self, lang: Language, raw: &[char]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |s: String| {
            if !s.is_empty() && !out.contains(&s) {
                out.push(s);
            }
        };
        match lang {
            Language::English => {
                let english = self.views_of(raw).english;
                if english.is_empty() {
                    return out;
                }
                self.english_candidates(&english).into_iter().for_each(push);
            }
            Language::Chinese => {
                let Some(c) = self.chinese_conversion_of(raw) else {
                    return out;
                };
                push(c.text());
                if let Some(zh) = c.zh.as_ref() {
                    zh.candidates(0, zh.len(), CANDIDATE_LIMIT)
                        .into_iter()
                        .for_each(&mut push);
                }
            }
            Language::Japanese => {
                let Some(c) = self.japanese_conversion_of(raw) else {
                    return out;
                };
                push(c.text());
                let n = c.graph.len();
                span_candidates(
                    self.dict.as_deref(),
                    c.lattice.as_ref(),
                    &c.graph,
                    0,
                    n,
                    None,
                    CANDIDATE_LIMIT,
                )
                .into_iter()
                .for_each(&mut push);
            }
        }
        if lang == Language::Japanese && self.emoji_kana {
            mix_in_emoji(&mut out, &self.kana_text_of(raw));
        }
        out.truncate(CANDIDATE_LIMIT + emoji::READING_MAX);
        out
    }

    /// The raw keystrokes phrase `i` of `c` was typed with (its units
    /// mapped back to the keys; see [`Engine::raw_bounds`]).
    fn segment_raw(&self, c: &Conversion, i: usize) -> Vec<char> {
        let Some(seg) = c.segments.get(i) else {
            return Vec::new();
        };
        if c.language == Language::English {
            return c.raw.clone();
        }
        let b = self.raw_bounds(c);
        let len = c.raw.len();
        let end = b.get(seg.end).copied().unwrap_or(len).min(len);
        let start = b.get(seg.start).copied().unwrap_or(0).min(end);
        c.raw[start..end].to_vec()
    }

    /// For each position of `c` (Japanese input units, Chinese pinyin
    /// letters; `0..=len`), the index of the raw keystroke it starts at.
    /// Always starts at 0, ends at the number of keys and never goes back.
    pub(crate) fn raw_bounds(&self, c: &Conversion) -> Vec<usize> {
        let len = c.raw.len();
        match c.language {
            Language::English => vec![0, len],
            Language::Chinese => {
                // The keymap maps one key to one letter; the lattice drops
                // the separators.
                let pinyin: Vec<char> = self.layouts.chinese.keymap.apply(&c.raw).chars().collect();
                let mut b: Vec<usize> = pinyin
                    .iter()
                    .enumerate()
                    .filter(|(_, &ch)| Some(ch) != self.syllable_separator)
                    .map(|(i, _)| i)
                    .collect();
                b.push(len);
                b
            }
            Language::Japanese => self.japanese_raw_bounds(&c.raw, c.graph.len()),
        }
    }

    /// [`raw_bounds`](Self::raw_bounds) of a Japanese conversion with `n`
    /// units. The kana table is fed one key at a time; the units it has
    /// put out by then end where the keys still waiting (pending) begin:
    /// `kka` is `k` + `ka` (っか), `nka` is `n` + `ka` (んか). Units put
    /// out together (`kya` -> きゃ) end at the same key.
    fn japanese_raw_bounds(&self, raw: &[char], n: usize) -> Vec<usize> {
        use crate::kana::KanaPiece;
        let jkeys: Vec<char> = self.layouts.japanese.keymap.apply(raw).chars().collect();
        let len = jkeys.len();
        let Some(table) = self.layouts.japanese.table.as_ref() else {
            return (0..=n).map(|u| u.min(len)).collect();
        };
        let mut b = vec![0usize; n + 1];
        let mut done = 0;
        for p in 1..=len {
            let prefix: String = jkeys[..p].iter().collect();
            let view = table.convert_ex(&prefix, false, self.syllable_separator);
            let mut out = 0;
            let mut pending = 0;
            for piece in &view.pieces {
                match piece {
                    KanaPiece::Kana(s) => out += s.chars().count(),
                    KanaPiece::Literal(_) => out += 1,
                    KanaPiece::Pending(s) => pending += s.chars().count(),
                }
            }
            let at = p.saturating_sub(pending);
            while done < out.min(n) {
                done += 1;
                b[done] = at.max(b[done - 1]);
            }
        }
        // The pending tail: one unit per key, from the end.
        for u in done + 1..=n {
            b[u] = len.saturating_sub(n - u).max(b[u - 1]).min(len);
        }
        b[n] = len;
        b
    }

    fn converting_as(&self, lang: Language) -> bool {
        self.conv.as_ref().is_some_and(|c| c.language == lang)
    }

    /// Forgets what was learned for the selected candidate of the focused
    /// phrase (its reading and surface) and, when the conversion has several
    /// phrases, for the whole conversion (a phrase learned as one). Only
    /// learned entries go: dictionary words, the user dictionary and learned
    /// phrase boundaries stay. The file is updated right away. The
    /// conversion is then rebuilt without them (the phrases the user sized
    /// are kept while the split stays the same). Returns whether anything
    /// was forgotten.
    pub fn forget_candidate(&mut self) -> bool {
        let (Some(learner), Some(c)) = (self.learner.clone(), self.conv.as_ref()) else {
            return false;
        };
        let lang = c.language;
        if !crate::learn::learns(lang) {
            return false;
        }
        let seg = c.focused();
        if seg.lang.is_some() {
            return false;
        }
        let mut targets: Vec<(String, String)> = Vec::new();
        if let Some(r) = c.learn_reading(seg.start, seg.end) {
            targets.push((r, seg.current().to_string()));
        }
        if c.segments.len() > 1 {
            let end = c.segments.last().map_or(0, |s| s.end);
            if let Some(r) = c.learn_reading(0, end) {
                targets.push((r, c.text()));
            }
        }
        let mut forgot = false;
        {
            let mut l = learner.lock().unwrap_or_else(|e| e.into_inner());
            for (reading, surface) in &targets {
                forgot |= l.forget(lang, reading, surface);
            }
        }
        if !forgot {
            return false;
        }
        self.hint_cache.borrow_mut().take();
        self.rebuild_conversion();
        true
    }

    /// Rebuilds the conversion from the current learned words, keeping the
    /// focus, the phrase sizes and the selected candidates where the new
    /// conversion splits the input the same way.
    fn rebuild_conversion(&mut self) {
        let Some(old) = self.conv.take() else { return };
        let fresh = match old.language {
            Language::Japanese => self.japanese_conversion(),
            Language::Chinese => self.chinese_conversion(),
            Language::English => None,
        };
        let Some(mut fresh) = fresh else {
            self.conv = Some(old);
            return;
        };
        let same_split = old.segments.len() == fresh.segments.len()
            && old
                .segments
                .iter()
                .zip(&fresh.segments)
                .all(|(a, b)| a.start == b.start && a.end == b.end);
        let focus_start = old.focused().start;
        if same_split {
            fresh.focus = old.focus;
            for (f, o) in fresh.segments.iter_mut().zip(&old.segments) {
                if o.lang.is_some() {
                    // A switched phrase stays as it was.
                    *f = o.clone();
                    continue;
                }
                f.resized = o.resized;
                // Keep the selection of the phrases that were not touched.
                if o.index != 0 && f.candidates.get(o.index) == o.candidates.get(o.index) {
                    f.index = o.index;
                }
            }
        } else {
            fresh.focus = fresh
                .segments
                .iter()
                .rposition(|s| s.start <= focus_start)
                .unwrap_or(0);
        }
        // The focused phrase starts again from its best candidate.
        if let Some(s) = fresh
            .segments
            .get_mut(fresh.focus)
            .filter(|s| s.lang.is_none())
        {
            s.index = 0;
        }
        refresh_punct_closers(&mut fresh);
        self.conv = Some(fresh);
    }

    fn cycle(&mut self, forward: bool) {
        if let Some(c) = self.conv.as_mut() {
            let seg = &mut c.segments[c.focus];
            let n = seg.candidates.len();
            seg.index = if forward {
                (seg.index + 1) % n
            } else {
                (seg.index + n - 1) % n
            };
            mirror_opener(c);
            refresh_punct_closers(c);
        }
    }

    fn turn_page(&mut self, forward: bool) {
        let size = self.page_size();
        if let Some(c) = self.conv.as_mut() {
            let seg = &mut c.segments[c.focus];
            let pages = seg.candidates.len().div_ceil(size);
            let page = seg.index / size;
            let page = if forward {
                (page + 1) % pages
            } else {
                (page + pages - 1) % pages
            };
            seg.index = page * size;
        }
    }

    /// [`resize`](Self::resize); a phrase switched to another language
    /// stays in it, read again from the keys of its new size.
    fn resize_keeping_language(&mut self, longer: bool) {
        let span = |e: &Self| {
            e.conv
                .as_ref()
                .map(|c| (c.focused().start, c.focused().end))
        };
        let switched = self.conv.as_ref().and_then(|c| c.focused().lang);
        let before = span(self);
        self.resize(longer);
        if let Some(lang) = switched {
            if span(self) != before {
                self.switch_segment(lang);
            }
        }
    }

    /// Changes the end of the focused phrase by one unit and re-splits the
    /// rest of the input.
    fn resize(&mut self, longer: bool) {
        let dict = self.dict.clone();
        let Some(c) = self.conv.as_mut() else { return };
        if let Some(zh) = c.zh.as_ref() {
            let seg = &c.segments[c.focus];
            let (start, end) = (seg.start, seg.end);
            let Some(new_end) = zh.resized_end(start, end, longer) else {
                return;
            };
            // The focused phrase is exactly `start..new_end`, even if its
            // best conversion would be several words.
            let mut focused = Segment {
                start,
                end: new_end,
                candidates: zh.candidates(start, new_end, CANDIDATE_LIMIT),
                index: 0,
                resized: false,
                ..Default::default()
            };
            let surface = focused.candidates.first().cloned().unwrap_or_default();
            let before = c.segments[..c.focus].to_vec();
            decorate_punct_candidates(
                c,
                start,
                new_end,
                &surface,
                &before,
                &mut focused.candidates,
            );
            c.promote(&mut focused);
            let mut segments = vec![focused];
            segments.extend(zh_segments(
                c,
                new_end,
                c.zh.as_ref().map_or(0, |z| z.len()),
            ));
            c.segments.truncate(c.focus);
            c.segments.extend(segments);
            refresh_punct_closers(c);
            return;
        }
        if c.language != Language::Japanese {
            return;
        }
        let n = c.graph.len();
        let seg = &c.segments[c.focus];
        let (start, end) = (seg.start, seg.end);
        let new_end = if longer {
            if end >= n {
                return;
            }
            end + 1
        } else {
            if end <= start + 1 {
                return;
            }
            end - 1
        };
        let mut focused = Segment {
            start,
            end: new_end,
            candidates: span_candidates(
                dict.as_deref(),
                c.lattice.as_ref(),
                &c.graph,
                start,
                new_end,
                None,
                CANDIDATE_LIMIT,
            ),
            index: 0,
            resized: true,
            ..Default::default()
        };
        let surface = focused.candidates.first().cloned().unwrap_or_default();
        let before = c.segments[..c.focus].to_vec();
        decorate_punct_candidates(
            c,
            start,
            new_end,
            &surface,
            &before,
            &mut focused.candidates,
        );
        c.promote(&mut focused);
        add_emoji(c, &mut focused);
        let rest = segment_range(dict.as_deref(), c, new_end, n);
        c.segments.truncate(c.focus);
        c.segments.push(focused);
        c.segments.extend(rest);
        refresh_punct_closers(c);
    }

    fn select(&mut self, pos: usize) -> Response {
        let size = self.page_size();
        let Some(c) = self.conv.as_mut() else {
            return self.update();
        };
        let seg = &mut c.segments[c.focus];
        let i = (seg.index / size) * size + pos;
        if i >= seg.candidates.len() {
            return self.update();
        }
        seg.index = i;
        mirror_opener(c);
        refresh_punct_closers(c);
        if c.focus + 1 < c.segments.len() {
            c.focus += 1;
            self.update()
        } else {
            self.act(Action::Commit)
        }
    }

    fn act(&mut self, action: Action) -> Response {
        let converting = self.conv.is_some();
        if !converting {
            if let Some(r) = self.shortcode_action(action) {
                return r;
            }
        }
        match action {
            Action::ConvertJapanese | Action::ConvertChinese | Action::ConvertEnglish
                if converting =>
            {
                let lang = match action {
                    Action::ConvertJapanese => Language::Japanese,
                    Action::ConvertChinese => Language::Chinese,
                    _ => Language::English,
                };
                self.switch_segment(lang);
                self.update()
            }
            Action::ConvertEnglish | Action::ConvertEnglishAll => {
                self.convert_all(Language::English);
                self.update()
            }
            Action::ConvertChinese | Action::ConvertChineseAll => {
                self.convert_all(Language::Chinese);
                self.update()
            }
            Action::ConvertJapaneseAll => {
                self.convert_all(Language::Japanese);
                self.update()
            }
            Action::ConvertJapanese | Action::NextCandidate => {
                if converting {
                    self.cycle(true);
                } else {
                    self.start_conversion();
                }
                self.update()
            }
            Action::PrevCandidate => {
                if converting {
                    self.cycle(false);
                } else {
                    self.start_conversion();
                    self.cycle(false);
                }
                self.update()
            }
            Action::FocusNext | Action::FocusPrev => {
                if let Some(c) = self.conv.as_mut() {
                    let n = c.segments.len();
                    c.focus = if action == Action::FocusNext {
                        (c.focus + 1).min(n - 1)
                    } else {
                        c.focus.saturating_sub(1)
                    };
                }
                self.update()
            }
            Action::ExtendSegment => {
                self.resize_keeping_language(true);
                self.update()
            }
            Action::ShrinkSegment => {
                self.resize_keeping_language(false);
                self.update()
            }
            Action::SelectCandidate(pos) => self.select(pos as usize),
            Action::ForgetCandidate => {
                self.forget_candidate();
                self.update()
            }
            Action::NextPage | Action::PrevPage => {
                self.turn_page(action == Action::NextPage);
                self.update()
            }
            Action::ConvertKatakana => {
                self.convert_kana(to_katakana);
                self.update()
            }
            Action::ConvertHalfwidthKatakana => {
                self.convert_kana(to_halfwidth_katakana);
                self.update()
            }
            Action::ConvertHiragana => {
                // The kana reading of the raw keys (whole composition),
                // never the converted surface. Does not commit.
                let text = self.kana_text();
                self.convert_whole(text);
                self.update()
            }
            Action::Commit => {
                self.learn_now();
                let text = self.finish_text(self.shift_key);
                self.clear_input();
                Response::Commit { text }
            }
            Action::CommitEnglish => {
                let text = self.views().english;
                self.clear_input();
                Response::Commit { text }
            }
            Action::Register => self.start_registration(),
            Action::SmartConvert => self.smart_convert(),
            Action::Backspace | Action::Cancel if converting => {
                self.conv = None;
                self.update()
            }
            Action::Backspace => {
                self.comp.pop();
                self.sc_sel = None;
                if self.comp.is_empty() {
                    Response::Cancel
                } else {
                    self.update()
                }
            }
            Action::Cancel => {
                self.clear_input();
                Response::Cancel
            }
        }
    }

    /// Ctrl+R: starts registering the composition's reading in the language
    /// of its last conversion (Japanese if none). The composition is kept
    /// and comes back on Escape.
    fn start_registration(&mut self) -> Response {
        if self.comp.is_empty() {
            return self.update();
        }
        let lang = self
            .conv
            .as_ref()
            .map(|c| c.language)
            .or(self.last_lang)
            .unwrap_or(Language::Japanese);
        let views = self.views();
        let sep = self.syllable_separator;
        let (reading, shown) = match lang {
            Language::Japanese => {
                let k: String = self
                    .kana_text()
                    .chars()
                    .filter(|c| Some(*c) != sep)
                    .collect();
                (k.clone(), k)
            }
            Language::Chinese => (
                crate::userdict::normalize_reading(lang, &views.chinese),
                views.chinese.clone(),
            ),
            Language::English => (views.english.clone(), views.english.clone()),
        };
        if reading.is_empty() {
            return self.update();
        }
        let fallback = match self.reg.first() {
            Some(r) => r.fallback.clone(),
            None => self.display(),
        };
        // English: start from the spelling itself (Enter right away
        // registers it as a word that is never corrected).
        let word = if lang == Language::English {
            reading.clone()
        } else {
            String::new()
        };
        self.reg.push(Registration {
            lang,
            reading,
            shown,
            word,
            saved_comp: std::mem::take(&mut self.comp),
            saved_conv: self.conv.take(),
            saved_last_lang: self.last_lang.take(),
            fallback,
        });
        self.update()
    }

    fn current_registration(&mut self) -> &mut Registration {
        self.reg.last_mut().expect("registering")
    }

    /// A key during a registration. Every key is eaten; what the word's
    /// pieces commit is added to the word instead of the document.
    fn registration_key(&mut self, ev: &KeyEvent) -> Response {
        let step = self.classify(ev).unwrap_or(Step::Ignore);
        let typing = !self.comp.is_empty();
        match step {
            Step::Action(Action::Commit) => {
                if typing {
                    // Confirm the inner composition into the word and stay
                    // in registration (SKK: Enter on a conversion is not
                    // the Enter that registers the word).
                    self.learn_now();
                    let english = self
                        .conv
                        .as_ref()
                        .is_some_and(|c| c.language == Language::English);
                    let text = self.finish_text(self.shift_key);
                    let text = self.spaced(text, english, false);
                    self.current_registration().word.push_str(&text);
                    self.clear_input();
                    return self.update();
                }
                return self.finish_registration();
            }
            Step::Action(Action::CommitEnglish) => {
                // Shift+Enter only confirms the inner English into the
                // word; it never registers.
                if typing {
                    let text = self.views().english;
                    self.current_registration().word.push_str(&text);
                    self.clear_input();
                }
                return self.update();
            }
            Step::Action(Action::Cancel) => return self.cancel_registration(),
            Step::Action(Action::Backspace) if !typing => {
                self.current_registration().word.pop();
                return self.update();
            }
            _ => {}
        }
        match self.run_step(step) {
            Response::Commit { text } | Response::CommitAndUpdate { text, .. } => {
                self.current_registration().word.push_str(&text);
            }
            _ => {}
        }
        self.update()
    }

    /// Enter with nothing being typed: registers the word and commits
    /// it (into the outer registration's word when nested). An empty
    /// word cancels.
    fn finish_registration(&mut self) -> Response {
        let word = self.current_registration().word.clone();
        if word.trim().is_empty() {
            return self.cancel_registration();
        }
        let r = self.reg.pop().expect("registering");
        if let Some(d) = self.user_dict.as_ref() {
            d.lock()
                .unwrap_or_else(|e| e.into_inner())
                .register(r.lang, &r.reading, &word);
        }
        self.hint_cache.borrow_mut().take();
        self.clear_input();
        match self.reg.last_mut() {
            Some(outer) => {
                outer.word.push_str(&word);
                self.update()
            }
            None => Response::Commit { text: word },
        }
    }

    /// Escape: back to the composition as it was before Ctrl+R.
    fn cancel_registration(&mut self) -> Response {
        let r = self.reg.pop().expect("registering");
        self.comp = r.saved_comp;
        self.conv = r.saved_conv;
        self.last_lang = r.saved_last_lang;
        self.update()
    }
}

/// Selects `text` among the segment's candidates, adding it if missing.
fn select_text(seg: &mut Segment, text: String) {
    match seg.candidates.iter().position(|c| *c == text) {
        Some(i) => seg.index = i,
        None => {
            seg.candidates.push(text);
            seg.index = seg.candidates.len() - 1;
        }
    }
}

fn is_digit_unit(g: &InputGraph, i: usize) -> bool {
    g.units
        .get(i)
        .is_some_and(|u| u.text.len() == 1 && u.text.as_bytes()[0].is_ascii_digit())
}

/// True when `,` or `.` sits next to an ASCII digit (`3.14`, `1,000`).
/// Those marks stay as the conversion already wrote them.
fn punct_next_to_digit(c: &Conversion, start: usize, end: usize) -> bool {
    if end != start + 1 {
        return false;
    }
    match c.language {
        Language::Chinese => {
            let Some(zh) = c.zh.as_ref() else {
                return false;
            };
            let prev = start > 0
                && zh
                    .input_char(start - 1)
                    .is_some_and(|ch| ch.is_ascii_digit());
            let next = zh.input_char(end).is_some_and(|ch| ch.is_ascii_digit());
            prev || next
        }
        Language::Japanese => {
            let prev = start > 0 && is_digit_unit(&c.graph, start - 1);
            let next = is_digit_unit(&c.graph, end);
            prev || next
        }
        Language::English => false,
    }
}

/// Keeps each ASCII-digit run as its own phrase, even when the lattice
/// merged it with neighbouring unknown units.
fn split_digit_spans(
    g: &InputGraph,
    spans: Vec<(usize, usize, Option<String>)>,
) -> Vec<(usize, usize, Option<String>)> {
    let mut out = Vec::new();
    for (s, e, first) in spans {
        let parts = numerals::split_digit_runs(s, e, |i| is_digit_unit(g, i));
        if parts.len() == 1 {
            out.push((s, e, first));
        } else {
            out.extend(parts.into_iter().map(|(a, b)| (a, b, None)));
        }
    }
    out
}

fn split_zh_digit_spans(
    zh: &crate::zh::ZhLattice,
    start: usize,
    end: usize,
    first: Option<String>,
) -> Vec<(usize, usize, Option<String>)> {
    let parts = numerals::split_digit_runs(start, end, |i| {
        zh.input_char(i).is_some_and(|c| c.is_ascii_digit())
    });
    if parts.len() == 1 {
        vec![(start, end, first)]
    } else {
        parts.into_iter().map(|(a, b)| (a, b, None)).collect()
    }
}

/// The punctuation key a phrase was typed as, if we offer typographic
/// alternatives for it.
fn punct_typed_key(c: &Conversion, start: usize, end: usize, surface: &str) -> Option<char> {
    if c.language == Language::Chinese {
        if end == start + 1 {
            if let Some(ch) = c.zh.as_ref().and_then(|z| z.input_char(start)) {
                return punct::typed_punct_key(&ch.to_string(), &c.punct.zh)
                    .or_else(|| punct::typed_punct_key(surface, &c.punct.zh));
            }
        }
        return punct::typed_punct_key(surface, &c.punct.zh);
    }
    if c.language == Language::Japanese {
        if end == start + 1 {
            if let Some(u) = c.graph.units.get(start) {
                if let Some(k) = punct::typed_punct_key(&u.text, &c.punct.ja) {
                    return Some(k);
                }
            }
        }
        return punct::typed_punct_key(surface, &c.punct.ja);
    }
    None
}

fn punct_map(c: &Conversion) -> Option<&crate::punct::PunctMap> {
    match c.language {
        Language::Japanese => Some(&c.punct.ja),
        Language::Chinese => Some(&c.punct.zh),
        Language::English => None,
    }
}

/// The symbol key of segment `i` if what the user picks for it is learned:
/// one typed symbol, not a closing bracket (it follows its opener) and not
/// a quote that closes one.
fn learnable_symbol_key(c: &Conversion, i: usize) -> Option<char> {
    let seg = c.segments.get(i)?;
    if seg.end != seg.start + 1 {
        return None;
    }
    let typed = punct_typed_key(c, seg.start, seg.end, seg.current())?;
    (punct::is_learnable_symbol(typed) && preferred_closer(c, &c.segments[..i], typed).is_none())
        .then_some(typed)
}

/// A closer matching an already chosen opener of the same typed pair, if
/// any. Quotes pair too: after a chosen `“` the next `"` offers `”` first.
fn preferred_closer(c: &Conversion, before: &[Segment], typed: char) -> Option<String> {
    if punct::is_quote_key(typed) {
        // The nearest earlier quote of this kind: an opener is closed.
        for seg in before.iter().rev() {
            let cur = seg.current();
            if punct_typed_key(c, seg.start, seg.end, cur) == Some(typed) {
                return match cur {
                    "“" => Some("”".to_string()),
                    "‘" => Some("’".to_string()),
                    // Half-width and full-width ASCII quotes are the same
                    // mark at both ends.
                    "\"" | "'" | "＂" | "＇" => Some(cur.to_string()),
                    _ => None,
                };
            }
        }
        return None;
    }
    if !punct::is_closer_key(typed) {
        return None;
    }
    let open = before.get(matching_opener(c, before, typed)?)?.current();
    punct::paired_closer(open).map(str::to_string)
}

/// The phrase among `before` holding the opener that a closer typed as
/// `typed` right after them closes, nesting aware: in `[[a]b]` the last
/// `]` closes the first `[`. Brackets of other kinds do not get in the
/// way. Phrases switched to another language are not brackets.
fn matching_opener(c: &Conversion, before: &[Segment], typed: char) -> Option<usize> {
    let family = punct::bracket_family(typed)?;
    let mut open: Vec<(usize, char)> = Vec::new();
    for (j, seg) in before.iter().enumerate() {
        if seg.lang.is_some() || seg.candidates.is_empty() {
            continue;
        }
        let Some(k) = punct_typed_key(c, seg.start, seg.end, seg.current()) else {
            continue;
        };
        let Some(f) = punct::bracket_family(k) else {
            continue;
        };
        if punct::is_opener_key(k) {
            open.push((j, f));
        } else if let Some(pos) = open.iter().rposition(|&(_, g)| g == f) {
            open.remove(pos);
        }
    }
    open.iter()
        .rev()
        .find(|&&(_, f)| f == family)
        .map(|&(j, _)| j)
}

/// After the user picked a closing bracket for the focused phrase, its
/// opener takes the matching kind (`」` picked: `「`).
fn mirror_opener(c: &mut Conversion) {
    let i = c.focus;
    let Some(seg) = c.segments.get(i) else { return };
    if seg.lang.is_some() || seg.index == 0 {
        return;
    }
    let close = seg.current().to_string();
    let Some(typed) = punct_typed_key(c, seg.start, seg.end, &close) else {
        return;
    };
    if !punct::is_closer_key(typed) {
        return;
    }
    let Some(open) = punct::paired_opener(&close) else {
        return;
    };
    let Some(j) = matching_opener(c, &c.segments[..i], typed) else {
        return;
    };
    if c.segments[j].current() != open {
        select_text(&mut c.segments[j], open.to_string());
    }
}

fn decorate_punct_candidates(
    c: &Conversion,
    start: usize,
    end: usize,
    surface: &str,
    before: &[Segment],
    cands: &mut Vec<String>,
) {
    let Some(typed) = punct_typed_key(c, start, end, surface) else {
        return;
    };
    // Decimal points and numeric commas stay as typed / as the lattice
    // already converted them. Offering 句読点 candidates would put the
    // configured `。` in front of a preserved `.` (`12.3` → `12。3`).
    if matches!(typed, ',' | '.') && punct_next_to_digit(c, start, end) {
        return;
    }
    // Only single punctuation phrases (one typographic mark).
    let mark = if surface.chars().count() == 1 {
        surface
    } else if let Some(first) = cands.first() {
        if first.chars().count() == 1 && punct::is_punct_surface(first) {
            first.as_str()
        } else {
            return;
        }
    } else {
        return;
    };
    if !punct::is_punct_surface(mark) {
        return;
    }
    let Some(map) = punct_map(c) else {
        return;
    };
    let alts = punct::conversion_alternatives(c.language, map, typed);
    let preferred = preferred_closer(c, before, typed);
    punct::merge_conversion_candidates(cands, &alts, preferred.as_deref());
    // What the user chose for this symbol before comes first. A closer
    // follows its opener instead (the mirror above), and so does a quote
    // that closes one.
    if preferred.is_none() && punct::is_learnable_symbol(typed) {
        if let Some(user) = c.user_words() {
            user.promote(&punct::symbol_reading(typed), cands);
        }
    }
}

fn refresh_punct_closers(c: &mut Conversion) {
    let n = c.segments.len();
    for i in 0..n {
        if c.segments[i].lang.is_some() {
            continue;
        }
        let start = c.segments[i].start;
        let end = c.segments[i].end;
        let current = c.segments[i].current().to_string();
        let Some(typed) = punct_typed_key(c, start, end, &current) else {
            continue;
        };
        if !punct::is_closer_key(typed) && !punct::is_quote_key(typed) {
            continue;
        }
        let before = c.segments[..i].to_vec();
        // A picked closer that already pairs with its opener keeps its
        // list as it is, so cycling it goes through every kind.
        if c.segments[i].index != 0
            && preferred_closer(c, &before, typed).as_deref() == Some(current.as_str())
        {
            continue;
        }
        let mut cands = c.segments[i].candidates.clone();
        decorate_punct_candidates(c, start, end, &current, &before, &mut cands);
        // A closer follows its opener (a picked one too: picking a closer
        // changes the opener, see `mirror_opener`). Without an opener, a
        // picked closer stays.
        let pairs = preferred_closer(c, &before, typed).is_some();
        let pos = if c.segments[i].index == 0 || pairs {
            0
        } else {
            cands.iter().position(|s| *s == current).unwrap_or(0)
        };
        c.segments[i].candidates = cands;
        c.segments[i].index = pos;
    }
}

/// The candidates of units `start..end` as one phrase in the conversion's
/// language (Japanese or Chinese), the way Shift+←/→ makes them.
fn base_candidates(
    dict: Option<&Dictionary>,
    c: &Conversion,
    start: usize,
    end: usize,
) -> Vec<String> {
    let mut seg = Segment {
        start,
        end,
        ..Default::default()
    };
    seg.candidates = match c.zh.as_ref() {
        Some(zh) => zh.candidates(start, end, CANDIDATE_LIMIT),
        None => span_candidates(
            dict,
            c.lattice.as_ref(),
            &c.graph,
            start,
            end,
            None,
            CANDIDATE_LIMIT,
        ),
    };
    let surface = seg.candidates.first().cloned().unwrap_or_default();
    let before = c
        .segments
        .iter()
        .take_while(|s| s.end <= start)
        .cloned()
        .collect::<Vec<_>>();
    decorate_punct_candidates(c, start, end, &surface, &before, &mut seg.candidates);
    c.promote(&mut seg);
    add_emoji(c, &mut seg);
    seg.candidates
}

/// Where the emoji of a reading start among its candidates (0-based): after
/// the first four, so the usual conversion keeps the first page's top and
/// an emoji is never the first candidate. With fewer candidates, they
/// follow all of them.
const EMOJI_AT: usize = 4;

/// Mixes the emoji read `reading` into `candidates` (see [`EMOJI_AT`]).
/// Nothing is added to an empty list: the first candidate is never an emoji.
fn mix_in_emoji(candidates: &mut Vec<String>, reading: &str) {
    if candidates.is_empty() {
        return;
    }
    let found: Vec<String> = emoji::data()
        .for_reading(reading)
        .into_iter()
        .filter(|e| !candidates.iter().any(|c| c == e))
        .map(str::to_string)
        .collect();
    let at = EMOJI_AT.min(candidates.len());
    candidates.splice(at..at, found);
}

/// [`mix_in_emoji`] for a Japanese phrase `seg` of `c` (`[emoji] kana`).
fn add_emoji(c: &Conversion, seg: &mut Segment) {
    if !c.emoji || c.language != Language::Japanese {
        return;
    }
    if let Some(reading) = c.learn_reading(seg.start, seg.end) {
        mix_in_emoji(&mut seg.candidates, &reading);
    }
}

/// Splits units `start..end` into phrases with their candidates. Without a
/// dictionary the range is one phrase offering kana.
fn segment_range(
    dict: Option<&Dictionary>,
    c: &Conversion,
    start: usize,
    end: usize,
) -> Vec<Segment> {
    if start >= end {
        return Vec::new();
    }
    let phrases = match (dict, c.lattice.as_ref()) {
        (Some(d), Some(l)) => l.phrases(d, start, end),
        _ => Vec::new(),
    };
    let spans: Vec<(usize, usize, Option<String>)> = if phrases.is_empty() {
        vec![(start, end, None)]
    } else {
        phrases
            .into_iter()
            .map(|p| (p.start, p.end, Some(p.text)))
            .collect()
    };
    let spans = split_digit_spans(&c.graph, spans);
    let mut out = Vec::new();
    for (s, e, first) in spans {
        let mut cands = span_candidates(
            dict,
            c.lattice.as_ref(),
            &c.graph,
            s,
            e,
            first.as_deref(),
            CANDIDATE_LIMIT,
        );
        let surface = first
            .clone()
            .or_else(|| cands.first().cloned())
            .unwrap_or_default();
        decorate_punct_candidates(c, s, e, &surface, &out, &mut cands);
        let mut seg = Segment {
            start: s,
            end: e,
            candidates: cands,
            index: 0,
            resized: false,
            ..Default::default()
        };
        c.promote(&mut seg);
        add_emoji(c, &mut seg);
        if !seg.candidates.is_empty() {
            out.push(seg);
        }
    }
    out
}

/// Splits pinyin letters `start..end` into words with their candidates.
/// Candidates for a Chinese phrase, with the best-path surface first.
/// Scoring the span alone can pick a different word (a cheaper unigram
/// that loses once a neighbour's bigram is considered).
fn zh_span_candidates(
    zh: &crate::zh::ZhLattice,
    start: usize,
    end: usize,
    first: Option<&str>,
    limit: usize,
) -> Vec<String> {
    let mut out = zh.candidates(start, end, limit);
    if let Some(f) = first.filter(|s| !s.is_empty()) {
        out.retain(|c| c != f);
        out.insert(0, f.to_string());
        if limit > 0 && out.len() > limit {
            out.truncate(limit);
        }
    }
    out
}

fn zh_segments(c: &Conversion, start: usize, end: usize) -> Vec<Segment> {
    let Some(zh) = c.zh.as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (s, e, first) in zh
        .phrases(start, end)
        .into_iter()
        .flat_map(|(s, e, first)| split_zh_digit_spans(zh, s, e, Some(first)))
    {
        let mut cands = zh_span_candidates(zh, s, e, first.as_deref(), CANDIDATE_LIMIT);
        let surface = first
            .clone()
            .or_else(|| cands.first().cloned())
            .unwrap_or_default();
        decorate_punct_candidates(c, s, e, &surface, &out, &mut cands);
        let mut seg = Segment {
            start: s,
            end: e,
            candidates: cands,
            index: 0,
            resized: false,
            ..Default::default()
        };
        c.promote(&mut seg);
        if !seg.candidates.is_empty() {
            out.push(seg);
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Insert(char),
    /// Space; `true` if Shift is held.
    Space(bool),
    /// The key after a Space-started English conversion: the word is
    /// committed (with a space if the key starts another word), then the
    /// key is typed.
    AfterSpaceEnglish(char),
    Ignore,
    Action(Action),
}

/// Characters that start or extend a composition: printable ASCII except
/// space.
fn is_input_char(c: char) -> bool {
    c.is_ascii_graphic()
}

#[cfg(test)]
pub(crate) fn is_cjk_for_tests(c: char) -> bool {
    is_cjk(c)
}

/// Whether `c` is Japanese or Chinese text (kana, kanji / hanzi, bopomofo,
/// halfwidth katakana, the iteration and ideographic zero marks): the
/// characters English is separated from by a space. CJK punctuation and
/// brackets are not.
fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3041}'..='\u{3096}'   // hiragana
        | '\u{309D}'..='\u{309F}'
        | '\u{30A1}'..='\u{30FA}' // katakana (with the long vowel mark)
        | '\u{30FC}'..='\u{30FF}'
        | '\u{31F0}'..='\u{31FF}' // katakana extensions
        | '\u{3105}'..='\u{312F}' // bopomofo
        | '\u{3005}'..='\u{3007}' // 々 〆 〇
        | '\u{3400}'..='\u{4DBF}' // CJK extension A
        | '\u{4E00}'..='\u{9FFF}' // CJK unified ideographs
        | '\u{F900}'..='\u{FAFF}' // compatibility ideographs
        | '\u{FF66}'..='\u{FF9F}' // halfwidth katakana
        | '\u{20000}'..='\u{3134F}' // CJK extensions B and later
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Modifiers;
    use std::path::Path;

    /// An engine that shows the kana reading while typing.
    /// Kana display with the gogyo table (the tests below type gogyo keys).
    fn kana() -> Engine {
        Engine::new(
            Config::from_toml_str(
                "display_default = \"kana\"\n[layout.japanese]\ntable = \"builtin:gogyo\"\n",
                Path::new("."),
            )
            .unwrap(),
        )
    }

    /// The default engine (standard romaji) with the gogyo table.
    fn gogyo_default() -> Engine {
        let mut e = Engine::default();
        e.set_config(
            Config::from_toml_str(
                "[layout.japanese]\ntable = \"builtin:gogyo\"\n",
                Path::new("."),
            )
            .unwrap(),
        );
        e
    }

    fn typed(e: &mut Engine, s: &str) -> Response {
        let mut last = Response::NotHandled;
        for c in s.chars() {
            last = e.handle_key(&KeyEvent::ch(c));
        }
        last
    }

    fn update(s: &str) -> Response {
        Response::Update {
            display: s.to_string(),
            converted: false,
        }
    }

    fn converted(s: &str) -> Response {
        Response::Update {
            display: s.to_string(),
            converted: true,
        }
    }

    #[test]
    fn type_and_commit_gogyo() {
        let mut e = kana();
        assert_eq!(typed(&mut e, "ha"), update("か"));
        assert_eq!(typed(&mut e, "l"), update("かl"));
        assert_eq!(typed(&mut e, "a"), update("かな"));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "かな".into()
            }
        );
        assert!(!e.is_composing());
    }

    #[test]
    fn commit_resolves_pending() {
        let mut e = kana();
        typed(&mut e, "hq");
        assert_eq!(e.display(), "hq");
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "きゃ".into()
            }
        );
    }

    #[test]
    fn backspace_removes_last_keystroke() {
        let mut e = kana();
        typed(&mut e, "hah");
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Backspace)), update("か"));
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Backspace)), update("h"));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Backspace)),
            Response::Cancel
        );
        // Not composing: Backspace goes to the app.
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Backspace)),
            Response::NotHandled
        );
    }

    #[test]
    fn escape_cancels() {
        let mut e = Engine::default();
        typed(&mut e, "ha");
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Escape)),
            Response::Cancel
        );
        assert!(!e.is_composing());
    }

    #[test]
    fn commit_english_still_commits_raw_english_when_bound() {
        let cfg = Config::from_toml_str(
            "[keys]\ncommit_english = [\"Shift+Enter\"]\n",
            Path::new("."),
        )
        .unwrap();
        let mut e = Engine::new(cfg);
        typed(&mut e, "hello");
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Enter, Modifiers::shift())),
            Response::Commit {
                text: "hello".into()
            }
        );
    }

    #[test]
    fn shift_preview_is_display_only() {
        // Raw keys; with shift_preview = "kana" Shift held shows the kana
        // reading.
        let mut e = gogyo_default();
        e.set_config(
            Config::from_toml_str(
                "shift_preview = \"kana\"\n[layout.japanese]\ntable = \"builtin:gogyo\"\n",
                Path::new("."),
            )
            .unwrap(),
        );
        typed(&mut e, "ha");
        assert_eq!(e.display(), "ha");
        assert_eq!(e.preview_text(false), "ha");
        assert_eq!(e.preview_text(true), "か");
        assert_eq!(e.composition().raw_string(), "ha");
        assert_eq!(e.display(), "ha");
        // Space with Shift held finishes what is shown: the kana.
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
            Response::Commit {
                text: "か ".into()
            }
        );
        // display_default = "kana" with shift_preview = "raw" is the reverse.
        let cfg = Config::from_toml_str(
            "display_default = \"kana\"\nshift_preview = \"raw\"\n[layout.japanese]\ntable = \"builtin:gogyo\"\n",
            Path::new("."),
        )
        .unwrap();
        let mut k = Engine::new(cfg);
        typed(&mut k, "ha");
        assert_eq!(k.display(), "か");
        assert_eq!(k.preview_text(true), "ha");
        typed(&mut e, "ha");

        let cfg = Config::from_toml_str(
            "shift_preview_raw = false\n[layout.japanese]\ntable = \"builtin:gogyo\"\n",
            Path::new("."),
        )
        .unwrap();
        e.set_config(cfg);
        assert_eq!(e.preview_text(true), "ha");
        assert!(!e.shift_preview());
    }

    #[test]
    fn raw_keys_survive_for_all_languages() {
        let mut e = gogyo_default();
        typed(&mut e, "nihao");
        let v = e.views();
        assert_eq!(e.composition().raw_string(), "nihao");
        assert_eq!(v.chinese, "nihao");
        assert_eq!(v.english, "nihao");
        assert_eq!(v.japanese_keys, "nihao");
        // gogyo reads the same keys differently.
        assert_eq!(
            v.japanese.to_string(),
            KanaTable::gogyo().convert("nihao").to_string()
        );
    }

    use crate::kana::KanaTable;

    #[test]
    fn per_language_keymaps_apply_to_same_raw_keys() {
        let cfg = Config::from_toml_str(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n\
             [layout.japanese.remap]\nq = \"k\"\n\
             [layout.chinese.remap]\nq = \"x\"\n",
            Path::new("."),
        )
        .unwrap();
        let mut e = Engine::new(cfg);
        typed(&mut e, "qa");
        let v = e.views();
        assert_eq!(v.japanese.to_string(), "か");
        assert_eq!(v.chinese, "xa");
        assert_eq!(v.english, "qa");
    }

    #[test]
    fn standard_romaji_engine() {
        let cfg = Config::from_toml_str(
            "display_default = \"kana\"\n[layout.japanese]\ntable = \"builtin:romaji\"\n",
            Path::new("."),
        )
        .unwrap();
        let mut e = Engine::new(cfg);
        typed(&mut e, "nihongo");
        assert_eq!(e.display(), "にほんご");
        typed(&mut e, "n");
        assert_eq!(e.display(), "にほんごn");
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "にほんごん".into()
            }
        );
    }

    #[test]
    fn keys_outside_composition_pass_through() {
        let mut e = Engine::default();
        for k in [Key::Space, Key::Enter, Key::Left, Key::Escape] {
            assert!(!e.test_key(&KeyEvent::plain(k)));
            assert_eq!(e.handle_key(&KeyEvent::plain(k)), Response::NotHandled);
        }
        let mut ctrl = Modifiers::NONE;
        ctrl.ctrl = true;
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Char('c'), ctrl)),
            Response::NotHandled
        );
    }

    fn with_fixture() -> Engine {
        let mut e = gogyo_default();
        e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        e
    }

    #[test]
    fn ctrl_j_converts_and_again_changes_nothing() {
        let mut e = with_fixture();
        typed(&mut e, "hal"); // かl -> 仮名
        assert_eq!(e.handle_key(&ctrl('j')), converted("仮名"));
        let n = e.conversion().unwrap().candidates().len();
        assert!(n >= 2);
        // Already Japanese: Ctrl+J keeps the candidate (0.13.1).
        assert_eq!(e.handle_key(&ctrl('j')), converted("仮名"));
        e.handle_key(&KeyEvent::plain(Key::Down));
        let second = e.conversion().unwrap().candidates()[1].clone();
        assert_ne!(second, "仮名");
        assert_eq!(e.handle_key(&ctrl('j')), converted(&second));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: second.clone()
            }
        );
        assert!(!e.is_composing());
    }

    #[test]
    fn shift_preview_while_converting_keeps_conversion() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        e.handle_key(&ctrl('j'));
        assert_eq!(e.display(), "仮名");
        assert_eq!(e.preview_text(true), e.display());
        // Preview is display-only: the selected candidate is unchanged.
        assert_eq!(e.display(), "仮名");
        assert!(e.conversion().is_some());
        // Up is the previous candidate.
        let n = e.conversion().unwrap().candidates().len();
        assert!(n >= 2);
        let last = e.conversion().unwrap().candidates()[n - 1].clone();
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Up)), converted(&last));
        assert_eq!(e.display(), last);
        assert_eq!(e.preview_text(true), e.display());
        assert_eq!(e.preview_text(false), last);
    }

    #[test]
    fn ctrl_j_converts_japanese() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        assert_eq!(e.handle_key(&ctrl('j')), converted("仮名"));
    }

    #[test]
    fn escape_and_backspace_leave_conversion() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        e.handle_key(&ctrl('j'));
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Escape)), update("hal"));
        e.handle_key(&ctrl('j'));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Backspace)),
            update("hal")
        );
        assert!(e.is_composing());
    }

    #[test]
    fn typing_while_converting_commits() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        e.handle_key(&ctrl('j'));
        assert_eq!(
            e.handle_key(&KeyEvent::ch('h')),
            Response::CommitAndUpdate {
                text: "仮名".into(),
                display: "h".into()
            }
        );
        assert_eq!(e.composition().raw_string(), "h");
    }

    #[test]
    fn conversion_without_dictionary_offers_kana() {
        let mut e = gogyo_default();
        typed(&mut e, "hala");
        assert_eq!(e.handle_key(&ctrl('j')), converted("かな"));
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Down)), converted("カナ"));
    }

    #[test]
    fn test_key_agrees_with_handle_key() {
        let e0 = Engine::default();
        let mut composing = Engine::default();
        typed(&mut composing, "h");
        let mut converting = with_fixture();
        typed(&mut converting, "hal");
        converting.handle_key(&ctrl('j'));
        let events = [
            KeyEvent::ch('a'),
            ctrl('j'),
            KeyEvent::plain(Key::Enter),
            KeyEvent::plain(Key::Tab),
            KeyEvent::new(Key::Enter, Modifiers::shift()),
            KeyEvent::plain(Key::Right),
            KeyEvent::new(Key::Left, Modifiers::shift()),
            KeyEvent::ch('1'),
            KeyEvent::plain(Key::PageDown),
            ctrl('i'),
            ctrl('o'),
            ctrl('e'),
            ctrl('k'),
            ctrl('O'),
        ];
        for base in [e0, composing, converting] {
            for ev in events {
                let mut e = base.clone();
                let tested = e.test_key(&ev);
                let handled = e.handle_key(&ev) != Response::NotHandled;
                assert_eq!(tested, handled, "{ev:?}");
            }
        }
    }

    fn ctrl(c: char) -> KeyEvent {
        let mut m = Modifiers::NONE;
        m.ctrl = true;
        KeyEvent::new(Key::Char(c), m)
    }

    fn ctrl_shift(c: char) -> KeyEvent {
        let mut m = Modifiers::shift();
        m.ctrl = true;
        KeyEvent::new(Key::Char(c.to_ascii_uppercase()), m)
    }

    fn texts(e: &Engine) -> Vec<(String, bool)> {
        e.segment_view()
            .unwrap()
            .into_iter()
            .map(|s| (s.text, s.focused))
            .collect()
    }

    fn sv(v: &[(&str, bool)]) -> Vec<(String, bool)> {
        v.iter().map(|(t, f)| (t.to_string(), *f)).collect()
    }

    fn romaji_fixture() -> Engine {
        let cfg = Config::from_toml_str(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n",
            Path::new("."),
        )
        .unwrap();
        let mut e = Engine::new(cfg);
        e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        e
    }

    #[test]
    fn conversion_splits_into_phrases() {
        let mut e = romaji_fixture();
        typed(&mut e, "kanjinihenkansuru");
        assert_eq!(e.handle_key(&ctrl('j')), converted("漢字に変換する"));
        assert_eq!(
            texts(&e),
            sv(&[("漢字に", true), ("変換", false), ("する", false)])
        );
        // Down (or Space) moves to the next candidate of the focused phrase only.
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Down)),
            converted("感じに変換する")
        );
        // Right moves the focus; Left moves it back (clamped).
        e.handle_key(&KeyEvent::plain(Key::Right));
        assert_eq!(
            texts(&e),
            sv(&[("感じに", false), ("変換", true), ("する", false)])
        );
        e.handle_key(&KeyEvent::plain(Key::Left));
        e.handle_key(&KeyEvent::plain(Key::Left));
        assert_eq!(e.conversion().unwrap().focus, 0);
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "感じに変換する".into()
            }
        );
    }

    #[test]
    fn shift_arrows_resize_focused_phrase() {
        let mut e = romaji_fixture();
        typed(&mut e, "kanjinihenkansuru");
        e.handle_key(&ctrl('j'));
        let shift_left = KeyEvent::new(Key::Left, Modifiers::shift());
        let shift_right = KeyEvent::new(Key::Right, Modifiers::shift());
        // かんじに -> かんじ; the rest is re-split.
        e.handle_key(&shift_left);
        let t = texts(&e);
        assert_eq!(t[0], ("漢字".to_string(), true));
        assert_eq!(e.display(), "漢字に変換する");
        let seg = &e.conversion().unwrap().segments[0];
        assert_eq!((seg.start, seg.end), (0, 3));
        e.handle_key(&shift_right);
        let seg = &e.conversion().unwrap().segments[0];
        assert_eq!((seg.start, seg.end), (0, 4));
        // Cannot shrink below one unit or grow past the end.
        for _ in 0..10 {
            e.handle_key(&shift_left);
        }
        let seg = &e.conversion().unwrap().segments[0];
        assert_eq!((seg.start, seg.end), (0, 1));
        for _ in 0..20 {
            e.handle_key(&shift_right);
        }
        let c = e.conversion().unwrap();
        assert_eq!(c.segments.len(), 1);
        assert_eq!(c.segments[0].end, 10);
    }

    #[test]
    fn number_keys_select_and_advance() {
        let mut e = romaji_fixture();
        typed(&mut e, "kanjinihenkansuru");
        e.handle_key(&ctrl('j'));
        let page = e.candidate_page().unwrap();
        assert_eq!(page.items[0], ("1".to_string(), "漢字に".to_string()));
        assert_eq!(page.selected, Some(0));
        let i = page.items.iter().position(|(_, c)| c == "感じに").unwrap();
        let key = page.items[i].0.chars().next().unwrap();
        e.handle_key(&KeyEvent::ch(key));
        assert_eq!(e.conversion().unwrap().focus, 1);
        assert!(e.display().starts_with("感じに"));
        // Selecting on the last phrase commits everything.
        e.handle_key(&KeyEvent::plain(Key::Right));
        assert_eq!(
            e.handle_key(&KeyEvent::ch('1')),
            Response::Commit {
                text: "感じに変換する".into()
            }
        );
        // Not converting: digits are typed.
        typed(&mut e, "ka");
        assert_eq!(typed(&mut e, "1"), update("ka1"));
        // Not converting: Left/Right are swallowed, not focus moves.
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Right)), update("ka1"));
    }

    #[test]
    fn pages_follow_select_keys() {
        let cfg = Config::from_toml_str(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n[keys]\nselect_candidate = [\"a\", \"s\"]\n",
            Path::new("."),
        )
        .unwrap();
        let mut e = Engine::new(cfg);
        e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        typed(&mut e, "kanji");
        e.handle_key(&ctrl('j'));
        let n = e.conversion().unwrap().candidates().len();
        assert!(n >= 3, "{:?}", e.conversion().unwrap().candidates());
        let p = e.candidate_page().unwrap();
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.items[1].0, "s");
        assert_eq!(p.pages, n.div_ceil(2));
        e.handle_key(&KeyEvent::plain(Key::PageDown));
        let p = e.candidate_page().unwrap();
        assert_eq!((p.page, p.selected), (1, Some(0)));
        e.handle_key(&KeyEvent::plain(Key::PageUp));
        assert_eq!(e.candidate_page().unwrap().page, 0);
    }

    #[test]
    fn ctrl_i_converts_to_katakana() {
        // Whole word; unresolved letters stay as they are. Not committed.
        let mut e = romaji_fixture();
        typed(&mut e, "kanak");
        assert!(e.test_key(&ctrl('i')));
        assert_eq!(e.handle_key(&ctrl('i')), converted("カナk"));
        assert_eq!(enter(&mut e), "カナk");
        // Not composing: Ctrl+I / Ctrl+O go to the app.
        for c in ['i', 'o'] {
            assert!(!e.test_key(&ctrl(c)));
            assert_eq!(e.handle_key(&ctrl(c)), Response::NotHandled);
        }
        // gogyo pending tail is resolved first; typing commits it.
        let mut g = gogyo_default();
        typed(&mut g, "hq");
        assert_eq!(g.handle_key(&ctrl('i')), converted("キャ"));
        assert_eq!(
            g.handle_key(&KeyEvent::ch('h')),
            Response::CommitAndUpdate {
                text: "キャ".into(),
                display: "h".into()
            }
        );
        // While converting: only the focused phrase becomes katakana.
        typed(&mut e, "kanjinihenkansuru");
        e.handle_key(&ctrl('j'));
        e.handle_key(&KeyEvent::plain(Key::Right));
        assert_eq!(e.handle_key(&ctrl('i')), converted("漢字にヘンカンする"));
        assert_eq!(e.handle_key(&ctrl('o')), converted("漢字にﾍﾝｶﾝする"));
        assert_eq!(enter(&mut e), "漢字にﾍﾝｶﾝする");
    }

    #[test]
    fn ctrl_o_converts_to_halfwidth_katakana() {
        let mut e = romaji_fixture();
        typed(&mut e, "gakkou");
        assert_eq!(e.handle_key(&ctrl('o')), converted("ｶﾞｯｺｳ"));
        // From a Chinese/English conversion too.
        e.handle_key(&ctrl('e'));
        assert_eq!(e.handle_key(&ctrl('i')), converted("ガッコウ"));
    }

    #[test]
    fn ctrl_u_converts_to_hiragana_without_committing() {
        let mut e = romaji_fixture();
        typed(&mut e, "kanak");
        assert!(e.test_key(&ctrl('u')));
        // Unresolved letters stay as they are. Like Ctrl+I, nothing is committed.
        assert_eq!(e.handle_key(&ctrl('u')), converted("かなk"));
        assert!(e.is_composing());
        assert_eq!(enter(&mut e), "かなk");
        // Not composing: Ctrl+U goes to the app.
        assert!(!e.test_key(&ctrl('u')));
        assert_eq!(e.handle_key(&ctrl('u')), Response::NotHandled);

        // Trailing incomplete `n` becomes ん.
        typed(&mut e, "kan");
        assert_eq!(e.handle_key(&ctrl('u')), converted("かん"));
        assert_eq!(enter(&mut e), "かん");

        // After a Japanese conversion, the reading of the whole
        // composition is shown, not the kanji surface, and not just
        // the focused phrase. Enter commits; other convert keys still work.
        typed(&mut e, "kanjinihenkansuru");
        e.handle_key(&ctrl('j'));
        e.handle_key(&KeyEvent::plain(Key::Right));
        assert_eq!(e.display(), "漢字に変換する");
        assert_eq!(e.handle_key(&ctrl('u')), converted("かんじにへんかんする"));
        assert_eq!(e.handle_key(&ctrl('i')), converted("カンジニヘンカンスル"));
        assert_eq!(enter(&mut e), "カンジニヘンカンスル");

        // After katakana or Chinese conversion too.
        typed(&mut e, "kanji");
        e.handle_key(&ctrl('i'));
        assert_eq!(e.handle_key(&ctrl('u')), converted("かんじ"));
        assert_eq!(enter(&mut e), "かんじ");
        e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
        typed(&mut e, "nh");
        e.handle_key(&ctrl('k'));
        assert_eq!(e.display(), "你好");
        assert_eq!(e.handle_key(&ctrl('u')), converted("んh"));
        assert_eq!(enter(&mut e), "んh");
    }

    #[test]
    fn ctrl_u_uses_japanese_punctuation_and_remap() {
        let mut e = punct_engine(
            r#"[layout.japanese]
table = "builtin:romaji"
[layout.japanese.remap]
q = "k"
[punctuation.ja]
preset = "comma-maru"
"#,
        );
        typed(&mut e, "qanji,");
        assert_eq!(e.handle_key(&ctrl('u')), converted("かんじ，"));
        assert_eq!(enter(&mut e), "かんじ，");
    }

    #[test]
    fn convert_hiragana_binding_is_configurable() {
        let cfg = Config::from_toml_str(
            r#"[layout.japanese]
table = "builtin:romaji"
[keys]
convert_hiragana = ["F8"]
"#,
            Path::new("."),
        )
        .unwrap();
        let mut e = Engine::new(cfg);
        typed(&mut e, "ka");
        assert!(!e.test_key(&ctrl('u')));
        assert_eq!(e.handle_key(&ctrl('u')), Response::NotHandled);
        assert!(e.test_key(&KeyEvent::plain(Key::F(8))));
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::F(8))), converted("か"));
        assert_eq!(enter(&mut e), "か");
    }

    #[test]
    fn old_commit_hiragana_name_is_still_read() {
        let cfg = Config::from_toml_str(
            r#"[layout.japanese]
table = "builtin:romaji"
[keys]
commit_hiragana = ["F8"]
"#,
            Path::new("."),
        )
        .unwrap();
        let mut e = Engine::new(cfg);
        typed(&mut e, "ka");
        assert!(!e.test_key(&ctrl('u')));
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::F(8))), converted("か"));
        assert_eq!(enter(&mut e), "か");
    }

    fn zh_engine() -> Engine {
        let mut e = romaji_fixture();
        e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
        e
    }

    #[test]
    fn ctrl_k_converts_chinese() {
        let lalt = ctrl('k');
        let mut e = zh_engine();
        typed(&mut e, "nh");
        assert!(e.test_key(&lalt));
        assert_eq!(e.handle_key(&lalt), converted("你好"));
        assert_eq!(e.conversion().unwrap().language, Language::Chinese);
        // Down moves to the next candidate, Up goes back.
        let first = e.conversion().unwrap().candidates().to_vec();
        assert!(first.len() >= 2, "{first:?}");
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Down)),
            converted(&first[1])
        );
        e.handle_key(&KeyEvent::plain(Key::Up));
        assert_eq!(e.display(), "你好");
        // Esc goes back to the keys as typed; Enter commits.
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Escape)), update("nh"));
        assert!(e.conversion().is_none());
        e.handle_key(&lalt);
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "你好".into()
            }
        );
        assert!(!e.is_composing());
    }

    fn zh_texts(e: &Engine) -> Vec<String> {
        e.segment_view()
            .unwrap()
            .into_iter()
            .map(|s| s.text)
            .collect()
    }

    #[test]
    fn chinese_conversion_has_phrases() {
        let mut e = zh_engine();
        typed(&mut e, "woaibeijing");
        assert_eq!(e.handle_key(&ctrl('k')), converted("我爱北京"));
        assert_eq!(zh_texts(&e), ["我", "爱", "北京"]);
        assert_eq!(e.conversion().unwrap().focus, 0);
        // → moves the focus; ← moves it back (clamped at both ends).
        let right = KeyEvent::plain(Key::Right);
        let left = KeyEvent::plain(Key::Left);
        e.handle_key(&right);
        assert_eq!(e.conversion().unwrap().focus, 1);
        e.handle_key(&right);
        e.handle_key(&right);
        assert_eq!(e.conversion().unwrap().focus, 2);
        e.handle_key(&left);
        e.handle_key(&left);
        e.handle_key(&left);
        assert_eq!(e.conversion().unwrap().focus, 0);
        // The candidate window lists the focused word's alternatives only.
        assert_eq!(e.conversion().unwrap().candidates()[0], "我");
        assert_eq!(*e.conversion().unwrap().candidates().last().unwrap(), "wo");
        // Down moves the focused word to its next candidate, not the others.
        let alt = e.conversion().unwrap().candidates()[1].clone();
        e.handle_key(&KeyEvent::plain(Key::Down));
        assert_eq!(zh_texts(&e), [alt.as_str(), "爱", "北京"]);
        assert_eq!(e.conversion().unwrap().focus, 0);
        e.handle_key(&KeyEvent::plain(Key::Up));
        assert_eq!(zh_texts(&e), ["我", "爱", "北京"]);
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "我爱北京".into()
            }
        );
    }

    #[test]
    fn chinese_shift_arrows_resize_phrase() {
        let mut e = zh_engine();
        typed(&mut e, "zhongguorenbeijing");
        e.handle_key(&ctrl('k'));
        assert_eq!(zh_texts(&e), ["中国人", "北京"]);
        let shrink = KeyEvent::new(Key::Left, Modifiers::shift());
        let extend = KeyEvent::new(Key::Right, Modifiers::shift());
        // 中国人 -> 中国 | 人 北京: the rest is re-converted.
        e.handle_key(&shrink);
        assert_eq!(zh_texts(&e), ["中国", "人", "北京"]);
        let seg = &e.conversion().unwrap().segments[0];
        assert_eq!((seg.start, seg.end), (0, 8));
        assert_eq!(e.display(), "中国人北京");
        // 中国 -> 中: one syllable at a time.
        e.handle_key(&shrink);
        assert_eq!(zh_texts(&e), ["中", "国", "人", "北京"]);
        // Cannot shrink below one syllable.
        e.handle_key(&shrink);
        assert_eq!(zh_texts(&e), ["中", "国", "人", "北京"]);
        e.handle_key(&extend);
        e.handle_key(&extend);
        assert_eq!(zh_texts(&e), ["中国人", "北京"]);
        // A later phrase resizes too, up to the end of the input.
        e.handle_key(&KeyEvent::plain(Key::Right));
        e.handle_key(&shrink);
        assert_eq!(zh_texts(&e), ["中国人", "被", "经"]);
        assert_eq!(e.conversion().unwrap().focus, 1);
        e.handle_key(&extend);
        e.handle_key(&extend);
        assert_eq!(zh_texts(&e), ["中国人", "北京"]);
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "中国人北京".into()
            }
        );
    }

    #[test]
    fn chinese_jianpin_phrases_resize_by_letter() {
        let mut e = zh_engine();
        typed(&mut e, "wabj");
        e.handle_key(&ctrl('k'));
        assert_eq!(zh_texts(&e), ["我", "爱", "北京"]);
        e.handle_key(&KeyEvent::plain(Key::Right));
        e.handle_key(&KeyEvent::plain(Key::Right));
        // 北京 (bj) -> 北 | 京, one jianpin letter at a time.
        e.handle_key(&KeyEvent::new(Key::Left, Modifiers::shift()));
        assert_eq!(zh_texts(&e), ["我", "爱", "不", "几"]);
        assert_eq!(e.display(), "我爱不几");
        e.handle_key(&KeyEvent::new(Key::Right, Modifiers::shift()));
        assert_eq!(e.display(), "我爱北京");
    }

    #[test]
    fn chinese_conversion_without_dictionary_is_one_phrase() {
        let mut e = romaji_fixture();
        typed(&mut e, "nihao");
        e.handle_key(&ctrl('k'));
        assert_eq!(zh_texts(&e), ["nihao"]);
        e.handle_key(&KeyEvent::new(Key::Left, Modifiers::shift()));
        assert_eq!(zh_texts(&e), ["nihao"]);
    }

    #[test]
    fn chinese_and_japanese_conversion_switch() {
        let mut e = zh_engine();
        e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        typed(&mut e, "kanji");
        e.handle_key(&ctrl('j'));
        assert_eq!(e.conversion().unwrap().language, Language::Japanese);
        // The whole-input keys switch the whole conversion.
        e.handle_key(&ctrl_shift('k'));
        assert_eq!(e.conversion().unwrap().language, Language::Chinese);
        // `k` is no word of the zh fixture and passes through.
        assert_eq!(e.display(), "k安几");
        e.handle_key(&ctrl_shift('j'));
        assert_eq!(e.conversion().unwrap().language, Language::Japanese);
        // Typing during a Chinese conversion commits it.
        let mut z = zh_engine();
        typed(&mut z, "zgr");
        z.handle_key(&ctrl('k'));
        assert_eq!(
            z.handle_key(&KeyEvent::ch('n')),
            Response::CommitAndUpdate {
                text: "中国人".into(),
                display: "n".into()
            }
        );
        // Without a Chinese dictionary: the typed letters.
        let mut n = romaji_fixture();
        typed(&mut n, "nihao");
        assert_eq!(n.handle_key(&ctrl('k')), converted("nihao"));
    }

    /// Feeds keys; returns everything committed, concatenated.
    fn type_text(e: &mut Engine, s: &str) -> String {
        let mut out = String::new();
        for c in s.chars() {
            // Shift+Space: commit and type a space (plain Space on English
            // starts the Ctrl+E conversion instead).
            let ev = if c == ' ' {
                KeyEvent::new(Key::Space, Modifiers::shift())
            } else {
                KeyEvent::ch(c)
            };
            match e.handle_key(&ev) {
                Response::Commit { text } => out.push_str(&text),
                Response::CommitAndUpdate { text, .. } => out.push_str(&text),
                Response::NotHandled if c == ' ' => out.push(' '),
                _ => {}
            }
        }
        out
    }

    fn enter(e: &mut Engine) -> String {
        match e.handle_key(&KeyEvent::plain(Key::Enter)) {
            Response::Commit { text } => text,
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn unbound_alt_passes_through() {
        let mut e = with_fixture();
        typed(&mut e, "ha");
        for k in [Key::LAlt, Key::RAlt] {
            assert!(!e.test_key(&KeyEvent::plain(k)));
            assert_eq!(e.handle_key(&KeyEvent::plain(k)), Response::NotHandled);
        }
    }

    #[test]
    fn ctrl_e_converts_back_to_english() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        e.handle_key(&ctrl('j'));
        assert_eq!(e.display(), "仮名");
        // Ctrl+E turns the (only) phrase into the raw letters; no commit.
        // The conversion stays Japanese.
        assert!(e.test_key(&ctrl('e')));
        assert_eq!(e.handle_key(&ctrl('e')), converted("hal"));
        let c = e.conversion().unwrap();
        assert_eq!(c.language, Language::Japanese);
        assert_eq!(c.focused().lang, Some(Language::English));
        assert_eq!(enter(&mut e), "hal");
        // Shift+Enter while converting is Enter: the conversion as shown.
        typed(&mut e, "hal");
        e.handle_key(&ctrl('j'));
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Enter, Modifiers::shift())),
            Response::Commit {
                text: "仮名".into()
            }
        );
        // Not composing: the chords go to the application.
        for c in ['e', 'j', 'k', 'i'] {
            assert!(!e.test_key(&ctrl(c)));
            assert_eq!(e.handle_key(&ctrl(c)), Response::NotHandled);
        }
    }

    fn with_english() -> Engine {
        let mut e = with_fixture();
        let words = [
            ("the", 1_000_000u64),
            ("receive", 50_000),
            ("hello", 40_000),
        ];
        e.set_english_dictionary(Some(Arc::new(
            EnDictionary::from_entries(words.iter().map(|(w, c)| (w.to_string(), *c))).unwrap(),
        )));
        e
    }

    #[test]
    fn ctrl_e_offers_spelling_candidates_raw_first() {
        let mut e = with_english();
        typed(&mut e, "teh");
        // Typing never corrects; Ctrl+E shows the typed spelling first.
        assert_eq!(e.display(), "teh");
        assert_eq!(e.handle_key(&ctrl('e')), converted("teh"));
        assert_eq!(
            e.conversion().unwrap().candidates(),
            ["teh".to_string(), "the".to_string()]
        );
        // Enter commits the default: the typed spelling.
        assert_eq!(enter(&mut e), "teh");
        // Down moves to the correction (Ctrl+E again would change nothing).
        typed(&mut e, "Teh");
        e.handle_key(&ctrl('e'));
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Down)), converted("The"));
        assert_eq!(enter(&mut e), "The");
        // A known word has no corrections; without a dictionary only raw.
        typed(&mut e, "hello");
        e.handle_key(&ctrl('e'));
        assert_eq!(e.conversion().unwrap().candidates(), ["hello".to_string()]);
        enter(&mut e);
        let mut plain = with_fixture();
        typed(&mut plain, "teh");
        plain.handle_key(&ctrl('e'));
        assert_eq!(
            plain.conversion().unwrap().candidates(),
            ["teh".to_string()]
        );
    }

    #[test]
    fn ctrl_e_corrects_only_the_last_word() {
        let mut e = with_english();
        typed(&mut e, "recieve");
        e.handle_key(&ctrl('e'));
        let page = e.candidate_page().unwrap();
        assert_eq!(page.items[0].1, "recieve");
        assert_eq!(page.items[1].1, "receive");
    }

    #[test]
    fn ctrl_chords_are_eaten_only_while_composing() {
        // Default convert keys: J/K/E/I/O. Uppercase must match too
        // (ToUnicode / CapsLock may produce 'O' rather than 'o').
        let mut e = with_fixture();
        for c in ['j', 'k', 'e', 'i', 'o', 'J', 'O'] {
            assert!(!e.test_key(&ctrl(c)), "{c}");
            assert_eq!(e.handle_key(&ctrl(c)), Response::NotHandled, "{c}");
        }
        typed(&mut e, "hal");
        for c in ['j', 'k', 'e', 'i', 'o', 'J', 'O'] {
            assert!(e.test_key(&ctrl(c)), "{c}");
        }
        // Each chord is consumed and does not leak as NotHandled.
        assert_eq!(e.handle_key(&ctrl('j')), converted("仮名"));
        assert_eq!(e.handle_key(&ctrl('e')), converted("hal"));
        assert_eq!(e.handle_key(&ctrl('i')), converted("カl"));
        assert_eq!(e.handle_key(&ctrl('O')), converted("ｶl"));
        // Still composing after convert-only actions; Enter commits.
        assert!(e.is_composing());
        assert_eq!(enter(&mut e), "ｶl");
        assert!(!e.test_key(&ctrl('o')));
    }

    #[test]
    fn english_types_naturally() {
        let mut e = with_fixture();
        let mut out = type_text(&mut e, "hello world foo");
        assert_eq!(e.display(), "foo");
        out += &enter(&mut e);
        assert_eq!(out, "hello world foo");
        // Space with nothing composed goes to the application.
        assert!(!e.test_key(&KeyEvent::plain(Key::Space)));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Space)),
            Response::NotHandled
        );
        // Enter commits exactly the keys, even half-typed kana.
        typed(&mut e, "hq");
        assert_eq!(enter(&mut e), "hq");
    }

    #[test]
    fn ctrl_j_converts_only_the_last_word() {
        let mut e = with_fixture();
        let mut out = type_text(&mut e, "see hal");
        assert_eq!(out, "see ");
        assert_eq!(e.handle_key(&ctrl('j')), converted("仮名"));
        // Shift+Space keeps the conversion as shown and types a space
        // (Space is smart conversion: the next candidate here).
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
            Response::Commit {
                text: "仮名 ".into()
            }
        );
        out += "仮名 ";
        out += &type_text(&mut e, "ok");
        out += &enter(&mut e);
        assert_eq!(out, "see 仮名 ok");
    }

    #[test]
    fn space_and_tab_while_converting() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        e.handle_key(&ctrl('j'));
        let c = e.conversion().unwrap().candidates().to_vec();
        // Tab / Shift+Tab cycle.
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Tab)), converted(&c[1]));
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Tab, Modifiers::shift())),
            converted(&c[0])
        );
        // Not converting: Down / Tab do nothing (no conversion starts).
        let mut f = with_fixture();
        typed(&mut f, "hal");
        assert_eq!(f.handle_key(&KeyEvent::plain(Key::Down)), update("hal"));
        assert_eq!(f.handle_key(&KeyEvent::plain(Key::Tab)), update("hal"));
        assert!(f.conversion().is_none());
    }

    fn with_both_fixtures() -> Engine {
        let mut e = Engine::default();
        e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
        e
    }

    fn engine_with_hint(toml: &str) -> Engine {
        Engine::new(Config::from_toml_str(toml, Path::new(".")).unwrap())
    }

    #[test]
    fn ja_zh_hints_are_floating_and_never_committed() {
        let mut e = with_both_fixtures();
        typed(&mut e, "nihao");
        // The composition itself is only the typed keys.
        assert_eq!(e.display(), "nihao");
        let h = e.hints(false);
        assert_eq!(h.above.as_deref(), Some("你好"));
        let ja = {
            let mut c = e.clone();
            c.handle_key(&ctrl('j'));
            c.display()
        };
        assert_eq!(h.below.as_deref(), Some(ja.as_str()));
        let zh = {
            let mut c = e.clone();
            c.handle_key(&ctrl('k'));
            c.display()
        };
        assert_eq!(h.above.as_deref(), Some(zh.as_str()));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "nihao".into()
            }
        );
        assert!(!e.is_composing());
        assert!(e.hints(false).is_empty());

        let mut r = engine_with_hint("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        r.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        r.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
        typed(&mut r, "nihao");
        assert_eq!(r.display(), "nihao");
        assert_eq!(
            r.hints(false),
            Hints {
                above: Some("你好".into()),
                below: Some("にはお".into())
            }
        );
    }

    #[test]
    fn typing_continues_one_composition_with_hints() {
        let mut e = with_both_fixtures();
        for (c, shown) in [('a', "a"), ('h', "ah"), ('a', "aha"), ('o', "ahao")] {
            assert_eq!(e.handle_key(&KeyEvent::ch(c)), update(shown));
        }
        assert_eq!(enter(&mut e), "ahao");
    }

    #[test]
    fn hints_hidden_while_converting() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        assert_eq!(e.hints(false).below.as_deref(), Some("仮名"));
        assert_eq!(e.handle_key(&ctrl('j')), converted("仮名"));
        assert!(e.hints(false).is_empty());
        e.handle_key(&KeyEvent::plain(Key::Escape));
        assert_eq!(e.hints(false).below.as_deref(), Some("仮名"));
    }

    #[test]
    fn single_side_modes() {
        let mut j = engine_with_hint("[display]\nhint = \"ja\"\n");
        j.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        j.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
        typed(&mut j, "nihao");
        let h = j.hints(false);
        assert!(h.above.is_none() && h.below.is_some(), "{h:?}");

        let mut z = engine_with_hint("[display]\nhint = \"zh\"\n");
        z.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
        typed(&mut z, "nihao");
        assert_eq!(
            z.hints(false),
            Hints {
                above: Some("你好".into()),
                below: None
            }
        );
    }

    #[test]
    fn kana_mode_shows_reading_below() {
        let mut e = engine_with_hint(
            "[display]\nhint = \"kana\"\n[layout.japanese]\ntable = \"builtin:gogyo\"\n",
        );
        typed(&mut e, "ha");
        assert_eq!(e.display(), "ha");
        assert_eq!(
            e.hints(false),
            Hints {
                above: None,
                below: Some("か".into())
            }
        );
        // Shift already shows the kana: no duplicate.
        assert_eq!(e.preview_text(true), "か");
        assert!(e.hints(true).is_empty());
        assert_eq!(enter(&mut e), "ha");
    }

    #[test]
    fn hint_off_and_raw_equal_sides() {
        let mut e = engine_with_hint("[display]\nhint = \"off\"\n");
        typed(&mut e, "ha");
        assert!(e.hints(false).is_empty());
        // No Chinese dictionary: Ctrl+K would give the typed letters; omitted.
        let mut e = gogyo_default();
        typed(&mut e, "ha");
        let h = e.hints(false);
        assert!(h.above.is_none(), "{h:?}");
        assert_eq!(h.below.as_deref(), Some("か"));
    }

    #[test]
    fn shift_space_commits_raw_with_a_space() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
            Response::Commit {
                text: "hal ".into()
            }
        );
    }

    fn romaji_engine() -> Engine {
        let cfg = Config::from_toml_str(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n",
            Path::new("."),
        )
        .unwrap();
        let mut e = Engine::new(cfg);
        e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        e
    }

    #[test]
    fn romaji_separator_convert_and_raw_display() {
        let mut e = romaji_engine();
        typed(&mut e, "bin");
        assert_eq!(e.views().japanese.to_string(), "びn");
        assert_eq!(e.handle_key(&ctrl('j')), converted("瓶"));
        e.reset();
        typed(&mut e, "b'in");
        // Raw composition keeps the apostrophe; the kana view does not.
        assert_eq!(e.composition().raw_string(), "b'in");
        assert_eq!(e.views().japanese.to_string(), "bいn");
        assert!(!e.views().japanese.to_string().contains('\''));
        assert_eq!(e.handle_key(&ctrl('j')), converted("母音"));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "母音".into()
            }
        );
        e.reset();
        typed(&mut e, "boin");
        assert_eq!(e.handle_key(&ctrl('j')), converted("母音"));
    }

    #[test]
    fn digits_start_and_stay_in_the_composition() {
        let mut e = romaji_fixture();
        assert_eq!(typed(&mut e, "123"), update("123"));
        assert_eq!(e.composition().raw_string(), "123");
        typed(&mut e, "gatsu");
        assert_eq!(e.display(), "123gatsu");
        assert_eq!(e.views().japanese.to_string(), "123がつ");
    }

    #[test]
    fn ctrl_j_on_digits_keeps_arabic_first() {
        let mut e = romaji_fixture();
        typed(&mut e, "123");
        assert_eq!(e.handle_key(&ctrl('j')), converted("123"));
        let cands = e.conversion().unwrap().candidates().to_vec();
        assert_eq!(
            &cands[..5],
            ["123", "百二十三", "一二三", "１２３", "壱百弐拾参"]
        );
        e.handle_key(&KeyEvent::plain(Key::Down));
        assert_eq!(e.display(), "百二十三");
        assert_eq!(enter(&mut e), "百二十三");
    }

    #[test]
    fn ctrl_k_on_digits_keeps_arabic_first() {
        let mut e = zh_engine();
        typed(&mut e, "123");
        assert_eq!(e.handle_key(&ctrl('k')), converted("123"));
        let cands = e.conversion().unwrap().candidates().to_vec();
        assert_eq!(&cands[..4], ["123", "一百二十三", "一二三", "壹佰贰拾叁"]);
        e.handle_key(&KeyEvent::plain(Key::Down));
        assert_eq!(e.display(), "一百二十三");
    }

    #[test]
    fn digit_run_in_a_japanese_sentence_stays_digits() {
        let mut e = romaji_fixture();
        typed(&mut e, "3gatsu");
        assert_eq!(e.handle_key(&ctrl('j')), converted("3月"));
        let segs = texts(&e);
        assert_eq!(segs[0], ("3".to_string(), true));
        assert_eq!(e.conversion().unwrap().segments[0].candidates[1], "三");
        e.handle_key(&KeyEvent::plain(Key::Down));
        assert_eq!(e.display(), "三月");
    }

    #[test]
    fn digit_run_in_a_chinese_sentence_stays_digits() {
        let mut e = zh_engine();
        typed(&mut e, "3yue");
        assert_eq!(e.handle_key(&ctrl('k')), converted("3月"));
        e.handle_key(&KeyEvent::plain(Key::Down));
        assert_eq!(e.display(), "三月");
    }

    #[test]
    fn numeral_hints_show_positional_forms() {
        let mut e = with_both_fixtures();
        typed(&mut e, "123");
        assert_eq!(e.display(), "123");
        let h = e.hints(false);
        assert_eq!(h.below.as_deref(), Some("百二十三"));
        assert_eq!(h.above.as_deref(), Some("一百二十三"));
        assert_eq!(enter(&mut e), "123");
        assert!(e.hints(false).is_empty());
    }

    #[test]
    fn chinese_keeps_a_decimal_point_as_a_dot() {
        let mut e = zh_engine();
        typed(&mut e, "12.3");
        assert_eq!(e.handle_key(&ctrl('k')), converted("12.3"));
        assert!(!e.display().contains('。'));
    }

    fn punct_engine(toml: &str) -> Engine {
        let cfg = Config::from_toml_str(toml, Path::new(".")).unwrap();
        let mut e = Engine::new(cfg);
        e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
        e
    }

    #[test]
    fn default_punctuation_matches_historical_behaviour() {
        let mut e = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        typed(&mut e, "ka,.");
        assert_eq!(e.display(), "ka,.");
        assert_eq!(e.views().japanese.to_string(), "か、。");
        e.set_config(
            Config::from_toml_str(
                "shift_preview = \"kana\"\n[layout.japanese]\ntable = \"builtin:romaji\"\n",
                Path::new("."),
            )
            .unwrap(),
        );
        assert_eq!(e.preview_text(true), "か、。");
        e.reset();
        typed(&mut e, "nihao,");
        assert_eq!(e.display(), "nihao,");
        assert_eq!(e.hints(false).above.as_deref(), Some("你好，"));
        assert_eq!(e.handle_key(&ctrl('k')), converted("你好，"));
        let texts: Vec<_> = e
            .conversion()
            .unwrap()
            .segments
            .iter()
            .map(|s| s.current().to_string())
            .collect();
        assert_eq!(texts, ["你好", "，"], "{texts:?}");
        e.reset();
        typed(&mut e, "hello,");
        assert_eq!(e.handle_key(&ctrl('e')), converted("hello,"));
    }

    #[test]
    fn ja_preset_and_custom_change_kana_and_conversion() {
        let mut e = punct_engine(
            "display_default = \"kana\"\n\
             [layout.japanese]\n\
             table = \"builtin:romaji\"\n\
             [punctuation.ja]\n\
             preset = \"comma-maru\"\n",
        );
        typed(&mut e, "ka,");
        assert_eq!(e.display(), "か，");
        e.reset();
        typed(&mut e, "kanji,henkan");
        assert_eq!(e.handle_key(&ctrl('j')), converted("漢字，変換"));
        let texts: Vec<_> = e
            .conversion()
            .unwrap()
            .segments
            .iter()
            .map(|s| s.current().to_string())
            .collect();
        assert_eq!(texts, ["漢字", "，", "変換"], "{texts:?}");

        let mut h = punct_engine(
            "display_default = \"kana\"\n\
             [layout.japanese]\n\
             table = \"builtin:romaji\"\n\
             [punctuation.ja]\n\
             preset = \"halfwidth\"\n",
        );
        typed(&mut h, "ka,[yo]");
        assert_eq!(h.display(), "か,[よ]");

        let mut c = punct_engine(
            "display_default = \"kana\"\n\
             [layout.japanese]\n\
             table = \"builtin:romaji\"\n\
             [punctuation.ja]\n\
             preset = \"ten-maru\"\n\
             [punctuation.ja.custom]\n\
             \",\" = \"，\"\n",
        );
        typed(&mut c, "ka,.");
        assert_eq!(c.display(), "か，。");
    }

    #[test]
    fn zh_preset_and_custom_and_english_stay_ascii() {
        let mut e = punct_engine("[punctuation.zh]\npreset = \"halfwidth\"\n");
        typed(&mut e, "nihao,");
        assert_eq!(e.hints(false).above.as_deref(), Some("你好,"));
        assert_eq!(e.handle_key(&ctrl('k')), converted("你好,"));

        // The removed "quotes" preset reads as "fullwidth": brackets stay
        // as typed (and are conversion candidates).
        let mut q = punct_engine("[punctuation.zh]\npreset = \"quotes\"\n");
        typed(&mut q, "[nihao]");
        assert_eq!(q.handle_key(&ctrl('k')), converted("[你好]"));

        let mut c = punct_engine(
            "[punctuation.zh]\n\
             preset = \"fullwidth\"\n\
             [punctuation.zh.custom]\n\
             \",\" = \",\"\n",
        );
        typed(&mut c, "nihao,");
        assert_eq!(c.handle_key(&ctrl('k')), converted("你好,"));
    }

    #[test]
    fn punctuation_settings_hot_reload() {
        let mut e = punct_engine(
            "display_default = \"kana\"\n[layout.japanese]\ntable = \"builtin:romaji\"\n",
        );
        typed(&mut e, "ka,");
        assert_eq!(e.display(), "か、");
        let cfg = Config::from_toml_str(
            "display_default = \"kana\"\n\
             [layout.japanese]\ntable = \"builtin:romaji\"\n\
             [punctuation.ja]\npreset = \"halfwidth\"\n",
            Path::new("."),
        )
        .unwrap();
        e.set_config(cfg);
        assert_eq!(e.display(), "か,");
    }

    #[test]
    fn ja_conversion_splits_on_punctuation() {
        let mut e = romaji_engine();
        typed(&mut e, "kanji,henkan");
        assert_eq!(e.handle_key(&ctrl('j')), converted("漢字、変換"));
        let texts: Vec<_> = e
            .conversion()
            .unwrap()
            .segments
            .iter()
            .map(|s| s.current().to_string())
            .collect();
        assert_eq!(texts, ["漢字", "、", "変換"], "{texts:?}");
    }

    #[test]
    fn japanese_brackets_enter_composition_raw_and_convert() {
        let mut kana = punct_engine(
            "display_default = \"kana\"\n\
             [layout.japanese]\n\
             table = \"builtin:romaji\"\n",
        );
        typed(&mut kana, "[kanji]");
        assert_eq!(kana.display(), "[かんじ]");
        assert_eq!(kana.handle_key(&ctrl('j')), converted("「漢字」"));
        let texts: Vec<_> = kana
            .conversion()
            .unwrap()
            .segments
            .iter()
            .map(|s| s.current().to_string())
            .collect();
        assert_eq!(texts, ["「", "漢字", "」"], "{texts:?}");
        assert_eq!(enter(&mut kana), "「漢字」");

        let mut raw = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        typed(&mut raw, "[kanji]");
        assert_eq!(raw.display(), "[kanji]");
        assert_eq!(raw.views().japanese.to_string(), "[かんじ]");
        assert_eq!(raw.handle_key(&ctrl('j')), converted("「漢字」"));
        assert_eq!(enter(&mut raw), "「漢字」");

        // Halfwidth preset: , . only; brackets behave the same.
        let mut half = punct_engine(
            "display_default = \"kana\"\n\
             [layout.japanese]\n\
             table = \"builtin:romaji\"\n\
             [punctuation.ja]\n\
             preset = \"halfwidth\"\n",
        );
        typed(&mut half, "[kanji],");
        assert_eq!(half.display(), "[かんじ],");
        assert_eq!(half.handle_key(&ctrl('j')), converted("「漢字」,"));
    }

    #[test]
    fn old_custom_bracket_override_is_ignored() {
        // The user's real settings before 0.8.0.
        let mut e = punct_engine(
            "display_default = \"kana\"\n\
             [layout.japanese]\n\
             table = \"builtin:romaji\"\n\
             [punctuation.ja]\n\
             preset = \"halfwidth\"\n\
             [punctuation.ja.custom]\n\
             \"[\" = \"「\"\n\
             \"]\" = \"」\"\n",
        );
        typed(&mut e, "[kanji],.");
        assert_eq!(e.display(), "[かんじ],.");
        assert_eq!(e.handle_key(&ctrl('j')), converted("「漢字」,."));
    }

    #[test]
    fn hyphen_is_still_a_long_vowel_mark_in_japanese() {
        let mut e = punct_engine(
            "display_default = \"kana\"\n[layout.japanese]\ntable = \"builtin:romaji\"\n",
        );
        typed(&mut e, "ra-me");
        assert_eq!(e.display(), "らーめ");
    }

    fn cand_of(e: &Engine, i: usize) -> Vec<String> {
        e.conversion().unwrap().segments[i].candidates.clone()
    }

    #[test]
    fn ja_paren_conversion_offers_fullwidth_then_halfwidth() {
        for preset in ["ten-maru", "halfwidth", "comma-maru", "comma-dot"] {
            let mut e = punct_engine(&format!(
                "[layout.japanese]\ntable = \"builtin:romaji\"\n\
                 [punctuation.ja]\npreset = \"{preset}\"\n"
            ));
            typed(&mut e, "(kanji)");
            assert_eq!(e.handle_key(&ctrl('j')), converted("（漢字）"));
            let segs = &e.conversion().unwrap().segments;
            assert_eq!(
                segs.iter().map(|s| s.current()).collect::<Vec<_>>(),
                ["（", "漢字", "）"],
                "{preset}"
            );
            assert_eq!(
                &segs[0].candidates[..2],
                &["（".to_string(), "(".into()],
                "{preset}"
            );
            assert_eq!(
                &segs[2].candidates[..2],
                &["）".to_string(), ")".into()],
                "{preset}"
            );
            e.reset();
        }
    }

    #[test]
    fn ja_closing_bracket_follows_the_chosen_opener() {
        let mut e = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        typed(&mut e, "(kanji)");
        e.handle_key(&ctrl('j'));
        // Move the opener to the next candidate: （ → (
        e.handle_key(&KeyEvent::plain(Key::Down));
        assert_eq!(e.conversion().unwrap().segments[0].current(), "(");
        assert_eq!(e.conversion().unwrap().segments[2].current(), ")");
        assert_eq!(enter(&mut e), "(漢字)");
    }

    #[test]
    fn ja_brackets_keep_kagi_first_and_offer_raw() {
        let mut e = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        typed(&mut e, "[kanji]");
        assert_eq!(e.handle_key(&ctrl('j')), converted("「漢字」"));
        assert_eq!(cand_of(&e, 0)[..5], ["「", "『", "【", "［", "["]);
        assert_eq!(cand_of(&e, 2)[..5], ["」", "』", "】", "］", "]"]);
        e.reset();

        // Halfwidth preset (punctuation only) changes nothing here.
        let mut half = punct_engine(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n\
             [punctuation.ja]\npreset = \"halfwidth\"\n",
        );
        typed(&mut half, "[kanji]");
        assert_eq!(half.handle_key(&ctrl('j')), converted("「漢字」"));
        assert_eq!(cand_of(&half, 0)[0], "「");
    }

    #[test]
    fn ja_symbols_get_fullwidth_then_halfwidth_candidates() {
        for (typed_key, first, second) in [
            ("!", "！", "!"),
            ("?", "？", "?"),
            ("@", "＠", "@"),
            ("#", "＃", "#"),
            ("$", "＄", "$"),
            ("%", "％", "%"),
            ("&", "＆", "&"),
            ("*", "＊", "*"),
            ("+", "＋", "+"),
            ("=", "＝", "="),
            (":", "：", ":"),
            (";", "；", ";"),
            ("{", "｛", "{"),
            ("|", "｜", "|"),
            ("_", "＿", "_"),
            ("^", "＾", "^"),
            ("`", "｀", "`"),
        ] {
            let mut e = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
            typed(&mut e, &format!("kanji{typed_key}"));
            e.handle_key(&ctrl('j'));
            let segs = &e.conversion().unwrap().segments;
            let last = segs.last().unwrap();
            assert_eq!(last.current(), first, "{typed_key}");
            assert_eq!(last.candidates[1], second, "{typed_key}");
        }
        let mut e = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        typed(&mut e, "a<b>/c~d");
        e.handle_key(&ctrl('j'));
        let segs = &e.conversion().unwrap().segments;
        let by = |k: &str| {
            segs.iter()
                .find(|s| s.candidates.iter().any(|c| c == k))
                .unwrap()
                .candidates
                .clone()
        };
        assert_eq!(by("〈")[..4], ["＜", "〈", "《", "<"]);
        assert_eq!(by("〉")[..4], ["＞", "〉", "》", ">"]);
        assert_eq!(by("・")[..3], ["／", "・", "/"]);
        assert_eq!(by("〜")[..3], ["〜", "～", "~"]);
    }

    #[test]
    fn ja_quotes_open_then_close() {
        let mut e = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        typed(&mut e, "\"kanji\"");
        e.handle_key(&ctrl('j'));
        assert_eq!(enter(&mut e), "“漢字”");
    }

    #[test]
    fn zh_paren_and_brackets_conversion_candidates() {
        let mut e = punct_engine("");
        typed(&mut e, "(nihao)");
        assert_eq!(e.handle_key(&ctrl('k')), converted("（你好）"));
        assert_eq!(&cand_of(&e, 0)[..2], &["（".to_string(), "(".into()]);
        assert_eq!(&cand_of(&e, 2)[..2], &["）".to_string(), ")".into()]);
        e.reset();

        typed(&mut e, "[nihao]");
        assert_eq!(e.handle_key(&ctrl('k')), converted("[你好]"));
        let open = cand_of(&e, 0);
        assert_eq!(
            &open[..4],
            &["[".to_string(), "《".into(), "〈".into(), "【".into()]
        );
        let close = cand_of(&e, 2);
        assert_eq!(close[0], "]");
        assert!(close.contains(&"》".to_string()));
        assert!(close.contains(&"〉".to_string()));
        assert!(close.contains(&"】".to_string()));
        // Picking 《 for [ promotes 》 for ].
        let pos = open.iter().position(|s| s == "《").unwrap();
        for _ in 0..pos {
            e.handle_key(&KeyEvent::plain(Key::Down)); // next candidate
        }
        assert_eq!(e.conversion().unwrap().segments[0].current(), "《");
        assert_eq!(e.conversion().unwrap().segments[2].candidates[0], "》");
        e.reset();

        // ? ! < > and / @ get full-width first too.
        typed(&mut e, "nihao?");
        assert_eq!(e.handle_key(&ctrl('k')), converted("你好？"));
        assert_eq!(&cand_of(&e, 1)[..2], &["？".to_string(), "?".into()]);
        e.reset();
        typed(&mut e, "<nihao>");
        assert_eq!(e.handle_key(&ctrl('k')), converted("《你好》"));
        e.reset();
        typed(&mut e, "nihao@");
        assert_eq!(e.handle_key(&ctrl('k')), converted("你好＠"));
        assert_eq!(&cand_of(&e, 1)[..2], &["＠".to_string(), "@".into()]);
    }

    #[test]
    fn smart_space_uses_the_same_punct_candidates() {
        let mut e = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        e.set_last_mode(Language::Japanese);
        typed(&mut e, "(kanji)");
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Space)),
            converted("（漢字）")
        );
        assert_eq!(cand_of(&e, 0)[0], "（");
        assert!(cand_of(&e, 0).contains(&"(".to_string()));
    }

    #[test]
    fn smart_space_on_symbols_is_the_english_conversion() {
        let mut e = punct_engine("[layout.japanese]\ntable = \"builtin:romaji\"\n");
        // Only symbols (or digits): nothing to convert.
        for keys in ["(", "[", "!?", "$", ":)", "<>", "1+1"] {
            e.reset();
            typed(&mut e, keys);
            // Space starts the Ctrl+E conversion (the symbols as typed)...
            assert_eq!(
                e.handle_key(&KeyEvent::plain(Key::Space)),
                converted(keys),
                "{keys}"
            );
            assert_eq!(e.conversion_language(), Some(Language::English));
            // ... and Enter commits them with no space.
            assert_eq!(enter(&mut e), keys, "{keys}");
            // Shift+Space commits them with a space.
            typed(&mut e, keys);
            assert_eq!(
                e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
                Response::Commit {
                    text: format!("{keys} ")
                },
                "{keys}"
            );
        }
    }

    fn kuten_engine(ja_preset: &str, zh_preset: &str) -> Engine {
        punct_engine(&format!(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n\
             [punctuation.ja]\npreset = \"{ja_preset}\"\n\
             [punctuation.zh]\npreset = \"{zh_preset}\"\n"
        ))
    }

    fn last_cands(e: &Engine) -> Vec<String> {
        e.conversion()
            .unwrap()
            .segments
            .last()
            .unwrap()
            .candidates
            .clone()
    }

    fn focus_last(e: &mut Engine) {
        let n = e.conversion().unwrap().segments.len();
        for _ in 1..n {
            e.handle_key(&KeyEvent::plain(Key::Right));
        }
    }

    #[test]
    fn ja_kuten_candidates_follow_every_preset() {
        let cases = [
            ("ten-maru", "、", ["、", "，", ","], "。", ["。", "．", "."]),
            (
                "comma-maru",
                "，",
                ["，", "、", ","],
                "。",
                ["。", "．", "."],
            ),
            (
                "comma-dot",
                "，",
                ["，", "、", ","],
                "．",
                ["．", "。", "."],
            ),
            ("halfwidth", ",", [",", "、", "，"], ".", [".", "。", "．"]),
        ];
        for (preset, comma, comma_cands, dot, dot_cands) in cases {
            let mut e = kuten_engine(preset, "fullwidth");
            typed(&mut e, "kanji,");
            e.handle_key(&ctrl('j'));
            assert_eq!(
                e.conversion().unwrap().segments.last().unwrap().current(),
                comma,
                "{preset} kanji,"
            );
            assert_eq!(last_cands(&e), comma_cands, "{preset} kanji,");

            e.reset();
            typed(&mut e, "kanji.");
            e.handle_key(&ctrl('j'));
            assert_eq!(
                e.conversion().unwrap().segments.last().unwrap().current(),
                dot,
                "{preset} kanji."
            );
            assert_eq!(last_cands(&e), dot_cands, "{preset} kanji.");

            e.reset();
            typed(&mut e, ",");
            assert_eq!(e.handle_key(&ctrl('j')), converted(comma), "{preset} ,");
            assert_eq!(last_cands(&e), comma_cands, "{preset} standalone ,");

            e.reset();
            typed(&mut e, ".");
            assert_eq!(e.handle_key(&ctrl('j')), converted(dot), "{preset} .");
            assert_eq!(last_cands(&e), dot_cands, "{preset} standalone .");
        }
    }

    #[test]
    fn zh_kuten_candidates_follow_every_preset() {
        let cases = [
            (
                "fullwidth",
                "，",
                ["，", "、", ","],
                "。",
                ["。", "．", "."],
            ),
            ("halfwidth", ",", [",", "，", "、"], ".", [".", "。", "．"]),
        ];
        for (preset, comma, comma_cands, dot, dot_cands) in cases {
            let mut e = kuten_engine("ten-maru", preset);
            typed(&mut e, "nihao,");
            e.handle_key(&ctrl('k'));
            assert_eq!(
                e.conversion().unwrap().segments.last().unwrap().current(),
                comma,
                "{preset} nihao,"
            );
            assert_eq!(last_cands(&e), comma_cands, "{preset} nihao,");

            e.reset();
            typed(&mut e, "nihao.");
            e.handle_key(&ctrl('k'));
            assert_eq!(
                e.conversion().unwrap().segments.last().unwrap().current(),
                dot,
                "{preset} nihao."
            );
            assert_eq!(last_cands(&e), dot_cands, "{preset} nihao.");

            e.reset();
            typed(&mut e, ",");
            assert_eq!(e.handle_key(&ctrl('k')), converted(comma), "{preset} ,");
            assert_eq!(last_cands(&e), comma_cands, "{preset} standalone ,");

            e.reset();
            typed(&mut e, ".");
            assert_eq!(e.handle_key(&ctrl('k')), converted(dot), "{preset} .");
            assert_eq!(last_cands(&e), dot_cands, "{preset} standalone .");
        }
    }

    #[test]
    fn kuten_custom_override_stays_first() {
        let mut e = punct_engine(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n\
             [punctuation.ja]\npreset = \"ten-maru\"\n\
             [punctuation.ja.custom]\n\",\" = \"，\"\n\".\" = \"．\"\n",
        );
        typed(&mut e, "kanji,.");
        e.handle_key(&ctrl('j'));
        let segs = &e.conversion().unwrap().segments;
        assert_eq!(segs[1].current(), "，");
        assert_eq!(segs[1].candidates, ["，", "、", ","]);
        assert_eq!(segs[2].current(), "．");
        assert_eq!(segs[2].candidates, ["．", "。", "."]);

        let mut z = punct_engine(
            "[punctuation.zh]\npreset = \"fullwidth\"\n\
             [punctuation.zh.custom]\n\",\" = \",\"\n\".\" = \".\"\n",
        );
        typed(&mut z, "nihao,");
        z.handle_key(&ctrl('k'));
        assert_eq!(
            z.conversion().unwrap().segments.last().unwrap().current(),
            ","
        );
        assert_eq!(last_cands(&z), [",", "，", "、"]);
    }

    #[test]
    fn kuten_choice_is_not_learned() {
        let learner = crate::learn::Learner::in_memory().shared();
        let mut e = kuten_engine("halfwidth", "halfwidth");
        e.set_learner(Some(learner.clone()));
        typed(&mut e, "kanji.");
        e.handle_key(&ctrl('j'));
        focus_last(&mut e);
        e.handle_key(&KeyEvent::plain(Key::Down));
        assert_eq!(
            e.conversion().unwrap().segments.last().unwrap().current(),
            "。"
        );
        assert_eq!(enter(&mut e), "漢字。");
        assert!(learner
            .lock()
            .unwrap()
            .history()
            .get(Language::Japanese, "sym:.", "。")
            .is_none());

        typed(&mut e, "kanji.");
        e.handle_key(&ctrl('j'));
        assert_eq!(
            e.conversion().unwrap().segments.last().unwrap().current(),
            "."
        );
        assert_eq!(last_cands(&e), [".", "。", "．"]);
        e.reset();

        typed(&mut e, "nihao,");
        e.handle_key(&ctrl('k'));
        focus_last(&mut e);
        e.handle_key(&KeyEvent::plain(Key::Down));
        assert_eq!(
            e.conversion().unwrap().segments.last().unwrap().current(),
            "，"
        );
        assert_eq!(enter(&mut e), "你好，");
        typed(&mut e, "nihao,");
        e.handle_key(&ctrl('k'));
        assert_eq!(
            e.conversion().unwrap().segments.last().unwrap().current(),
            ","
        );
        assert_eq!(last_cands(&e), [",", "，", "、"]);
    }

    #[test]
    fn decimal_points_and_numeric_commas_stay_intact() {
        let mut e = kuten_engine("ten-maru", "fullwidth");
        typed(&mut e, "3.14");
        e.handle_key(&ctrl('j'));
        // The Japanese map still writes the typed `.` as `。` in the kana
        // view; conversion must not rewrite that mark further.
        assert_eq!(e.display(), "3。14");
        let dot = e
            .conversion()
            .unwrap()
            .segments
            .iter()
            .find(|s| s.current() == "。" || s.current() == ".")
            .unwrap();
        assert_eq!(dot.candidates, ["。"]);
        e.reset();

        typed(&mut e, "1,000");
        e.handle_key(&ctrl('j'));
        assert_eq!(e.display(), "1、000");
        e.reset();

        typed(&mut e, "12.3");
        assert_eq!(e.handle_key(&ctrl('k')), converted("12.3"));
        let zh_dot = e
            .conversion()
            .unwrap()
            .segments
            .iter()
            .find(|s| s.current() == ".")
            .unwrap();
        assert_eq!(zh_dot.candidates, ["."]);
        e.reset();

        typed(&mut e, "1,000");
        assert_eq!(e.handle_key(&ctrl('k')), converted("1,000"));
        let zh_comma = e
            .conversion()
            .unwrap()
            .segments
            .iter()
            .find(|s| s.current() == ",")
            .unwrap();
        assert_eq!(zh_comma.candidates, [","]);

        let mut half = kuten_engine("halfwidth", "halfwidth");
        typed(&mut half, "3.14");
        half.handle_key(&ctrl('j'));
        assert_eq!(half.display(), "3.14");
        let half_dot = half
            .conversion()
            .unwrap()
            .segments
            .iter()
            .find(|s| s.current() == ".")
            .unwrap();
        assert_eq!(half_dot.candidates, ["."]);
        half.reset();
        typed(&mut half, "1,000");
        half.handle_key(&ctrl('j'));
        assert_eq!(half.display(), "1,000");
        half.reset();
        typed(&mut half, "12.3");
        assert_eq!(half.handle_key(&ctrl('k')), converted("12.3"));
        half.reset();
        typed(&mut half, "1,000");
        assert_eq!(half.handle_key(&ctrl('k')), converted("1,000"));
    }
}
