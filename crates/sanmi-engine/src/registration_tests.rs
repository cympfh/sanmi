//! Engine-level tests of the user dictionary and SKK-style registration
//! (Ctrl+R), and of Ctrl+N / Ctrl+P.

use std::path::Path;
use std::sync::Arc;

use crate::config::Config;
use crate::en::EnDictionary;
use crate::engine::{Engine, Response};
use crate::keys::{Key, KeyEvent, Modifiers};
use crate::layout::Language;
use crate::learn::Learner;
use crate::userdict::{SharedUserDict, UserDict};

fn ctrl(c: char) -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char(c), m)
}

fn key(k: Key) -> KeyEvent {
    KeyEvent::plain(k)
}

fn dict() -> SharedUserDict {
    UserDict::in_memory().shared()
}

/// Romaji table, both fixtures, English words, an in-memory user
/// dictionary and learner.
fn engine_with(toml: &str, d: &SharedUserDict) -> Engine {
    let cfg = Config::from_toml_str(
        &format!("[layout.japanese]\ntable = \"builtin:romaji\"\n{toml}"),
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
    e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
    let words = [("the", 1_000_000u64), ("negate", 50_000), ("hello", 40_000)];
    e.set_english_dictionary(Some(Arc::new(
        EnDictionary::from_entries(words.iter().map(|(w, c)| (w.to_string(), *c))).unwrap(),
    )));
    e.set_learner(Some(Learner::in_memory().shared()));
    e.set_user_dict(Some(d.clone()));
    e
}

fn engine(d: &SharedUserDict) -> Engine {
    engine_with("", d)
}

fn type_str(e: &mut Engine, s: &str) {
    for c in s.chars() {
        let ev = match c {
            ' ' => key(Key::Space),
            c if c.is_ascii_uppercase() => KeyEvent::new(Key::Char(c), Modifiers::shift()),
            c => KeyEvent::ch(c),
        };
        e.handle_key(&ev);
    }
}

fn commit(e: &mut Engine) -> String {
    match e.handle_key(&key(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    }
}

fn candidates(e: &Engine) -> Vec<String> {
    e.conversion().unwrap().candidates().to_vec()
}

#[test]
fn ctrl_r_registers_a_japanese_word_and_commits_it() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "sanmi");
    // Not converted yet: Japanese, the kana reading.
    assert!(e.test_key(&ctrl('r')));
    e.handle_key(&ctrl('r'));
    assert!(e.is_registering());
    assert_eq!(e.display(), "[登録] さんみ：");
    // The word is typed with sanmi itself: kanji pieces via Ctrl+J.
    type_str(&mut e, "kanji");
    assert_eq!(e.display(), "[登録] さんみ：kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.display(), "[登録] さんみ：漢字");
    let segs = e.segment_view().unwrap();
    assert_eq!(segs[0].text, "[登録] さんみ：");
    assert!(!segs[0].focused);
    // Typing on commits the piece into the word, not the document.
    assert!(matches!(
        e.handle_key(&KeyEvent::ch('x')),
        Response::Update { .. }
    ));
    assert_eq!(e.display(), "[登録] さんみ：漢字x");
    // Enter with an inner composition only confirms it into the word.
    assert!(matches!(
        e.handle_key(&key(Key::Enter)),
        Response::Update { .. }
    ));
    assert!(e.is_registering());
    assert_eq!(e.display(), "[登録] さんみ：漢字x");
    assert_eq!(commit(&mut e), "漢字x");
    assert!(!e.is_composing());
    assert!(d
        .lock()
        .unwrap()
        .entries()
        .contains(Language::Japanese, "さんみ", "漢字x"));
    // Next time it is the first candidate, also inside longer input.
    type_str(&mut e, "sanmi");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.display(), "漢字x");
    assert_eq!(candidates(&e)[0], "漢字x");
    e.handle_key(&key(Key::Escape));
    e.handle_key(&key(Key::Escape));
    type_str(&mut e, "sanmini");
    e.handle_key(&ctrl('j'));
    assert!(e.display().starts_with("漢字x"), "{}", e.display());
}

