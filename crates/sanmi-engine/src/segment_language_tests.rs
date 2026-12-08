//! Switching one phrase (文節) of a conversion to another language
//! (Ctrl+J / Ctrl+K / Ctrl+E while converting), and the whole-input keys
//! (Ctrl+Shift+J / K / E).

use std::path::Path;
use std::sync::Arc;

use crate::keys::{Key, KeyEvent, Modifiers};
use crate::layout::Language;
use crate::{Config, Engine, Response};

fn romaji() -> Engine {
    let cfg = Config::from_toml_str(
        "[layout.japanese]\ntable = \"builtin:romaji\"\n",
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
    e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
    e
}

fn typed(e: &mut Engine, s: &str) {
    for c in s.chars() {
        e.handle_key(&KeyEvent::ch(c));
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

fn key(k: Key) -> KeyEvent {
    KeyEvent::plain(k)
}

fn shift(k: Key) -> KeyEvent {
    KeyEvent::new(k, Modifiers::shift())
}

fn texts(e: &Engine) -> Vec<String> {
    e.segment_view()
        .unwrap()
        .into_iter()
        .map(|s| s.text)
        .collect()
}

fn langs(e: &Engine) -> Vec<Option<Language>> {
    e.conversion()
        .unwrap()
        .segments
        .iter()
        .map(|s| s.lang)
        .collect()
}

fn commit(e: &mut Engine) -> String {
    match e.handle_key(&key(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    }
}

#[test]
fn ctrl_e_switches_only_the_focused_phrase() {
    let mut e = romaji();
    typed(&mut e, "kanjinihenkansuru");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["漢字に", "変換", "する"]);
    e.handle_key(&key(Key::Right));
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["漢字に", "henkan", "する"]);
    assert_eq!(langs(&e), [None, Some(Language::English), None]);
    // The conversion and the input mode stay Japanese.
    assert_eq!(e.conversion().unwrap().language, Language::Japanese);
    assert_eq!(e.last_mode(), Language::Japanese);
    // Ctrl+E again keeps it English (no toggle back).
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["漢字に", "henkan", "する"]);
    assert_eq!(langs(&e)[1], Some(Language::English));
    assert_eq!(commit(&mut e), "漢字にhenkanする");
}

#[test]
fn ctrl_j_brings_a_switched_phrase_back() {
    let mut e = romaji();
    typed(&mut e, "kanjinihenkansuru");
    e.handle_key(&ctrl('j'));
    // Pick 感じに first: switching back restores the selection.
    e.handle_key(&key(Key::Down));
    assert_eq!(texts(&e), ["感じに", "変換", "する"]);
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["kanjini", "変換", "する"]);
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["感じに", "変換", "する"]);
    assert_eq!(langs(&e), [None, None, None]);
    // On a Japanese phrase Ctrl+J keeps the selected candidate.
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["感じに", "変換", "する"]);
}

#[test]
fn ctrl_k_switches_a_phrase_to_chinese_and_ctrl_e_on_to_english() {
    let mut e = romaji();
    typed(&mut e, "kanjinihao");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["漢字に", "はお"]);
    e.handle_key(&key(Key::Right));
    e.handle_key(&ctrl('k'));
    assert_eq!(texts(&e), ["漢字に", "好"]);
    assert_eq!(langs(&e), [None, Some(Language::Chinese)]);
    assert_eq!(e.conversion().unwrap().language, Language::Japanese);
    // Ctrl+K again stays Chinese (the next Chinese candidate, if any).
    e.handle_key(&ctrl('k'));
    assert_eq!(langs(&e)[1], Some(Language::Chinese));
    // From Chinese straight to English, then back to Japanese.
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["漢字に", "hao"]);
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["漢字に", "はお"]);
    assert_eq!(langs(&e), [None, None]);
}

