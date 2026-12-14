//! The Shift preview (`shift_preview`): what the composition shows while
//! Shift is held, and what Shift+Enter commits.

use std::path::Path;
use std::sync::Arc;

use crate::keys::{Key, KeyEvent, Modifiers};
use crate::layout::Language;
use crate::{Config, Engine, Response};

fn engine(toml: &str) -> Engine {
    let cfg = Config::from_toml_str(
        &format!("{toml}\n[layout.japanese]\ntable = \"builtin:romaji\"\n"),
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
    e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
    e
}

fn shift() -> Modifiers {
    Modifiers::shift()
}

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

fn shift_enter(e: &mut Engine) -> Response {
    e.handle_key(&KeyEvent::new(Key::Enter, shift()))
}

fn text(s: &str) -> Response {
    Response::Commit { text: s.into() }
}

#[test]
fn each_mode_shows_its_own_view_while_shift_is_held() {
    for (mode, held) in [
        ("convert", "仮名"),
        ("kana", "かな"),
        ("raw", "kana"),
        ("off", "kana"),
    ] {
        let mut e = engine(&format!("shift_preview = \"{mode}\"\n"));
        type_str(&mut e, "kana");
        assert_eq!(e.preview_text(false), "kana", "{mode}");
        assert_eq!(e.preview_text(true), held, "{mode}");
        assert_eq!(e.shift_preview(), mode != "off");
        // Display only: nothing changed underneath.
        assert!(e.conversion().is_none());
        assert_eq!(e.composition().raw_string(), "kana");
        assert_eq!(e.display(), "kana");
    }
}

#[test]
fn raw_shows_the_keys_when_the_default_display_is_kana() {
    let mut e = engine("display_default = \"kana\"\nshift_preview = \"raw\"\n");
    type_str(&mut e, "kana");
    assert_eq!(e.preview_text(false), "かな");
    assert_eq!(e.preview_text(true), "kana");
    assert_eq!(shift_enter(&mut e), text("kana"));
}

#[test]
fn convert_is_the_first_candidate_space_would_give() {
    let mut e = engine("");
    type_str(&mut e, "kana");
    let shown = e.preview_text(true);
    assert_eq!(shown, "仮名");
    // Space converts: the first candidate is that text.
    e.handle_key(&KeyEvent::plain(Key::Space));
    assert_eq!(e.display(), shown);
}

#[test]
fn convert_follows_the_current_mode() {
    // In 中 mode the same keys that read as Japanese convert as pinyin.
    let mut e = engine("[smart_convert]\nmode_bias = 100.0\n");
    e.set_last_mode(Language::Chinese);
    type_str(&mut e, "nihao");
    assert_eq!(e.preview_text(true), "你好");
    e.handle_key(&KeyEvent::plain(Key::Space));
    assert_eq!(e.display(), "你好");
    // And in あ mode, Japanese.
    let mut e = engine("[smart_convert]\nmode_bias = 100.0\n");
    e.set_last_mode(Language::Japanese);
    type_str(&mut e, "kana");
    assert_eq!(e.preview_text(true), "仮名");
}

#[test]
fn english_keys_show_as_typed() {
    let mut e = engine("");
    type_str(&mut e, "Hello");
    assert_eq!(e.smart_language(), Language::English);
    assert_eq!(e.preview_text(true), "Hello");
    assert_eq!(shift_enter(&mut e), text("Hello"));
}

#[test]
fn shift_enter_commits_exactly_what_is_shown() {
    for mode in ["convert", "kana", "raw", "off"] {
        let mut e = engine(&format!("shift_preview = \"{mode}\"\n"));
        type_str(&mut e, "kana");
        let shown = e.preview_text(true);
        assert_eq!(shift_enter(&mut e), text(&shown), "{mode}");
        assert!(!e.is_composing());
    }
    // The kana's pending tail is resolved, as Enter does.
    let mut e = engine("shift_preview = \"kana\"\n");
    type_str(&mut e, "kan");
    assert_eq!(e.preview_text(true), "かn");
    assert_eq!(shift_enter(&mut e), text("かん"));
}

#[test]
fn enter_without_shift_is_unchanged() {
    for mode in ["convert", "kana", "raw", "off"] {
        let mut e = engine(&format!("shift_preview = \"{mode}\"\n"));
        type_str(&mut e, "kana");
        assert_eq!(e.handle_key(&KeyEvent::plain(Key::Enter)), text("kana"));
    }
}

#[test]
fn shift_changes_nothing_while_converting() {
    let mut e = engine("");
    type_str(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    let shown = e.display();
    assert_eq!(e.preview_text(true), shown);
    assert_eq!(e.preview_text(false), shown);
    assert_eq!(shift_enter(&mut e), text(&shown));
}

#[test]
fn the_candidate_list_keeps_what_it_shows() {
    // An English completion list is showing: Shift does not swap the word.
    let mut e = engine("");
    e.set_english_dictionary(Some(Arc::new(
        crate::en::EnDictionary::from_entries([("program".to_string(), 10u64)]).unwrap(),
    )));
    type_str(&mut e, "prog");
    assert!(e.candidate_page().is_some());
    assert_eq!(e.preview_text(true), "prog");
    assert_eq!(shift_enter(&mut e), text("prog"));
}

#[test]
fn space_with_shift_commits_the_shown_text_and_a_space() {
    let mut e = engine("shift_preview = \"kana\"\n");
    type_str(&mut e, "kana");
    assert_eq!(
        e.handle_key(&KeyEvent::new(Key::Space, shift())),
        text("かな ")
    );
}

#[test]
fn an_empty_composition_has_nothing_to_preview() {
    let e = engine("");
    assert_eq!(e.preview_text(true), "");
}

#[test]
fn commit_english_can_still_be_bound_to_another_key() {
    let mut e = engine("[keys]\ncommit_english = [\"Ctrl+Enter\"]\n");
    type_str(&mut e, "kana");
    assert_eq!(
        e.handle_key(&KeyEvent::new(Key::Enter, {
            let mut m = Modifiers::NONE;
            m.ctrl = true;
            m
        })),
        text("kana")
    );
    type_str(&mut e, "kana");
    assert_eq!(shift_enter(&mut e), text("仮名"));
}

#[test]
fn convert_shows_the_english_conversion_for_english_keys() {
    let mut e = engine("");
    type_str(&mut e, "Hello");
    assert_eq!(e.smart_language(), Language::English);
    let shown = e.preview_text(true);
    // The first candidate of the Ctrl+E conversion, which Space now starts.
    let mut ctrl_e = e.clone();
    ctrl_e.handle_key(&ctrl('e'));
    assert_eq!(shown, ctrl_e.conversion().unwrap().text());
    e.handle_key(&KeyEvent::plain(Key::Space));
    assert_eq!(e.display(), shown);
    // Symbols only, too.
    let mut e = engine("");
    type_str(&mut e, ":)");
    assert_eq!(e.preview_text(true), ":)");
    e.handle_key(&KeyEvent::plain(Key::Space));
    assert_eq!(e.display(), ":)");
}