#[test]
fn escape_returns_to_the_composition_intact() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Down));
    assert_eq!(e.display(), "感じ");
    e.handle_key(&ctrl('r'));
    assert_eq!(e.display(), "[登録] かんじ：");
    type_str(&mut e, "abc");
    e.handle_key(&key(Key::Escape));
    assert!(!e.is_registering());
    // The conversion and its selected candidate are back.
    assert_eq!(e.display(), "感じ");
    assert!(e.conversion().is_some());
    assert!(d.lock().unwrap().is_empty());
    assert_eq!(commit(&mut e), "感じ");
}

#[test]
fn backspace_and_empty_word() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "aiu");
    e.handle_key(&ctrl('r'));
    type_str(&mut e, "ab");
    e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift()));
    assert_eq!(e.display(), "[登録] あいう：ab ");
    // Backspace without a piece being typed edits the word.
    e.handle_key(&key(Key::Backspace));
    e.handle_key(&key(Key::Backspace));
    assert_eq!(e.display(), "[登録] あいう：a");
    e.handle_key(&key(Key::Backspace));
    e.handle_key(&key(Key::Backspace));
    assert_eq!(e.display(), "[登録] あいう：");
    // Enter with no word: back to the composition, nothing registered.
    assert!(matches!(
        e.handle_key(&key(Key::Enter)),
        Response::Update { .. }
    ));
    assert!(!e.is_registering());
    assert_eq!(e.display(), "aiu");
    assert!(d.lock().unwrap().is_empty());
}

#[test]
fn enter_confirms_a_conversion_into_the_word_then_registers() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "sanmi");
    e.handle_key(&ctrl('r'));
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.display(), "[登録] さんみ：漢字");
    // This Enter used to register and commit "漢字" at once.
    assert!(matches!(
        e.handle_key(&key(Key::Enter)),
        Response::Update { .. }
    ));
    assert!(e.is_registering());
    assert_eq!(e.display(), "[登録] さんみ：漢字");
    // Inner composition is gone; the word is the confirmed text.
    assert!(e.composition().is_empty());
    assert!(e.conversion().is_none());
    assert_eq!(e.segment_view(), None);
    assert_eq!(commit(&mut e), "漢字");
    assert!(d
        .lock()
        .unwrap()
        .entries()
        .contains(Language::Japanese, "さんみ", "漢字"));
}

#[test]
fn language_follows_the_last_conversion() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "sanmi");
    e.handle_key(&ctrl('k'));
    e.handle_key(&ctrl('r'));
    assert_eq!(e.display(), "[登録 中] sanmi：");
    type_str(&mut e, "nihao");
    e.handle_key(&ctrl('k'));
    // Enter confirms 你好 into the word; a second Enter registers it.
    assert!(matches!(
        e.handle_key(&key(Key::Enter)),
        Response::Update { .. }
    ));
    assert_eq!(e.display(), "[登録 中] sanmi：你好");
    assert_eq!(commit(&mut e), "你好");
    assert!(d
        .lock()
        .unwrap()
        .entries()
        .contains(Language::Chinese, "sanmi", "你好"));
    type_str(&mut e, "sanmi");
    e.handle_key(&ctrl('k'));
    assert_eq!(e.display(), "你好");

    // Converted then back to the keys (Escape): still Chinese.
    type_str(&mut e, " nihao");
    e.handle_key(&ctrl('k'));
    e.handle_key(&key(Key::Escape));
    e.handle_key(&ctrl('r'));
    assert_eq!(e.display(), "[登録 中] nihao：");
    e.handle_key(&key(Key::Escape));
    e.handle_key(&key(Key::Escape));
    assert!(!e.is_composing());
}

