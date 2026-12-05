//! The composition state machine.
//!
//! The raw keystroke sequence is the only state. Every language derives its
//! own view from it on demand ([`Engine::views`]), so the same keys can be
//! read as gogyo/romaji Japanese, pinyin and English, and Backspace simply
//! removes the last keystroke.

use std::sync::Arc;

use crate::config::{Action, Bindings, Config};
use crate::dict::Dictionary;
use crate::kana::KanaView;
use crate::keys::{Key, KeyEvent};
use crate::layout::{Language, Layouts};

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
    shift_preview_raw: bool,
    comp: Composition,
    dict: Option<Arc<Dictionary>>,
    conv: Option<Conversion>,
}

/// The candidates of an active conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversion {
    pub candidates: Vec<String>,
    pub index: usize,
}

impl Conversion {
    pub fn current(&self) -> &str {
        &self.candidates[self.index]
    }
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
            shift_preview_raw: config.shift_preview_raw,
            comp: Composition::default(),
            dict: None,
            conv: None,
        }
    }

    /// Sets the kana-kanji dictionary. Without one, conversion offers only
    /// hiragana and katakana.
    pub fn set_dictionary(&mut self, dict: Option<Arc<Dictionary>>) {
        self.dict = dict;
    }

    pub fn dictionary(&self) -> Option<&Arc<Dictionary>> {
        self.dict.as_ref()
    }

    /// The active conversion, if any.
    pub fn conversion(&self) -> Option<&Conversion> {
        self.conv.as_ref()
    }

    /// Replaces the settings, keeping the current composition.
    pub fn set_config(&mut self, config: Config) {
        self.layouts = config.layouts;
        self.bindings = config.bindings;
        self.shift_preview_raw = config.shift_preview_raw;
    }

    pub fn layouts(&self) -> &Layouts {
        &self.layouts
    }

    pub fn composition(&self) -> &Composition {
        &self.comp
    }

    pub fn is_composing(&self) -> bool {
        !self.comp.is_empty()
    }

    /// Drops the composition (e.g. when the application ended it).
    pub fn reset(&mut self) {
        self.comp.clear();
        self.conv = None;
    }

    /// Every language's view of the current raw keys.
    pub fn views(&self) -> Views {
        let raw = self.comp.raw();
        let jkeys = self.layouts.japanese.keymap.apply(raw);
        let japanese = match &self.layouts.japanese.table {
            Some(t) => t.convert(&jkeys),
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

    /// The text shown in the composition: the selected candidate while
    /// converting, otherwise the Japanese view.
    pub fn display(&self) -> String {
        match &self.conv {
            Some(c) => c.current().to_string(),
            None => self.views().japanese.to_string(),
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

    /// Whether Shift-held compositions should preview the raw English view.
    pub fn shift_preview_raw(&self) -> bool {
        self.shift_preview_raw
    }

    /// Text to show in the composition. If `shift_preview_raw` is on and
    /// `shift_held`, this is the English view (what Shift+Enter would commit).
    /// Does not change engine state.
    pub fn preview_text(&self, shift_held: bool) -> String {
        if shift_held && self.shift_preview_raw {
            self.views().english
        } else {
            self.display()
        }
    }

    /// The text committed by [`Action::Commit`]. Milestone 1: the Japanese
    /// view with its pending tail resolved.
    pub fn commit_text(&self) -> String {
        let jkeys = self.layouts.japanese.keymap.apply(self.comp.raw());
        match &self.layouts.japanese.table {
            Some(t) => t.convert_finished(&jkeys).to_string(),
            None => jkeys,
        }
    }

    /// Classifies a key without changing state. Must agree with
    /// [`handle_key`](Self::handle_key) on whether the key is consumed.
    pub fn test_key(&self, ev: &KeyEvent) -> bool {
        self.classify(ev).is_some()
    }

    fn classify(&self, ev: &KeyEvent) -> Option<Step> {
        if self.is_composing() {
            if let Some(a) = self.bindings.lookup(ev) {
                return Some(Step::Action(a));
            }
        }
        if ev.mods.has_command() {
            return None;
        }
        match ev.key {
            Key::Char(c) if is_input_char(c) => Some(Step::Insert(c)),
            // While composing, swallow other plain keys so they do not move
            // the caret out of the composition.
            _ if self.is_composing() => Some(Step::Ignore),
            _ => None,
        }
    }

    /// Feeds a key press.
    pub fn handle_key(&mut self, ev: &KeyEvent) -> Response {
        let Some(step) = self.classify(ev) else {
            return Response::NotHandled;
        };
        match step {
            Step::Insert(c) => {
                if let Some(conv) = self.conv.take() {
                    // Typing while a candidate is selected commits it.
                    let text = conv.current().to_string();
                    self.comp.clear();
                    self.comp.push(c);
                    return Response::CommitAndUpdate {
                        text,
                        display: self.display(),
                    };
                }
                self.comp.push(c);
                self.update()
            }
            Step::Ignore => self.update(),
            Step::Action(a) => self.act(a),
        }
    }

    fn update(&self) -> Response {
        Response::Update {
            display: self.display(),
            converted: self.conv.is_some(),
        }
    }

    fn start_conversion(&mut self) {
        let candidates = self.candidates();
        if !candidates.is_empty() {
            self.conv = Some(Conversion {
                candidates,
                index: 0,
            });
        }
    }

    fn cycle(&mut self, forward: bool) {
        if let Some(c) = self.conv.as_mut() {
            let n = c.candidates.len();
            c.index = if forward {
                (c.index + 1) % n
            } else {
                (c.index + n - 1) % n
            };
        }
    }

    fn act(&mut self, action: Action) -> Response {
        let converting = self.conv.is_some();
        match action {
            Action::ConvertAuto | Action::ConvertJapanese | Action::NextCandidate => {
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
            // Chinese conversion arrives in a later milestone.
            Action::ConvertChinese => self.update(),
            Action::Commit => {
                let text = match self.conv.take() {
                    Some(c) => c.current().to_string(),
                    None => self.commit_text(),
                };
                self.comp.clear();
                Response::Commit { text }
            }
            Action::CommitEnglish => {
                let text = self.views().english;
                self.reset();
                Response::Commit { text }
            }
            Action::Backspace | Action::Cancel if converting => {
                self.conv = None;
                self.update()
            }
            Action::Backspace => {
                self.comp.pop();
                if self.comp.is_empty() {
                    Response::Cancel
                } else {
                    self.update()
                }
            }
            Action::Cancel => {
                self.comp.clear();
                Response::Cancel
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Insert(char),
    Ignore,
    Action(Action),
}

/// Characters that start or extend a composition: printable ASCII except
/// space.
fn is_input_char(c: char) -> bool {
    c.is_ascii_graphic()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Modifiers;
    use std::path::Path;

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
        let mut e = Engine::default();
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
        let mut e = Engine::default();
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
        let mut e = Engine::default();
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
    fn shift_enter_commits_raw_english() {
        let mut e = Engine::default();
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
        let mut e = Engine::default();
        typed(&mut e, "ha");
        assert_eq!(e.display(), "か");
        assert_eq!(e.preview_text(false), "か");
        assert_eq!(e.preview_text(true), "ha");
        assert_eq!(e.composition().raw_string(), "ha");
        assert_eq!(e.display(), "か");

        let cfg = Config::from_toml_str("shift_preview_raw = false\n", Path::new(".")).unwrap();
        e.set_config(cfg);
        assert_eq!(e.preview_text(true), "か");
    }

    #[test]
    fn raw_keys_survive_for_all_languages() {
        let mut e = Engine::default();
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
            "[layout.japanese]\ntable = \"builtin:romaji\"\n",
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
        let mut e = Engine::default();
        e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
        e
    }

    #[test]
    fn space_converts_and_cycles() {
        let mut e = with_fixture();
        typed(&mut e, "hal"); // かl -> 仮名
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Space)),
            converted("仮名")
        );
        let n = e.conversion().unwrap().candidates.len();
        assert!(n >= 2);
        let second = e.conversion().unwrap().candidates[1].clone();
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Space)),
            converted(&second)
        );
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Up)), converted("仮名"));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "仮名".into()
            }
        );
        assert!(!e.is_composing());
    }

    #[test]
    fn shift_preview_while_converting_shows_raw_keys() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        e.handle_key(&KeyEvent::plain(Key::Space));
        assert_eq!(e.display(), "仮名");
        assert_eq!(e.preview_text(true), "hal");
        // Preview is display-only: the selected candidate is unchanged.
        assert_eq!(e.display(), "仮名");
        assert!(e.conversion().is_some());
        // Shift+Space is previous candidate, not a raw commit.
        let n = e.conversion().unwrap().candidates.len();
        assert!(n >= 2);
        let last = e.conversion().unwrap().candidates[n - 1].clone();
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
            converted(&last)
        );
        assert_eq!(e.display(), last);
        assert_eq!(e.preview_text(true), "hal");
        assert_eq!(e.preview_text(false), last);
    }

    #[test]
    fn ralt_converts_like_space() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::RAlt)), converted("仮名"));
    }

    #[test]
    fn escape_and_backspace_leave_conversion() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        e.handle_key(&KeyEvent::plain(Key::Space));
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Escape)), update("かl"));
        e.handle_key(&KeyEvent::plain(Key::Space));
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Backspace)),
            update("かl")
        );
        assert!(e.is_composing());
    }

    #[test]
    fn typing_while_converting_commits() {
        let mut e = with_fixture();
        typed(&mut e, "hal");
        e.handle_key(&KeyEvent::plain(Key::Space));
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
        let mut e = Engine::default();
        typed(&mut e, "hala");
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Space)),
            converted("かな")
        );
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Space)),
            converted("カナ")
        );
    }

    #[test]
    fn test_key_agrees_with_handle_key() {
        let e0 = Engine::default();
        let mut composing = Engine::default();
        typed(&mut composing, "h");
        let events = [
            KeyEvent::ch('a'),
            KeyEvent::plain(Key::Space),
            KeyEvent::plain(Key::Enter),
            KeyEvent::plain(Key::Tab),
            KeyEvent::new(Key::Enter, Modifiers::shift()),
        ];
        for base in [e0, composing] {
            for ev in events {
                let mut e = base.clone();
                let tested = e.test_key(&ev);
                let handled = e.handle_key(&ev) != Response::NotHandled;
                assert_eq!(tested, handled, "{ev:?}");
            }
        }
    }
}
