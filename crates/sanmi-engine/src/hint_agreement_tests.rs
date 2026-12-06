//! The floating hint must equal the first Ctrl+J / Ctrl+K candidate
//! (except a pure digit run, where the hint shows the positional numeral
//! because the first candidate is the typed digits, which would be hidden).
//!
//! English has no floating hint.

use std::path::Path;
use std::sync::Arc;

use crate::config::Config;
use crate::engine::{Engine, Response};
use crate::keys::{Key, KeyEvent, Modifiers};
use crate::layout::Language;
use crate::learn::Learner;
use crate::numerals;
use crate::userdict::UserDict;

fn ctrl(c: char) -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char(c), m)
}

fn type_str(e: &mut Engine, s: &str) {
    for c in s.chars() {
        e.handle_key(&KeyEvent::ch(c));
    }
}

fn first_after(e: &Engine, key: char) -> Option<String> {
    let mut c = e.clone();
    match c.handle_key(&ctrl(key)) {
        Response::Update {
            display,
            converted: true,
        } => Some(display),
        _ => None,
    }
}

/// For a pure digit run the hint shows the positional numeral, not the
/// typed digits that Ctrl+J / Ctrl+K keep first.
fn expected_hint(shown: &str, first: &str, lang: Language) -> Option<String> {
    // Pure digit run: Ctrl+J/K keep the digits first; the hint shows the
    // positional numeral instead (it would otherwise be hidden).
    if numerals::is_digit_run(shown) {
        let forms = match lang {
            Language::Japanese => numerals::ja_candidates(shown),
            Language::Chinese => numerals::zh_candidates(shown),
            Language::English => return Some(first.to_string()),
        };
        return forms.into_iter().find(|s| s != shown);
    }
    if first == shown {
        return None;
    }
    Some(first.to_string())
}

fn assert_zh_hint(e: &Engine, input: &str) {
    let shown = e.display();
    let hint = e.hints(false).above;
    let first = first_after(e, 'k');
    match first {
        None => assert!(
            hint.is_none(),
            "{input:?}: no Ctrl+K conversion, but hint is {hint:?}"
        ),
        Some(first) => {
            let expected = expected_hint(&shown, &first, Language::Chinese);
            assert_eq!(
                hint, expected,
                "{input:?}: hint {hint:?} != expected {expected:?} (Ctrl+K first {first:?}, shown {shown:?})"
            );
        }
    }
}

fn assert_ja_hint(e: &Engine, input: &str) {
    let shown = e.display();
    let hint = e.hints(false).below;
    let first = first_after(e, 'j');
    match first {
        None => assert!(
            hint.is_none(),
            "{input:?}: no Ctrl+J conversion, but hint is {hint:?}"
        ),
        Some(first) => {
            let expected = expected_hint(&shown, &first, Language::Japanese);
            assert_eq!(
                hint, expected,
                "{input:?}: hint {hint:?} != expected {expected:?} (Ctrl+J first {first:?}, shown {shown:?})"
            );
        }
    }
}

fn zh_engine() -> Engine {
    let mut e = Engine::default();
    e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
    e
}

fn zh_lm_engine() -> Engine {
    let mut e = Engine::default();
    e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture_lm())));
    e
}