#[test]
fn english_registration_is_never_corrected() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "nagato");
    e.handle_key(&ctrl('e'));
    let before = candidates(&e);
    assert_eq!(before[0], "nagato");
    assert!(before.len() > 1, "{before:?}");
    // English starts from the spelling; edit it to Nagato and register.
    e.handle_key(&ctrl('r'));
    assert_eq!(e.display(), "[登録 英] nagato：nagato");
    for _ in 0..6 {
        e.handle_key(&key(Key::Backspace));
    }
    type_str(&mut e, "Nagato");
    // Shift+Enter also only confirms the inner spelling into the word.
    assert!(matches!(
        e.handle_key(&KeyEvent::new(Key::Enter, Modifiers::shift())),
        Response::Update { .. }
    ));
    assert!(e.is_registering());
    assert_eq!(e.display(), "[登録 英] nagato：Nagato");
    assert_eq!(commit(&mut e), "Nagato");
    // Typing it: the spelling first, the registered word next, no
    // corrections away from it.
    type_str(&mut e, " nagato");
    e.handle_key(&ctrl('e'));
    assert_eq!(candidates(&e), ["nagato", "Nagato"]);
    e.handle_key(&key(Key::Escape));
    e.handle_key(&key(Key::Escape));
    type_str(&mut e, "Nagato");
    e.handle_key(&ctrl('e'));
    assert_eq!(candidates(&e), ["Nagato"]);
}

#[test]
fn nested_registration() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "aaa");
    e.handle_key(&ctrl('r'));
    type_str(&mut e, "iii");
    e.handle_key(&ctrl('r'));
    assert_eq!(e.display(), "[[登録]] いいい：");
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    // Enter confirms 漢字 into the inner word; another Enter registers
    // it into the outer word.
    assert!(matches!(
        e.handle_key(&key(Key::Enter)),
        Response::Update { .. }
    ));
    assert_eq!(e.display(), "[[登録]] いいい：漢字");
    assert!(matches!(
        e.handle_key(&key(Key::Enter)),
        Response::Update { .. }
    ));
    assert_eq!(e.display(), "[登録] あああ：漢字");
    assert_eq!(e.final_text(), "aaa");
    assert_eq!(commit(&mut e), "漢字");
    let d = d.lock().unwrap();
    assert!(d.entries().contains(Language::Japanese, "いいい", "漢字"));
    assert!(d.entries().contains(Language::Japanese, "あああ", "漢字"));
}

#[test]
fn ctrl_r_without_composition_passes_through() {
    let d = dict();
    let mut e = engine(&d);
    assert!(!e.test_key(&ctrl('r')));
    assert_eq!(e.handle_key(&ctrl('r')), Response::NotHandled);
}

#[test]
fn registration_eats_every_key() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "a");
    e.handle_key(&ctrl('r'));
    for ev in [ctrl('c'), ctrl('v'), key(Key::LAlt), key(Key::Home)] {
        assert!(e.test_key(&ev), "{ev:?}");
        assert!(
            matches!(e.handle_key(&ev), Response::Update { .. }),
            "{ev:?}"
        );
    }
    assert_eq!(e.display(), "[登録] あ：");
}

#[test]
fn final_text_is_what_was_shown_before_ctrl_r() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    e.handle_key(&ctrl('r'));
    type_str(&mut e, "xyz");
    assert_eq!(e.final_text(), "漢字");
    e.reset();
    assert!(!e.is_composing());
    assert!(!e.is_registering());
}

#[test]
fn registered_words_work_with_learning_off() {
    let d = dict();
    d.lock()
        .unwrap()
        .register(Language::Japanese, "かな", "カナ文字");
    let mut e = engine_with("[learning]\nenabled = false\n", &d);
    type_str(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.display(), "カナ文字");
}

