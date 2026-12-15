//! Key-sequence tests of the text service logic ([`crate::flow`]) against a
//! mock document, on any OS.
//!
//! [`Ime`] plays the TSF side the way `service.rs` does: `OnTestKeyDown`
//! (`Engine::test_key`), then `OnKeyDown` (`flow::key_edit`), then an edit
//! session (`flow::apply_edit`). [`App`] plays the application: it owns the
//! text, the caret and the composition range, and receives every key the
//! IME does not eat (Ctrl chords become "shortcuts", like Notepad's Ctrl+O).
//!
//! Every key press also checks invariants: the composition shows exactly
//! what the engine says (never a hint), the engine and the document agree
//! on whether a composition is open, and `test_key` agrees with
//! `handle_key`.

use std::path::Path;
use std::sync::Arc;

use sanmi_engine::dict::{Builder, FLAG_ATTACH};
use sanmi_engine::zh::ZhBuilder;
use sanmi_engine::{
    Config, Dictionary, EnDictionary, Engine, Key, KeyEvent, Language, Learner, Modifiers,
    Response, SegmentView, UserDict, ZhDictionary,
};

use crate::flow::{self, Document, Style};

// ---------------------------------------------------------------------------
// Mock application
// ---------------------------------------------------------------------------

/// What an application such as Notepad holds: text, caret, composition.
#[derive(Default)]
struct App {
    text: Vec<char>,
    caret: usize,
    /// `[start, end)` of the composition owned by the IME.
    comp: Option<(usize, usize)>,
    style: Option<Style>,
    segments: Option<Vec<SegmentView>>,
    hints_shown: bool,
    candidates_shown: bool,
    /// Ctrl/Alt chords the application received.
    shortcuts: Vec<String>,
    /// Compositions started (one per word typed, not one per letter).
    compositions_started: usize,
    /// Like Notepad: the application ends the composition itself when an
    /// edit leaves the caret anywhere but at the end of the composition.
    strict_caret: bool,
}

impl App {
    fn committed(&self) -> String {
        match self.comp {
            Some((s, e)) => self.text[..s].iter().chain(&self.text[e..]).collect(),
            None => self.text.iter().collect(),
        }
    }

    fn composition(&self) -> Option<String> {
        self.comp.map(|(s, e)| self.text[s..e].iter().collect())
    }

    /// A key the IME did not eat.
    fn receive(&mut self, ev: &KeyEvent) {
        if ev.mods.has_command() {
            self.shortcuts.push(format!("{:?}", ev.key));
            return;
        }
        let insert = match ev.key {
            Key::Char(c) => Some(c),
            Key::Space => Some(' '),
            Key::Enter => Some('\n'),
            Key::Tab => Some('\t'),
            Key::Backspace => {
                if self.caret > 0 {
                    self.caret -= 1;
                    self.text.remove(self.caret);
                    self.shift_comp(self.caret, -1);
                }
                None
            }
            _ => None,
        };
        if let Some(c) = insert {
            self.text.insert(self.caret, c);
            self.shift_comp(self.caret, 1);
            self.caret += 1;
        }
    }