#[test]
fn phrases_of_a_chinese_conversion_switch_too() {
    let mut e = romaji();
    typed(&mut e, "woaibeijing");
    e.handle_key(&ctrl('k'));
    assert_eq!(texts(&e), ["我", "爱", "北京"]);
    e.handle_key(&key(Key::Right));
    e.handle_key(&key(Key::Right));
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["我", "爱", "beijing"]);
    assert_eq!(e.conversion().unwrap().language, Language::Chinese);
    assert_eq!(e.last_mode(), Language::Chinese);
    // Ctrl+K: the conversion's own language again.
    e.handle_key(&ctrl('k'));
    assert_eq!(texts(&e), ["我", "爱", "北京"]);
    assert_eq!(langs(&e), [None, None, None]);
}

#[test]
fn switched_phrases_keep_the_keys_as_typed() {
    // `zi` / `nn` read as じ / ん, but English shows what was typed.
    let mut e = romaji();
    typed(&mut e, "kanzinihennkannsuru");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["漢字に", "変換", "する"]);
    e.handle_key(&ctrl('e'));
    e.handle_key(&key(Key::Right));
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["kanzini", "hennkann", "する"]);
    // `shi` and `si`, `kk` (っ) and `n` before a consonant.
    for (typed_keys, bounds) in [
        ("shi", vec![0, 3]),
        ("si", vec![0, 2]),
        ("kka", vec![0, 1, 3]),
        ("nka", vec![0, 1, 3]),
        ("kannji", vec![0, 2, 4, 6]),
        ("shinnkya", vec![0, 3, 5, 8, 8]),
    ] {
        let mut e = romaji();
        typed(&mut e, typed_keys);
        e.handle_key(&ctrl('j'));
        let c = e.conversion().unwrap();
        assert_eq!(e.raw_bounds(c), bounds, "{typed_keys}");
    }
}

#[test]
fn resizing_keeps_the_keys_of_each_phrase() {
    let mut e = romaji();
    typed(&mut e, "kanzinihennkannsuru");
    e.handle_key(&ctrl('j'));
    // かんじに -> かんじ | に ...
    e.handle_key(&shift(Key::Left));
    assert_eq!(texts(&e), ["漢字", "に", "変換", "する"]);
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["kanzi", "に", "変換", "する"]);
    // A switched phrase stays English when resized, with its new keys.
    e.handle_key(&shift(Key::Right));
    assert_eq!(texts(&e)[0], "kanzini");
    assert_eq!(langs(&e)[0], Some(Language::English));
    e.handle_key(&shift(Key::Left));
    assert_eq!(texts(&e)[0], "kanzi");
    e.handle_key(&key(Key::Right));
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e)[..2], ["kanzi", "ni"]);
    // Back to Japanese: the phrase is converted for its new size.
    e.handle_key(&key(Key::Left));
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e)[..2], ["漢字", "ni"]);
}

#[test]
fn whole_input_keys_switch_everything() {
    let mut e = romaji();
    typed(&mut e, "kanjinihenkansuru");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Right));
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["漢字に", "henkan", "する"]);
    // Ctrl+Shift+E: all of it as English (and the input mode with it).
    assert!(e.test_key(&ctrl_shift('e')));
    e.handle_key(&ctrl_shift('e'));
    assert_eq!(texts(&e), ["kanjinihenkansuru"]);
    assert_eq!(e.conversion().unwrap().language, Language::English);
    assert_eq!(e.last_mode(), Language::English);
    // Ctrl+Shift+K / J likewise.
    e.handle_key(&ctrl_shift('j'));
    assert_eq!(texts(&e), ["漢字に", "変換", "する"]);
    assert_eq!(e.conversion().unwrap().language, Language::Japanese);
    let mut z = romaji();
    typed(&mut z, "woaibeijing");
    z.handle_key(&ctrl('j'));
    z.handle_key(&ctrl_shift('k'));
    assert_eq!(texts(&z), ["我", "爱", "北京"]);
    assert_eq!(z.conversion().unwrap().language, Language::Chinese);
    // While composing they work like Ctrl+J / K / E.
    let mut c = romaji();
    typed(&mut c, "kanji");
    c.handle_key(&ctrl_shift('e'));
    assert_eq!(texts(&c), ["kanji"]);
    assert_eq!(c.conversion().unwrap().language, Language::English);
}