#[test]
fn hint_offers_registration_when_nothing_is_found() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "nurupo");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.hints(false).above.as_deref(), Some("Ctrl+R で登録"));
    e.handle_key(&key(Key::Escape));
    e.handle_key(&key(Key::Escape));
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert!(e.hints(false).is_empty());
    e.handle_key(&key(Key::Escape));
    e.handle_key(&key(Key::Escape));
    // Chinese: only the letters.
    type_str(&mut e, "qqq");
    e.handle_key(&ctrl('k'));
    assert_eq!(e.hints(false).above.as_deref(), Some("Ctrl+R で登録"));
    // Off: nothing.
    let mut e = engine_with("[display]\nhint = \"off\"\n", &d);
    type_str(&mut e, "nurupo");
    e.handle_key(&ctrl('j'));
    assert!(e.hints(false).is_empty());
}

#[test]
fn ctrl_n_and_ctrl_p_move_between_candidates() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "kanji");
    // Not converting yet: eaten, nothing happens.
    assert!(e.test_key(&ctrl('n')));
    assert!(matches!(e.handle_key(&ctrl('n')), Response::Update { .. }));
    assert!(matches!(e.handle_key(&ctrl('p')), Response::Update { .. }));
    assert_eq!(e.display(), "kanji");
    assert!(e.conversion().is_none());
    e.handle_key(&ctrl('j'));
    assert_eq!(e.display(), "漢字");
    e.handle_key(&ctrl('n'));
    assert_eq!(e.display(), "感じ");
    e.handle_key(&ctrl('n'));
    assert_eq!(e.display(), "幹事");
    e.handle_key(&ctrl('p'));
    e.handle_key(&ctrl('p'));
    assert_eq!(e.display(), "漢字");
    // Wraps like Up/Down.
    e.handle_key(&ctrl('p'));
    assert_eq!(e.display(), candidates(&e).last().unwrap().as_str());
    // Tab and Down still work.
    e.handle_key(&key(Key::Tab));
    assert_eq!(e.display(), "漢字");
    e.handle_key(&key(Key::Down));
    assert_eq!(e.display(), "感じ");
    assert_eq!(commit(&mut e), "感じ");
    // Not composing: they go to the application.
    assert!(!e.test_key(&ctrl('n')));
    assert_eq!(e.handle_key(&ctrl('p')), Response::NotHandled);
}

#[test]
fn old_default_candidate_keys_get_ctrl_n_and_p() {
    let d = dict();
    let mut e = engine_with(
        "[keys]\nnext_candidate = [\"Down\", \"Tab\"]\nprev_candidate = [\"Up\", \"Shift+Tab\"]\n",
        &d,
    );
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    e.handle_key(&ctrl('n'));
    assert_eq!(e.display(), "感じ");
    // A deliberate choice is kept.
    let mut e = engine_with(
        "[keys]\nnext_candidate = [\"Down\", \"F2\"]\nprev_candidate = [\"Up\"]\n",
        &d,
    );
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    let _ = e.handle_key(&ctrl('n'));
    assert_eq!(e.display(), "漢字");
}

#[test]
fn ctrl_u_converts_hiragana_inside_registration() {
    let d = dict();
    let mut e = engine(&d);
    type_str(&mut e, "sanmi");
    e.handle_key(&ctrl('r'));
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.display(), "[登録] さんみ：漢字");
    // Ctrl+U converts the inner composition to the kana reading, like
    // Ctrl+I, and does not yet put it into the word or register.
    assert!(matches!(e.handle_key(&ctrl('u')), Response::Update { .. }));
    assert!(e.is_registering());
    assert!(e.conversion().is_some());
    assert_eq!(e.display(), "[登録] さんみ：かんじ");
    // Enter confirms the piece into the word; a second Enter registers.
    assert!(matches!(
        e.handle_key(&key(Key::Enter)),
        Response::Update { .. }
    ));
    assert!(e.is_registering());
    assert!(e.conversion().is_none());
    assert_eq!(e.display(), "[登録] さんみ：かんじ");
    assert_eq!(commit(&mut e), "かんじ");
    assert!(d
        .lock()
        .unwrap()
        .entries()
        .contains(Language::Japanese, "さんみ", "かんじ"));
}