fn ja_engine() -> Engine {
    let cfg = Config::from_toml_str(
        "[layout.japanese]\ntable = \"builtin:romaji\"\n",
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
    e
}

const ZH_INPUTS: &[&str] = &[
    "nihao",
    "nh",
    "ni",
    "hao",
    "woaini",
    "woai",
    "zgr",
    "zhongguoren",
    "zhong",
    "beijing",
    "wabj",
    "tiananmen",
    "woaibeijing",
    "xian",
    "xi'an",
    "xianzai",
    "nihao,",
    "nihao,zai",
    "nihao,qqq",
    "3yue",
    "123",
    "0",
    "12",
    "3",
    "qqq",
    "nhao",
    "n'",
    "b'in",
    "shi",
    "si",
    "wo",
    "lv",
    "e",
    "er",
    "yue",
];

const ZH_LM_INPUTS: &[&str] = &[
    "taigui",
    "taiguile",
    "zuoditie",
    "gui",
    "qing",
    "zuo",
    "ditie",
    "tai",
    "le",
    "taigui,le",
    "qingzuo",
];

const JA_INPUTS: &[&str] = &[
    "hal",
    "kanji",
    "boin",
    "kanjinihenkansuru",
    "3gatsu",
    "123",
    "0",
    "ha",
    "gakkou",
    "kanjini",
    "henkan",
    "suru",
    "qqq",
    "a",
];

#[test]
fn chinese_hint_equals_ctrl_k_first_candidate() {
    for input in ZH_INPUTS {
        let mut e = zh_engine();
        type_str(&mut e, input);
        assert_zh_hint(&e, input);
    }
}

#[test]
fn chinese_hint_equals_ctrl_k_with_bigrams() {
    // These are the cases that used to diverge: isolated unigram of a
    // phrase (跪, 做) beat the word that wins in the sentence (贵, 坐).
    for input in ZH_LM_INPUTS {
        let mut e = zh_lm_engine();
        type_str(&mut e, input);
        assert_zh_hint(&e, input);
    }
    let mut e = zh_lm_engine();
    type_str(&mut e, "taigui");
    assert_eq!(e.hints(false).above.as_deref(), Some("太贵"));
    assert_eq!(first_after(&e, 'k').as_deref(), Some("太贵"));
    let mut e = zh_lm_engine();
    type_str(&mut e, "zuoditie");
    assert_eq!(e.hints(false).above.as_deref(), Some("坐地铁"));
    assert_eq!(first_after(&e, 'k').as_deref(), Some("坐地铁"));
    let mut e = zh_lm_engine();
    type_str(&mut e, "taiguile");
    assert_eq!(e.hints(false).above.as_deref(), Some("太贵了"));
    assert_eq!(first_after(&e, 'k').as_deref(), Some("太贵了"));
}

#[test]
fn chinese_hint_equals_ctrl_k_after_learning() {
    let learner = Learner::in_memory().shared();
    let mut e = zh_engine();
    e.set_learner(Some(learner));
    // Pick 泥 for "ni".
    type_str(&mut e, "ni");
    e.handle_key(&ctrl('k'));
    e.handle_key(&KeyEvent::plain(Key::Down));
    let picked = match e.handle_key(&KeyEvent::plain(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    };
    assert_eq!(picked, "泥");

    for input in ["ni", "woaini", "nihao"] {
        let mut e = e.clone();
        e.reset();
        type_str(&mut e, input);
        assert_zh_hint(&e, input);
    }
}

#[test]
fn chinese_hint_equals_ctrl_k_with_user_dict() {
    let dict = UserDict::in_memory().shared();
    dict.lock()
        .unwrap()
        .register(Language::Chinese, "nh", "您好");
    dict.lock()
        .unwrap()
        .register(Language::Chinese, "nihao", "倪好");
    let mut e = zh_engine();
    e.set_user_dict(Some(dict));
    for input in ["nh", "nihao", "woaini", "ni"] {
        let mut e = e.clone();
        e.reset();
        type_str(&mut e, input);
        assert_zh_hint(&e, input);
    }
}

#[test]
fn japanese_hint_equals_ctrl_j_first_candidate() {
    for input in JA_INPUTS {
        let mut e = ja_engine();
        type_str(&mut e, input);
        assert_ja_hint(&e, input);
    }
}

#[test]
fn japanese_hint_equals_ctrl_j_after_learning() {
    let learner = Learner::in_memory().shared();
    let mut e = ja_engine();
    e.set_learner(Some(learner));
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    e.handle_key(&KeyEvent::plain(Key::Down));
    e.handle_key(&KeyEvent::plain(Key::Down));
    let picked = match e.handle_key(&KeyEvent::plain(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    };
    assert_eq!(picked, "幹事");

    for input in ["kanji", "kanjini", "kanjinihenkansuru"] {
        let mut e = e.clone();
        e.reset();
        type_str(&mut e, input);
        assert_ja_hint(&e, input);
    }
}

#[test]
fn japanese_hint_equals_ctrl_j_with_user_dict() {
    let dict = UserDict::in_memory().shared();
    dict.lock()
        .unwrap()
        .register(Language::Japanese, "かんじ", "柑子");
    let mut e = ja_engine();
    e.set_user_dict(Some(dict));
    for input in ["kanji", "kanjini", "hal"] {
        let mut e = e.clone();
        e.reset();
        type_str(&mut e, input);
        assert_ja_hint(&e, input);
    }
}
