//! The Chinese and English words of sanmi-dict as peers of the Japanese
//! ones (`sanmi-dict-zh.dict`, `sanmi-dict-en.dict`).

use std::path::Path;
use std::sync::Arc;

use crate::config::Config;
use crate::en::EnDictionary;
use crate::engine::Engine;
use crate::jaextra::{ExtraBuilder, ExtraDictionary, Meta};
use crate::keys::{Key, KeyEvent, Modifiers};

fn ctrl(c: char) -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char(c), m)
}

fn dict(words: &[(&str, i16, &str)]) -> Arc<ExtraDictionary> {
    let mut b = ExtraBuilder::new(1, Meta::new());
    for (r, c, s) in words {
        b.add(r, 0, 0, *c, s);
    }
    Arc::new(ExtraDictionary::from_bytes(b.build().unwrap()).unwrap())
}

fn engine(extra: &str) -> Engine {
    let cfg = Config::from_toml_str(
        &format!("[layout.japanese]\ntable = \"builtin:romaji\"\n{extra}"),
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
    e
}

fn typed(e: &mut Engine, s: &str) {
    for c in s.chars() {
        e.handle_key(&KeyEvent::ch(c));
    }
}

/// The candidates after Ctrl+`key` on `keys`.
fn candidates(e: &Engine, keys: &str, key: char) -> Vec<String> {
    let mut e = e.clone();
    typed(&mut e, keys);
    e.handle_key(&ctrl(key));
    e.conversion()
        .map(|c| c.candidates().to_vec())
        .unwrap_or_default()
}

#[test]
fn chinese_words_of_sanmi_dict_are_offered_and_merged_by_cost() {
    let mut e = engine("");
    // Not in the dictionary at all.
    assert!(!candidates(&e, "xiaoyu", 'k').contains(&"小雨".to_string()));
    e.set_sanmi_chinese_dictionary(Some(dict(&[
        ("xiaoyu", 100, "小雨"),
        // The fixture has 月 (yue) at 700: this one is cheaper.
        ("yue", 100, "乐"),
    ])));
    assert_eq!(candidates(&e, "xiaoyu", 'k')[0], "小雨");
    assert_eq!(candidates(&e, "yue", 'k')[0], "乐");
    assert!(candidates(&e, "yue", 'k').contains(&"月".to_string()));
}

#[test]
fn a_dearer_chinese_word_ranks_below_the_dictionarys() {
    let mut e = engine("");
    e.set_sanmi_chinese_dictionary(Some(dict(&[("yue", 30_000, "乐")])));
    let c = candidates(&e, "yue", 'k');
    assert_eq!(c[0], "月");
    assert!(c.contains(&"乐".to_string()), "{c:?}");
}

#[test]
fn sanmi_dict_can_be_turned_off_for_chinese_and_english() {
    let mut e = engine("[dict]\nsanmi_dict = false\n");
    e.set_sanmi_chinese_dictionary(Some(dict(&[("xiaoyu", 100, "小雨")])));
    e.set_sanmi_english_dictionary(Some(dict(&[("btw", 100, "by the way")])));
    assert!(!candidates(&e, "xiaoyu", 'k').contains(&"小雨".to_string()));
    assert!(!candidates(&e, "btw", 'e').contains(&"by the way".to_string()));
}

#[test]
fn english_words_of_sanmi_dict_come_after_the_spelling() {
    let mut e = engine("");
    e.set_sanmi_english_dictionary(Some(dict(&[
        ("btw", 5000, "by the way"),
        ("btw", 3000, "BTW"),
        ("nagato", 5000, "Nagato"),
    ])));
    assert_eq!(candidates(&e, "btw", 'e'), ["btw", "BTW", "by the way"]);
    // A registered word is never spell-corrected: `nagato` is only
    // itself and the registered spelling.
    assert_eq!(candidates(&e, "nagato", 'e'), ["nagato", "Nagato"]);
    assert_eq!(candidates(&e, "Nagato", 'e'), ["Nagato"]);
    // Other words are untouched.
    assert!(candidates(&e, "negat", 'e').contains(&"negate".to_string()));
}