    /// Keeps the composition range in place after an application edit at
    /// `at` (only edits before it move it).
    fn shift_comp(&mut self, at: usize, delta: isize) {
        if let Some((s, e)) = self.comp.as_mut() {
            if at < *s {
                *s = s.saturating_add_signed(delta);
                *e = e.saturating_add_signed(delta);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The TSF side
// ---------------------------------------------------------------------------

struct Ime {
    engine: Engine,
    app: App,
    /// Broken invariants, as readable messages.
    problems: Vec<String>,
    /// Shift held for the next key (the Shift preview).
    shift: bool,
    /// The keyboard open/close state (sanmi starts open).
    open: bool,
}

/// [`Document`] over the mock application, as `TsfDocument` is over TSF.
struct View<'a> {
    app: &'a mut App,
    engine: &'a mut Engine,
}

impl Document for View<'_> {
    type Error = String;

    fn has_composition(&self) -> bool {
        self.app.comp.is_some()
    }

    fn start_composition(&mut self) -> Result<(), String> {
        if self.app.comp.is_some() {
            return Err("StartComposition while a composition is open".into());
        }
        self.app.comp = Some((self.app.caret, self.app.caret));
        self.app.compositions_started += 1;
        Ok(())
    }

    fn set_composition_text(&mut self, text: &str, style: Style) -> Result<(), String> {
        let (s, e) = self.app.comp.ok_or("SetText without a composition")?;
        let new: Vec<char> = text.chars().collect();
        let n = new.len();
        self.app.text.splice(s..e, new);
        self.app.comp = Some((s, s + n));
        self.app.caret = s + n;
        self.app.style = Some(style);
        Ok(())
    }

    fn mark_segments(&mut self, segments: &[SegmentView]) -> Result<(), String> {
        let shown = self
            .app
            .composition()
            .ok_or("segments without a composition")?;
        let joined: String = segments.iter().map(|s| s.text.as_str()).collect();
        if shown != joined {
            return Err(format!("segments {joined:?} do not match {shown:?}"));
        }
        if segments.iter().filter(|s| s.focused).count() != 1 {
            return Err(format!("not exactly one focused phrase: {segments:?}"));
        }
        self.app.segments = Some(segments.to_vec());
        self.app.candidates_shown = true;
        Ok(())
    }

    fn clear_composition(&mut self) -> Result<(), String> {
        self.set_composition_text("", Style::Input)
    }

    fn end_composition(&mut self) -> Result<(), String> {
        self.app
            .comp
            .take()
            .ok_or("EndComposition without a composition")?;
        self.app.style = None;
        self.app.segments = None;
        Ok(())
    }

    fn final_text(&self) -> Option<String> {
        Some(self.engine.final_text())
    }

    fn learn_and_reset_engine(&mut self) {
        self.engine.learn_conversion();
        self.engine.reset();
    }

    fn show_hints(&mut self) {
        self.app.hints_shown = !self.engine.hints(false).is_empty();
    }

    fn hide_hints(&mut self) {
        self.app.hints_shown = false;
    }

    fn hide_candidates(&mut self) {
        self.app.candidates_shown = false;
        self.app.segments = None;
    }
}

impl Ime {
    fn new(engine: Engine) -> Self {
        Ime {
            engine,
            app: App::default(),
            problems: Vec::new(),
            shift: false,
            open: true,
        }
    }

    fn view(&mut self) -> View<'_> {
        View {
            app: &mut self.app,
            engine: &mut self.engine,
        }
    }

    /// One key press, as TSF delivers it.
    fn press(&mut self, ev: KeyEvent) -> &mut Self {
        // OnTestKeyDown / OnKeyDown: the toggle key and the closed state
        // come before the engine.
        match flow::route_key(&self.engine, self.open, &ev) {
            flow::KeyRoute::Toggle => {
                let open = !self.open;
                self.set_open(open);
                self.check(ev);
                return self;
            }
            flow::KeyRoute::Application => {
                if self.engine.is_composing() || self.app.comp.is_some() {
                    self.problems
                        .push(format!("{ev:?}: composing while the IME is off"));
                }
                self.engine.forget_context();
                self.app.receive(&ev);
                return self;
            }
            flow::KeyRoute::Engine => {}
        }
        let composing = self.engine.is_composing();
        // OnTestKeyDown must agree with OnKeyDown, or a key is eaten without
        // effect (or leaks to the application).
        let tested = self.engine.test_key(&ev);
        let probe = self.engine.clone().handle_key(&ev);
        if tested != (probe != Response::NotHandled) {
            self.problems.push(format!(
                "{ev:?}: OnTestKeyDown says {tested}, OnKeyDown would answer {probe:?}"
            ));
        }
        if !tested {
            if composing && ev.mods.ctrl && is_conversion_chord(&ev) {
                self.problems
                    .push(format!("{ev:?} reached the application while composing"));
            }
            // service.rs `test_key`: the application's key.
            self.engine.forget_context();
            self.app.receive(&ev);
            return self.after(ev);
        }
        // OnKeyDown
        let Some(edit) = flow::key_edit(&mut self.engine, &ev, self.shift) else {
            self.app.receive(&ev);
            return self.after(ev);
        };
        // The edit session.
        if let Err(e) = flow::apply_edit(&mut self.view(), edit) {
            self.problems.push(format!("{ev:?}: edit failed: {e}"));
            // service.rs: abandon_composition
            self.engine.reset();
            self.app.comp = None;
        }
        self.after(ev)
    }

    fn after(&mut self, ev: KeyEvent) -> &mut Self {
        if self.app.strict_caret {
            if let Some((_, e)) = self.app.comp {
                if self.app.caret != e {
                    self.app_terminates();
                }
            }
        }
        self.check(ev);
        self
    }

    fn check(&mut self, ev: KeyEvent) {
        if self.engine.is_composing() != self.app.comp.is_some() {
            self.problems.push(format!(
                "after {ev:?}: engine composing = {}, document composition = {:?}",
                self.engine.is_composing(),
                self.app.composition()
            ));
        }
        if let Some(shown) = self.app.composition() {
            let expected = match self.engine.segment_view() {
                Some(s) => s.iter().map(|s| s.text.as_str()).collect(),
                None => self.engine.preview_text(self.shift),
            };
            if shown != expected {
                self.problems.push(format!(
                    "after {ev:?}: composition shows {shown:?}, engine says {expected:?}"
                ));
            }
        }
    }

    fn typ(&mut self, s: &str) -> &mut Self {
        for c in s.chars() {
            let ev = match c {
                ' ' => KeyEvent::plain(Key::Space),
                c if c.is_ascii_uppercase() => KeyEvent::new(Key::Char(c), Modifiers::shift()),
                c => KeyEvent::ch(c),
            };
            self.press(ev);
        }
        self
    }

    fn key(&mut self, key: Key) -> &mut Self {
        self.press(KeyEvent::plain(key))
    }

    /// Ctrl+letter as keyconv delivers it (the lowercase letter + Ctrl).
    fn ctrl(&mut self, c: char) -> &mut Self {
        self.press(ctrl(c))
    }

    fn shift_key(&mut self, key: Key) -> &mut Self {
        self.press(KeyEvent::new(key, Modifiers::shift()))
    }

    /// The open/close compartment changed (the toggle key, or another
    /// program). Closing commits what is shown, like focus loss.
    fn set_open(&mut self, open: bool) -> &mut Self {
        let change = flow::open_close_change(self.open, open);
        self.open = open;
        if change == flow::OpenClose::Closed {
            self.focus_lost();
        }
        self
    }

    /// Focus moves away: `OnSetFocus` -> `finish_composition`.
    fn focus_lost(&mut self) -> &mut Self {
        // service.rs `finish_composition`.
        self.engine.forget_context();
        let mut view = self.view();
        view.hide_candidates();
        view.hide_hints();
        if self.app.comp.is_none() {
            self.engine.reset();
        } else if let Err(e) = flow::apply_edit(&mut self.view(), flow::Edit::Terminate) {
            self.problems.push(format!("focus lost: {e}"));
            self.engine.reset();
            self.app.comp = None;
        }
        self.check(KeyEvent::plain(Key::F(24)));
        self
    }

    /// The application ends the composition: `OnCompositionTerminated`.
    fn app_terminates(&mut self) {
        // service.rs: a registration line is replaced by what was shown
        // before Ctrl+R.
        if self.engine.is_registering() {
            let text = self.engine.final_text();
            let _ = self.view().set_composition_text(&text, Style::Committed);
        }
        self.app.comp = None;
        self.app.style = None;
        self.app.segments = None;
        self.app.hints_shown = false;
        self.app.candidates_shown = false;
        // service.rs: the shown conversion stays in the document; learn it.
        self.engine.learn_conversion();
        self.engine.reset();
    }

    #[track_caller]
    fn assert_ok(&self) {
        assert!(self.problems.is_empty(), "{:#?}", self.problems);
    }

    #[track_caller]
    fn assert_doc(&self, committed: &str, composition: Option<&str>) {
        self.assert_ok();
        assert_eq!(self.app.committed(), committed, "committed text");
        assert_eq!(
            self.app.composition().as_deref(),
            composition,
            "composition"
        );
    }
}

fn ctrl(c: char) -> KeyEvent {
    let mods = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    KeyEvent::new(Key::Char(c), mods)
}

fn is_conversion_chord(ev: &KeyEvent) -> bool {
    matches!(
        ev.key,
        Key::Char('j' | 'k' | 'e' | 'i' | 'o' | 'r' | 'n' | 'p')
    )
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A tiny Japanese dictionary (same shape as the engine's test fixture).
/// POS ids: 0 BOS/EOS, 1 noun, 2 particle, 3 verb, 4 unknown.
fn ja_dict() -> Arc<Dictionary> {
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
    b.add("かんじ", 1, 1, 1000, "漢字");
    b.add("かんじ", 1, 1, 1500, "感じ");
    b.add("に", 2, 2, 100, "に");
    b.add("へんかん", 1, 1, 1000, "変換");
    b.add("する", 3, 3, 500, "する");
    b.add("こんにちわ", 1, 1, 1000, "今日わ");
    b.add("がつ", 1, 1, 800, "月");
    Arc::new(Dictionary::from_bytes(b.build().unwrap()).unwrap())
}

fn zh_dict() -> Arc<ZhDictionary> {
    let mut b = ZhBuilder::new();
    for (r, c, s) in [
        ("ni hao", 1100, "你好"),
        ("ni", 700, "你"),
        ("hao", 700, "好"),
        ("wo", 500, "我"),
        ("ai", 900, "爱"),
        ("bei jing", 800, "北京"),
        ("bei", 800, "被"),
        ("jing", 900, "经"),
        ("a", 300, "啊"),
        ("yue", 700, "月"),
    ] {
        let syl: Vec<&str> = r.split(' ').collect();
        b.add(&syl, c, s);
    }
    Arc::new(ZhDictionary::from_bytes(b.build().unwrap()).unwrap())
}

/// Settings from `toml` over the defaults (`raw` display, `ja+zh` hints,
/// gogyo), with both dictionaries.
fn en_dict() -> Arc<EnDictionary> {
    let words: [(&str, u64); 5] = [
        ("the", 23_000_000),
        ("receive", 88_000),
        ("hello", 33_000),
        ("world", 800_000),
        ("don't", 300_000),
    ];
    Arc::new(EnDictionary::from_entries(words.iter().map(|(w, c)| (w.to_string(), *c))).unwrap())
}

fn ime_with(toml: &str) -> Ime {
    let mut e = Engine::new(Config::from_toml_str(toml, Path::new(".")).unwrap());
    e.set_dictionary(Some(ja_dict()));
    e.set_chinese_dictionary(Some(zh_dict()));
    e.set_english_dictionary(Some(en_dict()));
    e.set_user_dict(Some(UserDict::in_memory().shared()));
    Ime::new(e)
}

/// gogyo for Japanese: these scenarios type gogyo keys.
fn ime() -> Ime {
    ime_with(GOGYO)
}

const GOGYO: &str = "[layout.japanese]\ntable = \"builtin:gogyo\"\n";

/// こんにちわ in gogyo.
const KONNICHIWA: &str = "hgnlsksma";
/// かんじにへんかんする in gogyo.
const KANJI_NI_HENKAN_SURU: &str = "hanusls;fnhanjdbd";

// ---------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------

#[test]
fn fixtures_read_as_expected() {
    let mut i = ime();
    i.typ(KONNICHIWA);
    assert_eq!(i.engine.kana_text(), "こんにちわ");
    let mut i = ime();
    i.typ(KANJI_NI_HENKAN_SURU);
    assert_eq!(i.engine.kana_text(), "かんじにへんかんする");
}

#[test]
fn raw_typing_is_one_composition() {
    let mut i = ime();
    i.typ("hello");
    i.assert_doc("", Some("hello"));
    assert_eq!(
        i.app.compositions_started, 1,
        "one composition, not one per letter"
    );
    assert_eq!(i.app.style, Some(Style::Input));
    i.key(Key::Enter);
    i.assert_doc("hello", None);
}

/// The PR #13 (a1bcc22) bug: the first candidates were written into the
/// composition as `a (あ / 啊)`, and Notepad committed them with every
/// keystroke. Hints are display-only (floating windows); the document must
/// only ever hold the typed keys.
#[test]
fn hints_never_reach_the_document() {
    for hint in ["ja+zh", "ja", "zh", "kana"] {
        let mut i = ime_with(&format!("{GOGYO}[display]\nhint = \"{hint}\"\n"));
        i.app.strict_caret = true;
        for (n, c) in "ahao".chars().enumerate() {
            i.typ(&c.to_string());
            let typed: String = "ahao".chars().take(n + 1).collect();
            i.assert_doc("", Some(&typed));
        }
        assert!(i.app.hints_shown, "{hint}: hints are shown (floating)");
        assert_eq!(i.app.compositions_started, 1, "{hint}");
        i.key(Key::Enter);
        i.assert_doc("ahao", None);
        assert!(!i.app.hints_shown, "{hint}: hints hidden after commit");
        let text: String = i.app.text.iter().collect();
        assert!(!text.contains('('), "{hint}: {text:?}");
    }
}

#[test]
fn space_is_a_literal_space() {
    let mut i = ime();
    i.typ("hello world nihao");
    i.assert_doc("hello world ", Some("nihao"));
    i.key(Key::Enter);
    i.assert_doc("hello world nihao", None);
    // Space with nothing composed: the application types it.
    i.key(Key::Space);
    i.assert_doc("hello world nihao ", None);
}

#[test]
fn enter_commits_only_the_typed_keys() {
    let mut i = ime();
    i.typ("nihao");
    assert!(i.app.hints_shown);
    i.key(Key::Enter);
    i.assert_doc("nihao", None);
    // Enter with nothing composed is the application's (a new line).
    i.key(Key::Enter);
    i.assert_doc("nihao\n", None);
}

#[test]
fn ctrl_j_converts_without_committing() {
    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('j');
    i.assert_doc("", Some("今日わ"));
    assert_eq!(i.app.style, Some(Style::Segment));
    assert!(i.app.candidates_shown);
    assert!(!i.app.hints_shown);
    i.key(Key::Enter);
    i.assert_doc("今日わ", None);
    assert!(!i.app.candidates_shown);
}

#[test]
fn ctrl_k_converts_without_committing() {
    let mut i = ime();
    i.typ("nihao").ctrl('k');
    i.assert_doc("", Some("你好"));
    i.key(Key::Enter);
    i.assert_doc("你好", None);
}

#[test]
fn the_indicator_mode_follows_the_conversion_language() {
    use crate::mode::Mode;
    let mut i = ime();
    // Nothing converted yet: no conversion language to show.
    i.typ(KONNICHIWA);
    assert_eq!(Mode::of_engine(&i.engine), None);
    i.ctrl('j');
    assert_eq!(Mode::of_engine(&i.engine), Some(Mode::Japanese));
    i.key(Key::Enter);
    // Committed: nothing in progress, the shown mode stays what it was.
    assert_eq!(Mode::of_engine(&i.engine), None);
    i.typ("nihao").ctrl('k');
    assert_eq!(Mode::of_engine(&i.engine), Some(Mode::Chinese));
    i.key(Key::Enter);
    i.typ("hello").ctrl('e');
    assert_eq!(Mode::of_engine(&i.engine), Some(Mode::English));
    i.key(Key::Enter);
    // Katakana conversion is Japanese.
    i.typ(KONNICHIWA).ctrl('i');
    assert_eq!(Mode::of_engine(&i.engine), Some(Mode::Japanese));
}

#[test]
fn katakana_chords_convert_without_committing() {
    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('i');
    i.assert_doc("", Some("コンニチワ"));
    i.key(Key::Enter);
    i.assert_doc("コンニチワ", None);

    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('o');
    i.assert_doc("", Some("ｺﾝﾆﾁﾜ"));
    i.key(Key::Enter);
    i.assert_doc("ｺﾝﾆﾁﾜ", None);
}

#[test]
fn ctrl_u_converts_hiragana_without_committing() {
    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('u');
    i.assert_doc("", Some("こんにちわ"));
    i.key(Key::Enter);
    i.assert_doc("こんにちわ", None);

    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('j');
    i.assert_doc("", Some("今日わ"));
    i.ctrl('u');
    i.assert_doc("", Some("こんにちわ"));
    i.ctrl('i');
    i.assert_doc("", Some("コンニチワ"));
    i.key(Key::Enter);
    i.assert_doc("コンニチワ", None);

    let mut i = ime();
    i.ctrl('u');
    i.assert_doc("", None);
    assert_eq!(i.app.shortcuts, ["Char('u')"]);
}

#[test]
fn ctrl_e_goes_back_to_the_keys() {
    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('j').ctrl('e');
    i.assert_doc("", Some(KONNICHIWA));
    i.key(Key::Enter);
    i.assert_doc(KONNICHIWA, None);
}

/// Spelling correction is only ever a candidate: typing and Enter keep the
/// typed spelling, Ctrl+E shows it first, and only a further Ctrl+E selects
/// the correction.
#[test]
fn ctrl_e_offers_corrections_raw_first() {
    let mut i = ime();
    i.typ("teh");
    i.assert_doc("", Some("teh"));
    i.ctrl('e');
    i.assert_doc("", Some("teh"));
    assert!(i.app.candidates_shown);
    i.key(Key::Enter);
    i.assert_doc("teh", None);
    assert!(i.app.shortcuts.is_empty(), "{:?}", i.app.shortcuts);

    // Down moves to the correction (Ctrl+E again changes nothing since
    // 0.13.1); Enter commits it.
    let mut i = ime();
    i.typ("teh").ctrl('e').key(Key::Down);
    i.assert_doc("", Some("the"));
    i.key(Key::Enter);
    i.assert_doc("the", None);

    // Capitalization is kept.
    let mut i = ime();
    i.typ("Teh").ctrl('e').key(Key::Down);
    i.assert_doc("", Some("The"));
    i.key(Key::Enter);
    i.assert_doc("The", None);
    let mut i = ime();
    i.typ("RECIEVE").ctrl('e').key(Key::Down);
    i.assert_doc("", Some("RECEIVE"));
}

#[test]
fn english_correction_only_covers_the_last_word_and_does_not_commit() {
    let mut i = ime();
    i.typ("hello ").typ("wrold").ctrl('e').key(Key::Down);
    i.assert_doc("hello ", Some("world"));
    // Typing on commits the selected word, like any conversion.
    i.typ("x");
    i.assert_doc("hello world", Some("x"));
}

#[test]
fn known_english_words_are_left_alone() {
    let mut i = ime();
    i.typ("hello").ctrl('e').key(Key::Down);
    i.assert_doc("", Some("hello"));
    i.key(Key::Enter);
    i.assert_doc("hello", None);
    let mut i = ime();
    i.typ("dont").ctrl('e').key(Key::Down);
    i.assert_doc("", Some("don't"));
}

#[test]
fn conversion_chords_are_eaten_while_composing() {
    for c in ['j', 'k', 'e', 'i', 'o'] {
        let mut i = ime();
        i.typ("nihao").ctrl(c);
        i.assert_ok();
        assert!(
            i.app.shortcuts.is_empty(),
            "Ctrl+{c}: {:?}",
            i.app.shortcuts
        );
        assert!(i.app.comp.is_some(), "Ctrl+{c} must not commit");
        assert_eq!(i.app.committed(), "", "Ctrl+{c} must not commit");
    }
}

#[test]
fn chords_go_to_the_application_when_not_composing() {
    let mut i = ime();
    i.ctrl('o').ctrl('s').ctrl('j');
    i.assert_doc("", None);
    assert_eq!(i.app.shortcuts, ["Char('o')", "Char('s')", "Char('j')"]);
    // Chords that are not sanmi's go to the application while composing too.
    let mut i = ime();
    i.typ("abc").ctrl('s');
    i.assert_ok();
    assert_eq!(i.app.shortcuts, ["Char('s')"]);
}

#[test]
fn shift_enter_while_converting_commits_the_conversion() {
    let mut i = ime();
    i.typ("nihao").ctrl('k');
    i.shift_key(Key::Enter);
    i.assert_doc("你好", None);
}

/// What Shift shows is what Shift+Enter commits.
#[test]
fn shift_enter_commits_what_the_shift_preview_shows() {
    for (mode, shown) in [
        ("convert", "今日わ"),
        ("kana", "こんにちわ"),
        ("raw", KONNICHIWA),
        ("off", KONNICHIWA),
    ] {
        let mut i = ime_with(&format!("shift_preview = \"{mode}\"\n{GOGYO}"));
        i.typ(KONNICHIWA);
        // Shift held: the composition shows the preview.
        i.shift = true;
        let edit = flow::preview_edit(Some(&i.engine), true);
        flow::apply_edit(&mut i.view(), edit).unwrap();
        i.shift = false;
        i.assert_doc("", Some(if mode == "off" { KONNICHIWA } else { shown }));
        // Shift+Enter (Shift held for the key) commits exactly that.
        i.shift_key(Key::Enter);
        i.assert_doc(shown, None);
    }
}

#[test]
fn enter_without_shift_commits_the_typed_keys() {
    let mut i = ime();
    i.typ(KONNICHIWA).key(Key::Enter);
    i.assert_doc(KONNICHIWA, None);
}

#[test]
fn typing_after_a_conversion_commits_it() {
    let mut i = ime();
    i.typ("nihao").ctrl('k').typ("a");
    i.assert_doc("你好", Some("a"));
    assert_eq!(i.app.compositions_started, 2);
    i.key(Key::Enter);
    i.assert_doc("你好a", None);
}

#[test]
fn japanese_segments_move_and_resize() {
    let mut i = ime();
    i.typ(KANJI_NI_HENKAN_SURU).ctrl('j');
    i.assert_doc("", Some("漢字に変換する"));
    let segs = i.app.segments.clone().unwrap();
    assert!(segs.len() >= 2, "{segs:?}");
    assert!(segs[0].focused);
    i.key(Key::Right);
    i.assert_ok();
    let segs = i.app.segments.clone().unwrap();
    assert!(!segs[0].focused && segs[1].focused, "{segs:?}");
    i.key(Key::Left);
    i.shift_key(Key::Right);
    i.assert_ok();
    assert_ne!(i.app.segments.clone().unwrap()[0].text, "漢字");
    i.shift_key(Key::Left);
    i.assert_ok();
    assert_eq!(
        i.app.committed(),
        "",
        "moving between phrases commits nothing"
    );
    i.key(Key::Down);
    i.assert_ok();
    assert_eq!(i.app.committed(), "");
    i.key(Key::Enter);
    i.assert_ok();
    assert!(i.app.comp.is_none());
    assert!(
        i.app.committed().ends_with("に変換する"),
        "{}",
        i.app.committed()
    );
}

#[test]
fn chinese_segments_move_and_resize() {
    let mut i = ime();
    i.typ("woaibeijing").ctrl('k');
    i.assert_doc("", Some("我爱北京"));
    let segs = i.app.segments.clone().unwrap();
    assert!(segs.len() >= 2, "{segs:?}");
    i.key(Key::Right).key(Key::Right);
    i.assert_ok();
    let segs = i.app.segments.clone().unwrap();
    assert!(!segs[0].focused, "{segs:?}");
    i.shift_key(Key::Left);
    i.assert_ok();
    i.shift_key(Key::Right);
    i.assert_ok();
    assert_eq!(i.app.committed(), "");
    i.key(Key::Enter);
    i.assert_doc("我爱北京", None);
}

#[test]
fn backspace_edits_then_cancels_then_goes_to_the_app() {
    let mut i = ime();
    i.typ("x").key(Key::Enter);
    i.typ("abc").key(Key::Backspace);
    i.assert_doc("x", Some("ab"));
    i.key(Key::Backspace).key(Key::Backspace);
    i.assert_doc("x", None);
    // Nothing composed: the application deletes the previous character.
    i.key(Key::Backspace);
    i.assert_doc("", None);
}

#[test]
fn backspace_in_a_conversion_goes_back_to_the_keys() {
    let mut i = ime();
    i.typ("nihao").ctrl('k').key(Key::Backspace);
    i.assert_doc("", Some("nihao"));
}

#[test]
fn escape_discards_the_composition() {
    let mut i = ime();
    i.typ("zzz").key(Key::Escape);
    i.assert_doc("", None);
    i.typ("ok").key(Key::Enter);
    i.assert_doc("ok", None);
}

#[test]
fn focus_loss_keeps_what_is_shown() {
    let mut i = ime();
    i.typ("abc").focus_lost();
    i.assert_doc("abc", None);
    assert!(!i.engine.is_composing());

    let mut i = ime();
    i.typ("nihao").ctrl('k').focus_lost();
    i.assert_doc("你好", None);
    assert!(!i.app.candidates_shown);

    // Nothing composed: nothing happens.
    let mut i = ime();
    i.focus_lost();
    i.assert_doc("", None);
}

#[test]
fn application_ending_the_composition() {
    let mut i = ime();
    i.typ("abc");
    i.app_terminates();
    i.typ("de").key(Key::Enter);
    i.assert_doc("abcde", None);
    assert_eq!(i.app.compositions_started, 2);
}

#[test]
fn shift_preview_is_display_only() {
    let mut i = ime_with(&format!("shift_preview = \"kana\"\n{GOGYO}"));
    i.typ(KONNICHIWA);
    // Shift held: the kana reading is shown; nothing changes underneath.
    i.shift = true;
    let shown = flow::preview_edit(Some(&i.engine), true);
    flow::apply_edit(&mut i.view(), shown).unwrap();
    i.check(KeyEvent::plain(Key::F(24)));
    i.assert_doc("", Some("こんにちわ"));
    // Focus lost with Shift held: the typed keys stay, not the preview.
    i.focus_lost();
    i.shift = false;
    i.assert_doc(KONNICHIWA, None);
}

#[test]
fn shift_shows_the_smart_conversion_by_default_and_releasing_restores() {
    let mut i = ime();
    i.typ(KONNICHIWA);
    i.shift = true;
    let edit = flow::preview_edit(Some(&i.engine), true);
    flow::apply_edit(&mut i.view(), edit).unwrap();
    i.check(KeyEvent::plain(Key::F(24)));
    i.assert_doc("", Some("今日わ"));
    // Nothing is converted underneath: Shift up shows the keys again.
    assert!(i.engine.conversion().is_none());
    i.shift = false;
    let edit = flow::preview_edit(Some(&i.engine), false);
    flow::apply_edit(&mut i.view(), edit).unwrap();
    i.assert_doc("", Some(KONNICHIWA));
    // Shift does not change a conversion that is on.
    i.ctrl('j');
    let before = i.app.composition();
    i.shift = true;
    let edit = flow::preview_edit(Some(&i.engine), true);
    flow::apply_edit(&mut i.view(), edit).unwrap();
    assert_eq!(i.app.composition(), before);
}

#[test]
fn a_whole_line_in_a_strict_application() {
    let mut i = ime();
    i.app.strict_caret = true;
    // Space after `hello` commits it as English; after converting,
    // Shift+Space commits the conversion and types a space (plain Space
    // would go to the next candidate).
    i.typ("hello ")
        .typ(KONNICHIWA)
        .ctrl('j')
        .shift_key(Key::Space)
        .typ("nihao")
        .ctrl('k');
    i.key(Key::Enter);
    i.assert_doc("hello 今日わ 你好", None);
}

/// Picking the second candidate and committing it (Enter, focus loss, or
/// the application ending the composition) makes it the first next time.
#[test]
fn chosen_candidates_are_learned_however_the_conversion_ends() {
    type End = fn(&mut Ime);
    let ends: [(&str, End); 3] = [
        ("Enter", |i| {
            i.key(Key::Enter);
        }),
        ("focus lost", |i| {
            i.focus_lost();
        }),
        ("application", |i| i.app_terminates()),
    ];
    for (name, end) in ends {
        let learner = Learner::in_memory().shared();
        let mut i = ime();
        i.engine.set_learner(Some(learner.clone()));
        i.typ("hanus").ctrl('j');
        i.assert_doc("", Some("漢字"));
        i.key(Key::Down);
        i.assert_doc("", Some("感じ"));
        end(&mut i);
        i.assert_doc("感じ", None);

        let mut i = ime();
        i.engine.set_learner(Some(learner));
        i.typ("hanus").ctrl('j');
        i.assert_ok();
        assert_eq!(i.app.composition().as_deref(), Some("感じ"), "{name}");
    }
}

// ---------------------------------------------------------------------------
// User dictionary: Ctrl+R registration, and Ctrl+N / Ctrl+P
// ---------------------------------------------------------------------------

fn registered(i: &Ime, lang: Language, reading: &str, word: &str) -> bool {
    i.engine
        .user_dict()
        .unwrap()
        .lock()
        .unwrap()
        .entries()
        .contains(lang, reading, word)
}

#[test]
fn ctrl_r_registers_and_commits_only_the_word() {
    let mut i = ime();
    i.app.strict_caret = true;
    i.typ("ok ").typ(KONNICHIWA);
    i.ctrl('r');
    i.assert_doc("ok ", Some("[登録] こんにちわ："));
    assert_eq!(i.app.compositions_started, 2);
    // The word is typed with the usual keys; pieces it commits stay in
    // the registration line.
    i.typ(KANJI_NI_HENKAN_SURU).ctrl('j');
    i.assert_doc("ok ", Some("[登録] こんにちわ：漢字に変換する"));
    assert_eq!(i.app.style, Some(Style::Segment));
    // Enter confirms the conversion into the word and stays in registration.
    i.key(Key::Enter);
    i.assert_doc("ok ", Some("[登録] こんにちわ：漢字に変換する"));
    assert!(i.engine.is_registering());
    // Mid-word Space types a space into the word, not the document.
    i.key(Key::Space).typ("x");
    i.assert_doc("ok ", Some("[登録] こんにちわ：漢字に変換する x"));
    assert_eq!(i.app.style, Some(Style::Segment));
    i.key(Key::Enter);
    i.assert_doc("ok ", Some("[登録] こんにちわ：漢字に変換する x"));
    i.key(Key::Enter);
    i.assert_doc("ok 漢字に変換する x", None);
    assert!(registered(
        &i,
        Language::Japanese,
        "こんにちわ",
        "漢字に変換する x"
    ));
    let text: String = i.app.text.iter().collect();
    assert!(!text.contains('['), "{text:?}");
    // From now on it is the first candidate.
    i.typ(" ").typ(KONNICHIWA).ctrl('j');
    i.assert_doc("ok 漢字に変換する x ", Some("漢字に変換する x"));
    i.key(Key::Enter);
    assert!(i.app.shortcuts.is_empty(), "{:?}", i.app.shortcuts);
}

#[test]
fn ctrl_r_escape_restores_the_composition() {
    let mut i = ime();
    i.typ(KANJI_NI_HENKAN_SURU).ctrl('j').key(Key::Down);
    i.assert_doc("", Some("感じに変換する"));
    i.ctrl('r');
    i.assert_doc("", Some("[登録] かんじにへんかんする："));
    i.typ("abc");
    i.key(Key::Escape);
    i.assert_doc("", Some("感じに変換する"));
    assert_eq!(i.app.style, Some(Style::Segment));
    assert!(i.app.candidates_shown);
    i.key(Key::Enter);
    i.assert_doc("感じに変換する", None);
    assert!(i.engine.user_dict().unwrap().lock().unwrap().is_empty());
}

#[test]
fn ctrl_r_without_composition_goes_to_the_application() {
    let mut i = ime();
    i.ctrl('r');
    i.assert_doc("", None);
    assert_eq!(i.app.shortcuts, ["Char('r')"]);
    i.typ("ab").key(Key::Enter).ctrl('r');
    assert_eq!(i.app.shortcuts, ["Char('r')", "Char('r')"]);
    i.assert_doc("ab", None);
}

#[test]
fn registration_keeps_every_key_away_from_the_application() {
    let mut i = ime();
    i.typ("a").ctrl('r');
    for c in ['a', 'c', 'v', 'z', 's', 'n', 'p'] {
        i.ctrl(c);
    }
    i.key(Key::Home).key(Key::Delete).key(Key::LAlt);
    i.assert_doc("", Some("[登録] あ："));
    assert!(i.app.shortcuts.is_empty(), "{:?}", i.app.shortcuts);
    // Backspace with nothing typed does not touch the document either.
    i.key(Key::Backspace).key(Key::Backspace);
    i.assert_doc("", Some("[登録] あ："));
    i.key(Key::Escape);
    i.assert_doc("", Some("a"));
}

#[test]
fn focus_loss_during_registration_keeps_the_old_composition() {
    let mut i = ime();
    i.typ(KANJI_NI_HENKAN_SURU).ctrl('j');
    i.ctrl('r').typ("xyz");
    i.focus_lost();
    i.assert_doc("漢字に変換する", None);
    assert!(!i.engine.is_registering());
    // The application ending it: the same.
    i.typ(" abc").ctrl('r').typ("q");
    i.app_terminates();
    i.assert_doc("漢字に変換する abc", None);
    assert!(!i.engine.is_composing());
}

#[test]
fn chinese_and_english_registration() {
    let mut i = ime();
    i.typ("sanmi").ctrl('k').ctrl('r');
    i.assert_doc("", Some("[登録 中] sanmi："));
    i.typ("nihao").ctrl('k').key(Key::Enter);
    i.assert_doc("", Some("[登録 中] sanmi：你好"));
    i.key(Key::Enter);
    i.assert_doc("你好", None);
    assert!(registered(&i, Language::Chinese, "sanmi", "你好"));
    // English: starts from the spelling, Enter registers it as is.
    i.typ(" teh").ctrl('e').ctrl('r');
    i.assert_doc("你好 ", Some("[登録 英] teh：teh"));
    i.key(Key::Enter);
    i.assert_doc("你好 teh", None);
    i.typ(" teh").ctrl('e').key(Key::Down);
    // Registered: no correction to "the".
    i.assert_doc("你好 teh ", Some("teh"));
    i.key(Key::Enter);
    i.assert_doc("你好 teh teh", None);
}

#[test]
fn registration_hint_when_nothing_is_found() {
    let mut i = ime();
    i.typ("ahao").ctrl('j');
    // あかお (gogyo): no dictionary word, kana only.
    assert!(i.app.hints_shown);
    assert_eq!(
        i.engine.hints(false).above.as_deref(),
        Some("Ctrl+R で登録")
    );
    i.key(Key::Escape).key(Key::Escape);
    i.typ(KANJI_NI_HENKAN_SURU).ctrl('j');
    assert!(!i.app.hints_shown);
    i.key(Key::Enter);
    i.assert_ok();
}

#[test]
fn ctrl_n_and_ctrl_p_choose_candidates() {
    let mut i = ime();
    i.typ(KANJI_NI_HENKAN_SURU);
    // Not converted: eaten, nothing happens (no new window in the app).
    i.ctrl('n').ctrl('p');
    i.assert_doc("", Some(KANJI_NI_HENKAN_SURU));
    i.ctrl('j');
    i.assert_doc("", Some("漢字に変換する"));
    i.ctrl('n');
    i.assert_doc("", Some("感じに変換する"));
    i.ctrl('p');
    i.assert_doc("", Some("漢字に変換する"));
    // Tab / Down / Up still do the same.
    i.key(Key::Tab);
    i.assert_doc("", Some("感じに変換する"));
    i.key(Key::Up).key(Key::Down);
    i.assert_doc("", Some("感じに変換する"));
    i.key(Key::Enter);
    i.assert_doc("感じに変換する", None);
    // Not composing: the application's.
    i.ctrl('n').ctrl('p');
    assert_eq!(i.app.shortcuts, ["Char('n')", "Char('p')"]);
}

#[test]
fn ctrl_n_inside_registration() {
    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('r');
    i.typ(KANJI_NI_HENKAN_SURU).ctrl('j').ctrl('n');
    i.assert_doc("", Some("[登録] こんにちわ：感じに変換する"));
    i.key(Key::Enter);
    i.assert_doc("", Some("[登録] こんにちわ：感じに変換する"));
    i.key(Key::Enter);
    i.assert_doc("感じに変換する", None);
    assert!(registered(
        &i,
        Language::Japanese,
        "こんにちわ",
        "感じに変換する"
    ));
}

#[test]
fn digits_are_composed_and_ctrl_j_keeps_them_first() {
    let mut i = ime();
    i.typ("123");
    i.assert_doc("", Some("123"));
    i.ctrl('j');
    i.assert_doc("", Some("123"));
    i.ctrl('n');
    i.assert_doc("", Some("百二十三"));
    i.key(Key::Enter);
    i.assert_doc("百二十三", None);
}

#[test]
fn ctrl_k_on_digits_keeps_arabic_first() {
    let mut i = ime();
    i.typ("123").ctrl('k');
    i.assert_doc("", Some("123"));
    i.ctrl('n');
    i.assert_doc("", Some("一百二十三"));
    i.key(Key::Enter);
    i.assert_doc("一百二十三", None);
}

#[test]
fn digit_run_with_text_stays_digits_until_cycled() {
    let mut i = ime_with("[layout.japanese]\ntable = \"builtin:romaji\"\n");
    i.typ("3gatsu").ctrl('j');
    i.assert_doc("", Some("3月"));
    i.ctrl('n');
    i.assert_doc("", Some("三月"));
    i.key(Key::Enter);
    i.assert_doc("三月", None);
}

#[test]
fn numeral_hints_stay_out_of_the_document() {
    let mut i = ime();
    i.typ("123");
    i.assert_doc("", Some("123"));
    assert!(i.app.hints_shown);
    i.key(Key::Enter);
    i.assert_doc("123", None);
}

#[test]
fn punctuation_follows_the_conversion_language() {
    let mut i = ime_with("[layout.japanese]\ntable = \"builtin:romaji\"\n");
    i.typ("kanji,henkan").ctrl('j');
    i.assert_doc("", Some("漢字、変換"));
    let texts: Vec<_> = i
        .engine
        .conversion()
        .unwrap()
        .segments
        .iter()
        .map(|s| s.current().to_string())
        .collect();
    assert_eq!(texts, ["漢字", "、", "変換"], "{texts:?}");
    i.key(Key::Enter);
    i.assert_doc("漢字、変換", None);

    let mut i = ime();
    i.typ("nihao,");
    i.assert_doc("", Some("nihao,"));
    assert!(i.app.hints_shown);
    i.ctrl('k');
    i.assert_doc("", Some("你好，"));
    i.key(Key::Enter);
    i.assert_doc("你好，", None);

    let mut i = ime();
    i.typ("hello,").ctrl('e');
    i.assert_doc("", Some("hello,"));
    i.key(Key::Enter);
    i.assert_doc("hello,", None);
}

#[test]
fn punctuation_preset_is_applied_in_the_document() {
    let mut i = ime_with(
        "[layout.japanese]\n\
         table = \"builtin:romaji\"\n\
         [punctuation.ja]\n\
         preset = \"comma-maru\"\n",
    );
    i.typ("kanji,").ctrl('j');
    i.assert_doc("", Some("漢字，"));
    i.key(Key::Enter);
    i.assert_doc("漢字，", None);

    let mut i = ime_with(&format!(
        "{GOGYO}[punctuation.zh]\npreset = \"halfwidth\"\n"
    ));
    i.typ("nihao,").ctrl('k');
    i.assert_doc("", Some("你好,"));
    i.key(Key::Enter);
    i.assert_doc("你好,", None);
}

#[test]
fn japanese_brackets_are_typed_raw_and_convert_to_kagi_kakko() {
    let mut i = ime_with(
        "display_default = \"kana\"\n\
         [layout.japanese]\n\
         table = \"builtin:romaji\"\n",
    );
    i.typ("[kanji]");
    i.assert_doc("", Some("[かんじ]"));
    i.ctrl('j');
    i.assert_doc("", Some("「漢字」"));
    i.key(Key::Enter);
    i.assert_doc("「漢字」", None);

    let mut i = ime_with("[layout.japanese]\ntable = \"builtin:romaji\"\n");
    i.typ("[kanji]");
    i.assert_doc("", Some("[kanji]"));
    i.ctrl('j');
    i.assert_doc("", Some("「漢字」"));
    i.key(Key::Enter);
    i.assert_doc("「漢字」", None);

    // The settings from before 0.8.0 (halfwidth preset, `[` set to 「) still
    // load; the bracket entries are ignored.
    let mut i = ime_with(
        "display_default = \"kana\"\n\
         [layout.japanese]\n\
         table = \"builtin:romaji\"\n\
         [punctuation.ja]\n\
         preset = \"halfwidth\"\n\
         [punctuation.ja.custom]\n\
         \"[\" = \"「\"\n\
         \"]\" = \"」\"\n",
    );
    i.typ("[kanji],.");
    i.assert_doc("", Some("[かんじ],."));
    i.ctrl('j');
    i.assert_doc("", Some("「漢字」,."));
    i.key(Key::Enter);
    i.assert_doc("「漢字」,.", None);
}

#[test]
fn symbols_convert_to_fullwidth_first() {
    let mut i = ime_with("[layout.japanese]\ntable = \"builtin:romaji\"\n");
    i.typ("(kanji)!");
    i.assert_doc("", Some("(kanji)!"));
    i.ctrl('j');
    i.assert_doc("", Some("（漢字）！"));
    i.key(Key::Enter);
    i.assert_doc("（漢字）！", None);
}

// ---------------------------------------------------------------------------
// Keyboard open/close (Ctrl+Space)
// ---------------------------------------------------------------------------

fn ctrl_space() -> KeyEvent {
    let mods = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    KeyEvent::new(Key::Space, mods)
}

#[test]
fn ctrl_space_turns_the_ime_off_and_keys_pass_through() {
    let mut i = ime();
    i.press(ctrl_space());
    assert!(!i.open);
    // Nothing is composed, the Ctrl+Space itself is not typed or passed on.
    i.typ("hello world");
    i.press(ctrl('j'));
    i.key(Key::Enter);
    i.key(Key::Backspace);
    i.assert_doc("hello world", None);
    // Even Ctrl+J / Ctrl+K reach the application as shortcuts.
    assert_eq!(i.app.shortcuts, ["Char('j')"]);
    assert_eq!(i.app.compositions_started, 0);
    assert!(!i.app.hints_shown);
}

#[test]
fn ctrl_space_again_turns_it_back_on() {
    let mut i = ime();
    i.press(ctrl_space()).typ("ab").press(ctrl_space());
    assert!(i.open);
    i.typ("ab");
    // Back to composing: the keys form a composition again.
    assert!(i.app.composition().is_some());
    assert!(i.app.shortcuts.is_empty());
    i.assert_ok();
}

#[test]
fn closing_commits_what_is_shown() {
    // Raw keys, as typed.
    let mut i = ime();
    i.typ(KONNICHIWA);
    let shown = i.app.composition().unwrap();
    i.press(ctrl_space());
    i.assert_doc(&shown, None);
    assert!(!i.engine.is_composing());
    // A conversion in progress: the converted text stays.
    let mut i = ime();
    i.typ(KANJI_NI_HENKAN_SURU).ctrl('j');
    let shown = i.app.composition().unwrap();
    assert!(shown.contains('漢') || shown.contains('変'), "{shown}");
    i.press(ctrl_space());
    i.assert_doc(&shown, None);
    // Space is a plain space now, with nothing converted.
    i.key(Key::Space);
    i.assert_doc(&format!("{shown} "), None);
}

#[test]
fn external_toggles_are_honoured() {
    let mut i = ime();
    i.typ(KONNICHIWA);
    let shown = i.app.composition().unwrap();
    // Another program (半角/全角, the language bar) closes the keyboard.
    i.set_open(false);
    i.assert_doc(&shown, None);
    i.typ("abc");
    i.assert_doc(&format!("{shown}abc"), None);
    i.set_open(true);
    i.typ("x");
    assert!(i.app.composition().is_some());
    i.assert_ok();
    // The state coming back unchanged does nothing.
    assert_eq!(
        flow::open_close_change(true, true),
        flow::OpenClose::Unchanged
    );
    assert_eq!(
        flow::open_close_change(false, false),
        flow::OpenClose::Unchanged
    );
    assert_eq!(
        flow::open_close_change(true, false),
        flow::OpenClose::Closed
    );
    assert_eq!(
        flow::open_close_change(false, true),
        flow::OpenClose::Opened
    );
}

#[test]
fn the_toggle_key_is_configurable_and_empty_disables_it() {
    let mut i = ime_with(&format!("{GOGYO}[keys]\ntoggle_ime = [\"F13\"]\n"));
    // The default no longer toggles: it goes to the application.
    i.press(ctrl_space());
    assert!(i.open);
    assert_eq!(i.app.shortcuts, ["Space"]);
    i.key(Key::F(13));
    assert!(!i.open);
    i.key(Key::F(13));
    assert!(i.open);
    let mut i = ime_with(&format!("{GOGYO}[keys]\ntoggle_ime = []\n"));
    i.press(ctrl_space());
    assert!(i.open);
}

#[test]
fn route_prefers_the_toggle_in_both_states() {
    let i = ime();
    use flow::KeyRoute::*;
    assert_eq!(flow::route_key(&i.engine, true, &ctrl_space()), Toggle);
    assert_eq!(flow::route_key(&i.engine, false, &ctrl_space()), Toggle);
    assert_eq!(flow::route_key(&i.engine, true, &KeyEvent::ch('a')), Engine);
    assert_eq!(
        flow::route_key(&i.engine, false, &KeyEvent::ch('a')),
        Application
    );
}

// ---------------------------------------------------------------------------
// Emoji (`:name:`)
// ---------------------------------------------------------------------------

#[test]
fn a_shortcode_is_listed_in_the_candidate_window_and_picked() {
    let mut i = ime();
    i.typ("ab:hea");
    // The text before the colon stays; the name is the focused phrase.
    i.assert_doc("", Some("ab:hea"));
    assert!(i.app.candidates_shown);
    let seg = i.app.segments.clone().unwrap();
    assert_eq!(
        seg.last().map(|s| (s.text.as_str(), s.focused)),
        Some((":hea", true))
    );
    // Down picks the first: the composition shows the emoji.
    i.key(Key::Down);
    i.assert_doc("", Some("ab❤️"));
    i.key(Key::Enter);
    i.assert_doc("ab❤️", None);
    assert!(!i.app.candidates_shown);
    assert!(!i.app.hints_shown);
}

#[test]
fn a_closing_colon_commits_the_emoji_and_the_window_goes() {
    let mut i = ime();
    i.typ(":hear");
    assert!(i.app.candidates_shown);
    i.typ("t:");
    i.assert_doc("❤️", None);
    assert!(!i.app.candidates_shown);
    // Again, after something typed.
    i.typ("a:+1:");
    i.assert_doc("❤️a👍", None);
}

#[test]
fn escape_leaves_the_pick_then_the_composition() {
    let mut i = ime();
    i.typ(":hea").key(Key::Down);
    i.assert_doc("", Some("❤️"));
    i.key(Key::Escape);
    i.assert_doc("", Some(":hea"));
    assert!(i.app.candidates_shown);
    i.key(Key::Escape);
    i.assert_doc("", None);
    assert!(!i.app.candidates_shown);
}

#[test]
fn a_colon_that_starts_no_name_is_plain_text() {
    let mut i = ime();
    i.typ(":) 10:30").shift_key(Key::Space).typ(":");
    i.key(Key::Enter);
    i.assert_doc(":) 10:30 :", None);
    assert!(!i.app.candidates_shown);
    // Not listed, not eaten: Down and the application's keys are as before.
    i.typ("a").key(Key::Down);
    i.assert_ok();
}

#[test]
fn emoji_shortcodes_can_be_turned_off() {
    let mut i = ime_with(&format!("{GOGYO}[emoji]\nshortcode = false\n"));
    i.typ(":hea");
    assert!(!i.app.candidates_shown);
    i.typ("rt:");
    i.key(Key::Enter);
    i.assert_doc(":heart:", None);
}

#[test]
fn a_reading_lists_emoji_among_the_conversion_candidates() {
    let mut i = ime_with("[layout.japanese]\ntable = \"builtin:romaji\"\n");
    // はーと is not in the test dictionary: the kana stay first and the emoji
    // follow them.
    i.typ("ha-to").ctrl('j');
    i.assert_ok();
    let page = i.engine.candidate_page().unwrap();
    assert!(page.items.len() > 1, "{page:?}");
    assert!(!sanmi_engine::emoji::data().offers("はーと", &page.items[0].1));
    assert!(page.items.iter().any(|(_, t)| t == "❤️"), "{page:?}");
    i.key(Key::Escape);
    i.assert_ok();
}

// ---------------------------------------------------------------------------
// English word completion
// ---------------------------------------------------------------------------

#[test]
fn english_completion_lists_in_the_candidate_window_and_commits() {
    let mut i = ime_with("[layout.japanese]\ntable = \"builtin:romaji\"\n");
    i.typ("hel");
    i.assert_doc("", Some("hel"));
    assert!(i.app.candidates_shown);
    assert!(!i.app.hints_shown);
    // Enter keeps what was typed.
    i.key(Key::Enter);
    i.assert_doc("hel", None);
    assert!(!i.app.candidates_shown);
    i.typ(" hel").key(Key::Tab);
    i.assert_doc("hel ", Some("hello"));
    // Space moves to the next word (here the only one) and does not
    // commit; Enter commits.
    i.key(Key::Space);
    i.assert_doc("hel ", Some("hello"));
    i.key(Key::Enter);
    i.assert_doc("hel hello", None);
    // Shift+Space commits the word and a space.
    i.typ("hel").key(Key::Tab).shift_key(Key::Space);
    i.assert_doc("hel hellohello ", None);
}

/// Space on English is Ctrl+E, with the space owed: nothing is committed
/// and no space is typed until the next key says whether a word follows.
#[test]
fn space_on_english_starts_the_ctrl_e_conversion() {
    let mut i = ime();
    i.typ("hello").key(Key::Space);
    i.assert_doc("", Some("hello"));
    assert_eq!(
        i.engine.conversion_language(),
        Some(sanmi_engine::Language::English)
    );
    i.key(Key::Enter);
    i.assert_doc("hello", None);
}

#[test]
fn a_word_after_english_and_space_gets_one_space() {
    let mut i = ime();
    i.typ("hello world").key(Key::Enter);
    i.assert_doc("hello world", None);
    // Digits and opening brackets start a word too.
    let mut i = ime();
    i.typ("hello 2 world (hello [world").key(Key::Enter);
    i.assert_doc("hello 2 world (hello [world", None);
    // English, then Japanese / Chinese: a space between them.
    let mut i = ime();
    i.typ("hello ").typ(KONNICHIWA).ctrl('j');
    i.assert_doc("hello ", Some("今日わ"));
    i.key(Key::Enter);
    i.assert_doc("hello 今日わ", None);
    let mut i = ime();
    i.typ("hello nihao").ctrl('k').key(Key::Enter);
    i.assert_doc("hello 你好", None);
}

#[test]
fn punctuation_after_english_and_space_follows_the_word() {
    for (typed, doc) in [
        ("hello .", "hello."),
        ("hello ,", "hello,"),
        ("hello ?", "hello?"),
        ("hello )", "hello)"),
        ("hello \"", "hello\""),
        ("hello '", "hello'"),
    ] {
        let mut i = ime();
        i.typ(typed).key(Key::Enter);
        i.assert_doc(doc, None);
    }
}

#[test]
fn enter_shift_space_and_escape_after_english_and_space() {
    // Enter: the word, no space, no newline.
    let mut i = ime();
    i.typ("hello ").key(Key::Enter);
    i.assert_doc("hello", None);
    // Shift+Space: the word and one space.
    let mut i = ime();
    i.typ("hello ").shift_key(Key::Space);
    i.assert_doc("hello ", None);
    i.typ("world ").key(Key::Enter);
    i.assert_doc("hello world", None);
    // Escape: back to the typed keys.
    let mut i = ime();
    i.typ("hello ").key(Key::Escape);
    i.assert_doc("", Some("hello"));
    assert!(i.engine.conversion().is_none());
    // Focus lost: the word, no space.
    let mut i = ime();
    i.typ("hello ").focus_lost();
    i.assert_doc("hello", None);
    // The application ends the composition: the word, no space.
    let mut i = ime();
    i.typ("hello ");
    i.app_terminates();
    i.assert_doc("hello", None);
}

#[test]
fn english_after_japanese_gets_a_space() {
    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('j').key(Key::Enter);
    i.assert_doc("今日わ", None);
    i.typ("hello ").key(Key::Enter);
    i.assert_doc("今日わ hello", None);
    // And Japanese right after English gets one too (v0.20.1).
    i.typ(" nihao").ctrl('k').key(Key::Enter);
    i.assert_doc("今日わ hello 你好", None);
    // Typing on commits the word and starts the next one.
    let mut i = ime();
    i.typ(KONNICHIWA).ctrl('j').key(Key::Enter);
    i.typ("hello world").key(Key::Enter);
    i.assert_doc("今日わ hello world", None);
}

#[test]
fn moving_the_caret_or_changing_focus_forgets_the_japanese_before_it() {
    for how in [
        "left",
        "backspace",
        "newline",
        "space",
        "focus",
        "ime off and on",
    ] {
        let mut i = ime();
        i.typ(KONNICHIWA).ctrl('j').key(Key::Enter);
        match how {
            "left" => i.key(Key::Left),
            "backspace" => i.key(Key::Backspace),
            "newline" => i.key(Key::Enter),
            "space" => i.key(Key::Space),
            "focus" => i.focus_lost(),
            _ => i.set_open(false).set_open(true),
        };
        i.typ("hello ").key(Key::Enter);
        let text: String = i.app.text.iter().collect();
        assert!(text.ends_with("hello"), "{how}: {text:?}");
        assert!(
            !text.ends_with(" hello") || how == "space",
            "{how}: {text:?}"
        );
    }
}

#[test]
fn the_space_toggles_are_in_the_config() {
    let mut i = ime_with(&format!(
        "[smart_convert]\nspace_cjk_to_en = false\n{GOGYO}"
    ));
    i.typ(KONNICHIWA).ctrl('j').key(Key::Enter);
    i.typ("hello ").key(Key::Enter);
    i.assert_doc("今日わhello", None);
    let mut i = ime_with(&format!(
        "[smart_convert]\nspace_en_to_cjk = false\n{GOGYO}"
    ));
    i.typ("hello ").typ("nihao").ctrl('k').key(Key::Enter);
    i.assert_doc("hello你好", None);
    let mut i = ime_with(&format!(
        "[smart_convert]\nspace_en_to_cjk = false\n{GOGYO}"
    ));
    i.typ("hello world ").key(Key::Enter);
    i.assert_doc("hello world", None);
}

#[test]
fn a_ctrl_e_conversion_does_not_owe_a_space() {
    let mut i = ime();
    i.typ("hello").ctrl('e').typ("world").key(Key::Enter);
    i.assert_doc("helloworld", None);
}

#[test]
fn english_completion_list_space_is_the_same_conversion() {
    let mut i = ime_with("[layout.japanese]\ntable = \"builtin:romaji\"\n");
    // Nothing picked: Space is the Space-started English conversion.
    i.typ("hel ");
    i.assert_doc("", Some("hel"));
    i.typ("lo").key(Key::Enter);
    i.assert_doc("hel lo", None);
    // Picked: Space moves on, Enter commits the word alone.
    i.typ(" hel").key(Key::Tab).key(Key::Space);
    i.assert_doc("hel lo ", Some("hello"));
    i.key(Key::Enter);
    i.assert_doc("hel lo hello", None);
    // Shift+Space commits the picked word and a space.
    i.typ(" hel").key(Key::Tab).shift_key(Key::Space);
    i.assert_doc("hel lo hello hello ", None);
}

#[test]
fn english_completion_can_be_turned_off() {
    let mut i =
        ime_with("[english]\ncompletion = false\n[layout.japanese]\ntable = \"builtin:romaji\"\n");
    i.typ("hel");
    assert!(!i.app.candidates_shown);
    i.key(Key::Enter);
    i.assert_doc("hel", None);
}
