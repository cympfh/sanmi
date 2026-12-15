//! The spaces between English and Japanese / Chinese
//! (`[smart_convert] space_cjk_to_en` / `space_en_to_cjk`).

use std::path::Path;
use std::sync::Arc;

use crate::keys::{Key, KeyEvent, Modifiers};
use crate::{Config, Engine, Response};

fn engine(extra: &str) -> Engine {
    let toml = format!("[layout.japanese]\ntable = \"builtin:romaji\"\n{extra}");
    let mut e = Engine::new(Config::from_toml_str(&toml, Path::new(".")).unwrap());
    e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
    e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
    let words = [
        ("hello".to_string(), 32_960_381u64),
        ("world".to_string(), 20_000_000u64),
        ("program".to_string(), 300_000u64),
        ("programs".to_string(), 140_000u64),
    ];
    e.set_english_dictionary(Some(Arc::new(
        crate::en::EnDictionary::from_bytes(crate::en::build(words).unwrap()).unwrap(),
    )));
    e
}

fn typed(e: &mut Engine, s: &str) {
    for c in s.chars() {
        e.handle_key(&KeyEvent::ch(c));
    }
}

fn key(k: Key) -> KeyEvent {
    KeyEvent::plain(k)
}

fn ctrl(c: char) -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char(c), m)
}

fn text(s: &str) -> Response {
    Response::Commit { text: s.into() }
}

/// Commits `keys` converted with Ctrl+J (`kana` -> 仮名) or Ctrl+K
/// (`nihao` -> 你好) by Enter.
fn commit_cjk(e: &mut Engine, keys: &str, chord: char) -> Response {
    typed(e, keys);
    e.handle_key(&ctrl(chord));
    e.handle_key(&key(Key::Enter))
}

/// Types `word`, Space (the English conversion), Enter.
fn english_with_space_enter(e: &mut Engine, word: &str) -> Response {
    typed(e, word);
    e.handle_key(&key(Key::Space));
    assert_eq!(e.conversion_language(), Some(crate::Language::English));
    e.handle_key(&key(Key::Enter))
}

#[test]
fn english_after_japanese_or_chinese_gets_a_space() {
    let mut e = engine("");
    assert_eq!(commit_cjk(&mut e, "kana", 'j'), text("仮名"));
    assert_eq!(english_with_space_enter(&mut e, "hello"), text(" hello"));
    // Now the last commit ends with an English letter: no space.
    assert_eq!(english_with_space_enter(&mut e, "world"), text("world"));

    let mut e = engine("");
    assert_eq!(commit_cjk(&mut e, "nihao", 'k'), text("你好"));
    assert_eq!(english_with_space_enter(&mut e, "hello"), text(" hello"));
}

#[test]
fn the_space_comes_with_the_word_however_it_is_committed() {
    // The next key commits it (and starts the next word).
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('x')),
        Response::CommitAndUpdate {
            text: " hello ".into(),
            display: "x".into()
        }
    );
    // Punctuation after the word: space before, none after.
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('.')),
        Response::CommitAndUpdate {
            text: " hello".into(),
            display: ".".into()
        }
    );
    // Shift+Space: the space before and the one after.
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    assert_eq!(
        e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
        text(" hello ")
    );
    // Ctrl+E is the same conversion.
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "hello");
    e.handle_key(&ctrl('e'));
    assert_eq!(e.handle_key(&key(Key::Enter)), text(" hello"));
}