#[test]
fn escape_then_ctrl_e_switches_everything() {
    let mut e = romaji();
    typed(&mut e, "kanjinihenkansuru");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Right));
    e.handle_key(&ctrl('e'));
    // Esc: back to the keys as typed, nothing switched any more.
    e.handle_key(&key(Key::Escape));
    assert!(e.conversion().is_none());
    assert!(e.is_composing());
    // Ctrl+E before converting: the whole input, as before.
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), ["kanjinihenkansuru"]);
    assert_eq!(e.conversion().unwrap().language, Language::English);
    e.handle_key(&key(Key::Escape));
    e.handle_key(&ctrl('k'));
    assert_eq!(e.conversion().unwrap().language, Language::Chinese);
}

#[test]
fn switched_phrases_are_not_learned() {
    use crate::learn::Learner;
    let l = Learner::in_memory().shared();
    let mut e = romaji();
    e.set_learner(Some(l.clone()));
    typed(&mut e, "kanjinihenkansuru");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Right));
    e.handle_key(&ctrl('e'));
    assert_eq!(commit(&mut e), "漢字にhenkanする");
    typed(&mut e, "henkan");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["変換"]);
}

#[test]
fn language_keys_on_a_phrase_in_that_language_change_nothing() {
    let mut e = romaji();
    typed(&mut e, "kanjinihenkansuru");
    e.handle_key(&ctrl('j'));
    let base = texts(&e);
    // Japanese conversion, Japanese phrase: Ctrl+J does nothing, even on a
    // later candidate.
    e.handle_key(&key(Key::Right));
    e.handle_key(&key(Key::Down));
    let picked = texts(&e);
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), picked);
    // English phrase: Ctrl+E keeps the English candidate.
    e.handle_key(&ctrl('e'));
    let en = texts(&e);
    e.handle_key(&ctrl('e'));
    assert_eq!(texts(&e), en);
    e.handle_key(&ctrl('k'));
    let zh = texts(&e);
    e.handle_key(&ctrl('k'));
    assert_eq!(texts(&e), zh);
    assert_eq!(langs(&e)[1], Some(Language::Chinese));
    assert_ne!(base, picked);
}

#[test]
fn whole_input_keys_on_a_conversion_in_that_language_change_nothing() {
    let mut e = romaji();
    typed(&mut e, "kanjinihenkansuru");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Down));
    let picked = texts(&e);
    e.handle_key(&ctrl_shift('j'));
    assert_eq!(texts(&e), picked);
    // Ctrl+E / Ctrl+K before converting start English / Chinese as before;
    // pressing them again does nothing.
    let mut g = with_english_words();
    typed(&mut g, "recieve");
    g.handle_key(&ctrl('e'));
    assert_eq!(g.conversion().unwrap().language, Language::English);
    g.handle_key(&key(Key::Down));
    let picked = texts(&g);
    assert_eq!(picked, ["receive"]);
    g.handle_key(&ctrl('e'));
    assert_eq!(texts(&g), picked);
    g.handle_key(&ctrl_shift('e'));
    assert_eq!(texts(&g), picked);
    // The whole-input key brings switched phrases back.
    let mut s = romaji();
    typed(&mut s, "kanjinihenkansuru");
    s.handle_key(&ctrl('j'));
    s.handle_key(&key(Key::Right));
    s.handle_key(&ctrl('e'));
    assert_eq!(texts(&s), ["漢字に", "henkan", "する"]);
    s.handle_key(&ctrl_shift('j'));
    assert_eq!(texts(&s), ["漢字に", "変換", "する"]);
    assert_eq!(langs(&s), [None, None, None]);
}

fn with_english_words() -> Engine {
    let words = [("the", 1_000_000u64), ("receive", 50_000)];
    let mut e = romaji();
    e.set_english_dictionary(Some(Arc::new(
        crate::en::EnDictionary::from_entries(words.iter().map(|(w, c)| (w.to_string(), *c)))
            .unwrap(),
    )));
    e
}
