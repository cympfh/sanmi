//! Paired brackets: picking another kind of opener changes the closer
//! that pairs with it (nesting aware), and picking a closer changes its
//! opener.

use std::path::Path;
use std::sync::Arc;

use crate::keys::{Key, KeyEvent, Modifiers};
use crate::{Config, Engine, Response};

fn engine() -> Engine {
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

fn ctrl(c: char) -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char(c), m)
}

fn key(k: Key) -> KeyEvent {
    KeyEvent::plain(k)
}

fn convert(e: &mut Engine, s: &str, k: char) -> Vec<String> {
    for c in s.chars() {
        e.handle_key(&KeyEvent::ch(c));
    }
    e.handle_key(&ctrl(k));
    texts(e)
}

fn texts(e: &Engine) -> Vec<String> {
    e.segment_view()
        .unwrap()
        .into_iter()
        .map(|s| s.text)
        .collect()
}

/// Focuses phrase `i` and moves its selection to `text`.
fn pick(e: &mut Engine, i: usize, text: &str) {
    while e.conversion().unwrap().focus > i {
        e.handle_key(&key(Key::Left));
    }
    while e.conversion().unwrap().focus < i {
        e.handle_key(&key(Key::Right));
    }
    for _ in 0..30 {
        if e.conversion().unwrap().focused().current() == text {
            return;
        }
        e.handle_key(&key(Key::Down));
    }
    panic!("{text} is not a candidate of phrase {i}: {:?}", texts(e));
}

fn commit(e: &mut Engine) -> String {
    match e.handle_key(&key(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    }
}

#[test]
fn round_bracket_becomes_kagi_kakko_with_its_closer() {
    let mut e = engine();
    assert_eq!(convert(&mut e, "(kanji)", 'j'), ["（", "漢字", "）"]);
    pick(&mut e, 0, "「");
    assert_eq!(texts(&e), ["「", "漢字", "」"]);
    pick(&mut e, 0, "【");
    assert_eq!(texts(&e), ["【", "漢字", "】"]);
    pick(&mut e, 0, "〔");
    assert_eq!(commit(&mut e), "〔漢字〕");
}

#[test]
fn the_closer_that_pairs_follows_nesting() {
    let mut e = engine();
    assert_eq!(
        convert(&mut e, "[[kanji]ni]", 'j'),
        ["「", "「", "漢字", "」", "に", "」"]
    );
    // The outer opener: only the last closer follows.
    pick(&mut e, 0, "【");
    assert_eq!(texts(&e), ["【", "「", "漢字", "」", "に", "】"]);
    // The inner opener: only the inner closer.
    pick(&mut e, 1, "『");
    assert_eq!(texts(&e), ["【", "『", "漢字", "』", "に", "】"]);
}

#[test]
fn other_kinds_of_brackets_do_not_get_in_the_way() {
    let mut e = engine();
    assert_eq!(
        convert(&mut e, "([kanji])", 'j'),
        ["（", "「", "漢字", "」", "）"]
    );
    pick(&mut e, 0, "『");
    assert_eq!(texts(&e), ["『", "「", "漢字", "」", "』"]);
    pick(&mut e, 1, "【");
    assert_eq!(texts(&e), ["『", "【", "漢字", "】", "』"]);
}

#[test]
fn picking_a_closer_changes_its_opener() {
    let mut e = engine();
    convert(&mut e, "((kanji)ni)", 'j');
    assert_eq!(texts(&e), ["（", "（", "漢字", "）", "に", "）"]);
    pick(&mut e, 5, "】");
    assert_eq!(texts(&e), ["【", "（", "漢字", "）", "に", "】"]);
    pick(&mut e, 3, "」");
    assert_eq!(texts(&e), ["【", "「", "漢字", "」", "に", "】"]);
    // Picking the opener again: its closer follows, picked or not.
    pick(&mut e, 1, "『");
    assert_eq!(commit(&mut e), "【『漢字』に】");
}

#[test]
fn number_keys_pair_too() {
    let mut e = engine();
    convert(&mut e, "(kanji)", 'j');
    // 3rd candidate of `(`: 「. Picking it moves on to the next phrase.
    e.handle_key(&KeyEvent::ch('3'));
    assert_eq!(texts(&e), ["「", "漢字", "」"]);
}

#[test]
fn chinese_brackets_pair() {
    let mut e = engine();
    assert_eq!(convert(&mut e, "(nihao)", 'k'), ["（", "你好", "）"]);
    pick(&mut e, 0, "《");
    assert_eq!(commit(&mut e), "《你好》");
}