#[test]
fn no_space_after_punctuation_brackets_or_a_space() {
    // A commit that ends with punctuation: the key after Japanese.
    let mut e = engine("");
    typed(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    // `.` commits 仮名 and starts a composition of its own; ending it
    // with Space and Enter commits `.`
    e.handle_key(&KeyEvent::ch('.'));
    e.handle_key(&key(Key::Space));
    assert_eq!(e.handle_key(&key(Key::Enter)), text("."));
    assert_eq!(english_with_space_enter(&mut e, "hello"), text("hello"));
    // Japanese / Chinese text that ends with punctuation or a closing
    // bracket (full-width as converted).
    for (keys, chord) in [
        ("kana.", 'j'),
        ("kana,", 'j'),
        ("kana!", 'j'),
        ("kana?", 'j'),
        ("kana)", 'j'),
        ("kana]", 'j'),
        ("kana\"", 'j'),
        ("nihao.", 'k'),
        ("nihao,", 'k'),
    ] {
        let mut e = engine("");
        let Response::Commit { text: shown } = commit_cjk(&mut e, keys, chord) else {
            panic!("{keys}");
        };
        let last = shown.chars().last().unwrap();
        assert!(
            !super::engine::is_cjk_for_tests(last),
            "{keys}: {shown:?} ends with {last:?}"
        );
        assert_eq!(
            english_with_space_enter(&mut e, "hello"),
            text("hello"),
            "{keys}: {shown:?}"
        );
    }
}

#[test]
fn shift_space_after_japanese_leaves_a_space_so_none_is_added() {
    let mut e = engine("");
    typed(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    assert_eq!(
        e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
        text("仮名 ")
    );
    assert_eq!(english_with_space_enter(&mut e, "hello"), text("hello"));
}

#[test]
fn raw_english_and_japanese_judged_input_get_no_space() {
    // English letters committed raw with Enter.
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "hello");
    assert_eq!(e.handle_key(&key(Key::Enter)), text("hello"));
    // Japanese / Chinese judged by Space.
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "kana");
    e.handle_key(&key(Key::Space));
    assert_eq!(e.conversion_language(), Some(crate::Language::Japanese));
    assert_eq!(e.handle_key(&key(Key::Enter)), text("仮名"));
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.handle_key(&key(Key::Enter)), text("仮名"));
}

#[test]
fn keys_the_application_handles_forget_the_last_commit() {
    for k in [
        Key::Left,
        Key::Right,
        Key::Up,
        Key::Down,
        Key::Backspace,
        Key::Enter,
        Key::Space,
    ] {
        let mut e = engine("");
        commit_cjk(&mut e, "kana", 'j');
        // Nothing is composed: the application gets the key.
        assert_eq!(e.handle_key(&key(k)), Response::NotHandled, "{k:?}");
        assert_eq!(
            english_with_space_enter(&mut e, "hello"),
            text("hello"),
            "{k:?}"
        );
    }
    // A focus or context change (the text service calls this).
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    e.forget_context();
    assert_eq!(english_with_space_enter(&mut e, "hello"), text("hello"));
    // Keys the engine handles itself do not forget: Backspace inside the
    // composition.
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "helloo");
    e.handle_key(&key(Key::Backspace));
    e.handle_key(&key(Key::Space));
    assert_eq!(e.handle_key(&key(Key::Enter)), text(" hello"));
}

#[test]
fn space_cjk_to_en_can_be_turned_off() {
    let mut e = engine("[smart_convert]\nspace_cjk_to_en = false\n");
    commit_cjk(&mut e, "kana", 'j');
    assert_eq!(english_with_space_enter(&mut e, "hello"), text("hello"));
    // The other direction is independent: still on.
    let mut e = engine("[smart_convert]\nspace_cjk_to_en = false\n");
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('k')),
        Response::CommitAndUpdate {
            text: "hello ".into(),
            display: "k".into()
        }
    );
}

#[test]
fn space_en_to_cjk_on_types_the_space_with_the_first_key() {
    let mut e = engine("");
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('k')),
        Response::CommitAndUpdate {
            text: "hello ".into(),
            display: "k".into()
        }
    );
}

#[test]
fn space_en_to_cjk_off_keeps_the_space_between_english_words_only() {
    let off = "[smart_convert]\nspace_en_to_cjk = false\n";
    // English then Japanese: no space.
    let mut e = engine(off);
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('k')),
        Response::CommitAndUpdate {
            text: "hello".into(),
            display: "k".into()
        }
    );
    typed(&mut e, "ana");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.handle_key(&key(Key::Enter)), text("仮名"));
    // ... and by Space judged Japanese: the same.
    let mut e = engine(off);
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    e.handle_key(&KeyEvent::ch('k'));
    typed(&mut e, "ana");
    e.handle_key(&key(Key::Space));
    assert_eq!(e.conversion_language(), Some(crate::Language::Japanese));
    assert_eq!(e.handle_key(&key(Key::Enter)), text("仮名"));
    // Chinese: the same.
    let mut e = engine(off);
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    e.handle_key(&KeyEvent::ch('n'));
    typed(&mut e, "ihao");
    e.handle_key(&ctrl('k'));
    assert_eq!(e.handle_key(&key(Key::Enter)), text("你好"));
    // English then English: the space stays (it comes with the next word).
    let mut e = engine(off);
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('w')),
        Response::CommitAndUpdate {
            text: "hello".into(),
            display: "w".into()
        }
    );
    typed(&mut e, "orld");
    e.handle_key(&key(Key::Space));
    assert_eq!(e.handle_key(&key(Key::Enter)), text(" world"));
    // Typed raw and committed with Enter: the space too.
    let mut e = engine(off);
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    e.handle_key(&KeyEvent::ch('w'));
    typed(&mut e, "orld");
    assert_eq!(e.handle_key(&key(Key::Enter)), text(" world"));
    // Three words.
    let mut e = engine(off);
    let mut out = String::new();
    for c in "hello world hello".chars() {
        let ev = if c == ' ' {
            key(Key::Space)
        } else {
            KeyEvent::ch(c)
        };
        if let Response::CommitAndUpdate { text, .. } | Response::Commit { text } =
            e.handle_key(&ev)
        {
            out += &text;
        }
    }
    e.handle_key(&key(Key::Space));
    if let Response::Commit { text } = e.handle_key(&key(Key::Enter)) {
        out += &text;
    }
    assert_eq!(out, "hello world hello");
    // Giving up on the word drops the owed space.
    let mut e = engine(off);
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    e.handle_key(&KeyEvent::ch('w'));
    e.handle_key(&key(Key::Escape));
    assert!(!e.is_composing());
    typed(&mut e, "world");
    assert_eq!(e.handle_key(&key(Key::Enter)), text("world"));
}

#[test]
fn both_spaces_are_typed_around_english_between_japanese() {
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('k')),
        Response::CommitAndUpdate {
            text: " hello ".into(),
            display: "k".into()
        }
    );
}

#[test]
fn registration_uses_the_word_so_far() {
    let mut e = engine("");
    // The document ends with Japanese, but the registered word starts empty.
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "aiu");
    e.handle_key(&ctrl('r'));
    typed(&mut e, "hello");
    e.handle_key(&key(Key::Space));
    e.handle_key(&key(Key::Enter));
    assert!(e.display().ends_with("：hello"), "{}", e.display());
    // Japanese in the word, then English: a space between.
    typed(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Enter));
    typed(&mut e, "world");
    e.handle_key(&key(Key::Space));
    e.handle_key(&key(Key::Enter));
    assert!(
        e.display().ends_with("：hello仮名 world"),
        "{}",
        e.display()
    );
    // Enter with nothing typed registers the word.
    assert_eq!(e.handle_key(&key(Key::Enter)), text("hello仮名 world"));
}

#[test]
fn the_completion_list_with_nothing_picked_is_the_english_conversion() {
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "prog");
    assert!(e.candidate_page().is_some());
    e.handle_key(&key(Key::Space));
    assert_eq!(e.handle_key(&key(Key::Enter)), text(" prog"));
    // A picked word is committed as picked, without the space.
    let mut e = engine("");
    commit_cjk(&mut e, "kana", 'j');
    typed(&mut e, "prog");
    e.handle_key(&key(Key::Tab));
    assert_eq!(e.handle_key(&key(Key::Enter)), text("program"));
}

#[test]
fn cjk_characters() {
    for c in "あいうんゔァヴー々〆漢字語你好ｱｶﾝ㐀𠀀ㄅ".chars() {
        assert!(super::engine::is_cjk_for_tests(c), "{c}");
    }
    for c in "。、，．！？」』）】)]} \n.aZ9ＡＢ한ö…".chars() {
        assert!(!super::engine::is_cjk_for_tests(c), "{c}");
    }
}
