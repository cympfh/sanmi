//! English word completion in the engine (`[english] completion`): the
//! list, the keys, capitals, inflected forms, kana that is not English,
//! learning and the setting.

use std::path::Path;
use std::sync::Arc;

use crate::en::EnDictionary;
use crate::jaextra::{ExtraBuilder, ExtraDictionary, Meta};
use crate::keys::{Key, KeyEvent, Modifiers};
use crate::layout::Language;
use crate::learn::Learner;
use crate::{Config, Engine, Response};

fn en() -> Arc<EnDictionary> {
    let words: &[(&str, u64)] = &[
        ("program", 300),
        ("programs", 140),
        ("programming", 90),
        ("programmed", 30),
        ("progress", 120),
        ("went", 680),
        ("wentworth", 1),
        ("write", 500),
        ("written", 980),
        ("writing", 830),
        ("writes", 100),
        ("wrote", 400),
        ("kaishaku", 5),
        ("hello", 330),
        ("help", 900),
        ("the", 23_000),
        ("then", 9_000),
        ("there", 8_000),
    ];
    Arc::new(EnDictionary::from_entries(words.iter().map(|(w, c)| (w.to_string(), *c))).unwrap())
}

fn sanmi_en(words: &[(&str, i16, &str)]) -> Arc<ExtraDictionary> {
    let mut b = ExtraBuilder::new(1, Meta::new());
    for (r, c, s) in words {
        b.add(r, 0, 0, *c, s);
    }
    Arc::new(ExtraDictionary::from_bytes(b.build().unwrap()).unwrap())
}

fn engine_with(toml: &str) -> Engine {
    let cfg = Config::from_toml_str(
        &format!("{toml}\n[layout.japanese]\ntable = \"builtin:romaji\"\n"),
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_english_dictionary(Some(en()));
    e
}

fn engine() -> Engine {
    engine_with("")
}

fn shift() -> Modifiers {
    let mut m = Modifiers::NONE;
    m.shift = true;
    m
}

fn ctrl(c: char) -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char(c), m)
}

fn key(k: Key) -> KeyEvent {
    KeyEvent::plain(k)
}

fn type_str(e: &mut Engine, s: &str) -> Response {
    let mut last = Response::NotHandled;
    for c in s.chars() {
        let ev = if c.is_ascii_uppercase() {
            KeyEvent::new(Key::Char(c), shift())
        } else {
            KeyEvent::ch(c)
        };
        last = e.handle_key(&ev);
    }
    last
}

fn words(e: &Engine) -> Vec<String> {
    e.candidate_page()
        .map(|p| p.items.into_iter().map(|(_, w)| w).collect())
        .unwrap_or_default()
}

fn commit(e: &mut Engine) -> String {
    match e.handle_key(&key(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    }
}

#[test]
fn three_letters_list_the_words_most_used_first() {
    let mut e = engine();
    type_str(&mut e, "pr");
    assert!(e.candidate_page().is_none());
    let r = type_str(&mut e, "o");
    assert_eq!(
        r,
        Response::Update {
            display: "pro".into(),
            converted: true
        }
    );
    assert_eq!(
        words(&e),
        [
            "program",
            "programs",
            "progress",
            "programming",
            "programmed"
        ]
    );
    let page = e.candidate_page().unwrap();
    assert_eq!(page.selected, None);
    assert!(page.items.iter().all(|(label, _)| label.is_empty()));
    // The hint windows are hidden meanwhile.
    assert!(e.hints(false).is_empty());
}

#[test]
fn inflected_and_irregular_forms_are_listed() {
    let mut e = engine();
    type_str(&mut e, "wri");
    assert_eq!(words(&e), ["written", "writing", "write", "writes"]);
    e.reset();
    type_str(&mut e, "wro");
    assert_eq!(words(&e), ["wrote"]);
    e.reset();
    // `wen` is うぇん in romaji; one more letter and it is English.
    type_str(&mut e, "wen");
    assert!(e.candidate_page().is_none());
    type_str(&mut e, "t");
    assert_eq!(words(&e), ["wentworth"]);
}

#[test]
fn enter_and_space_keep_what_was_typed_until_a_word_is_picked() {
    let mut e = engine();
    type_str(&mut e, "prog");
    assert_eq!(commit(&mut e), "prog");
    // Space starts the English conversion with the space owed: nothing is
    // committed yet, the next word's first key commits `prog` and the space.
    type_str(&mut e, "prog");
    let r = e.handle_key(&key(Key::Space));
    assert!(
        matches!(
            r,
            Response::Update {
                converted: true,
                ..
            }
        ),
        "{r:?}"
    );
    assert_eq!(e.display(), "prog");
    assert_eq!(
        e.handle_key(&KeyEvent::ch('x')),
        Response::CommitAndUpdate {
            text: "prog ".into(),
            display: "x".into()
        }
    );
}

#[test]
fn a_picked_word_commits_with_enter_and_space_moves_on() {
    let mut e = engine();
    type_str(&mut e, "prog");
    e.handle_key(&key(Key::Tab));
    assert_eq!(e.display(), "program");
    assert_eq!(commit(&mut e), "program");
    type_str(&mut e, "prog");
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Down));
    assert_eq!(e.display(), "programs");
    // Space does not commit once a word is picked: it picks the next one.
    let r = e.handle_key(&key(Key::Space));
    assert!(matches!(r, Response::Update { .. }), "{r:?}");
    assert_eq!(e.candidate_page().unwrap().selected, Some(2));
    let shown = e.display();
    assert_ne!(shown, "programs");
    assert!(e.is_composing());
    // Enter commits the word alone; Shift+Space commits it and a space.
    assert_eq!(commit(&mut e), shown);
    type_str(&mut e, "prog");
    e.handle_key(&key(Key::Tab));
    assert_eq!(
        e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
        Response::Commit {
            text: "program ".into()
        }
    );
}

#[test]
fn the_list_keys_are_the_emoji_lists() {
    let mut e = engine();
    type_str(&mut e, "prog");
    e.handle_key(&ctrl('n'));
    e.handle_key(&ctrl('n'));
    assert_eq!(e.candidate_page().unwrap().selected, Some(1));
    e.handle_key(&ctrl('p'));
    assert_eq!(e.candidate_page().unwrap().selected, Some(0));
    e.handle_key(&KeyEvent::new(Key::Tab, shift()));
    assert_eq!(e.candidate_page().unwrap().selected, Some(4));
    e.handle_key(&key(Key::Up));
    assert_eq!(e.candidate_page().unwrap().selected, Some(3));
    // The number keys type.
    let r = e.handle_key(&KeyEvent::ch('1'));
    assert!(matches!(r, Response::CommitAndUpdate { .. }), "{r:?}");
}

#[test]
fn escape_and_backspace_drop_the_pick_first() {
    let mut e = engine();
    type_str(&mut e, "prog");
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Escape));
    assert_eq!(e.display(), "prog");
    assert_eq!(e.candidate_page().unwrap().selected, None);
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Backspace));
    assert_eq!(e.display(), "prog");
    e.handle_key(&key(Key::Backspace));
    assert_eq!(e.display(), "pro");
    assert_eq!(e.handle_key(&key(Key::Escape)), Response::Cancel);
}

#[test]
fn typing_after_a_pick_goes_on_or_commits_like_the_emoji_list() {
    let mut e = engine();
    type_str(&mut e, "prog");
    e.handle_key(&key(Key::Down));
    // A letter: back to typing the word.
    let r = e.handle_key(&KeyEvent::ch('r'));
    assert_eq!(
        r,
        Response::Update {
            display: "progr".into(),
            converted: true
        }
    );
    assert_eq!(e.candidate_page().unwrap().selected, None);
    // Anything else: the word, then a new composition.
    e.handle_key(&key(Key::Down));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('.')),
        Response::CommitAndUpdate {
            text: "program".into(),
            display: ".".into()
        }
    );
}

#[test]
fn capitals_follow_what_was_typed() {
    let mut e = engine();
    type_str(&mut e, "Prog");
    assert_eq!(words(&e)[0], "Program");
    e.handle_key(&key(Key::Down));
    assert_eq!(commit(&mut e), "Program");
    type_str(&mut e, "PROG");
    assert_eq!(words(&e)[0], "PROGRAM");
    e.reset();
    // A capitalized dictionary word stays capitalized.
    e.set_sanmi_english_dictionary(Some(sanmi_en(&[("london", 100, "London")])));
    type_str(&mut e, "lond");
    assert_eq!(words(&e), ["London"]);
    e.reset();
    type_str(&mut e, "LOND");
    assert_eq!(words(&e), ["LONDON"]);
}

#[test]
fn keys_that_read_as_kana_list_nothing() {
    let mut e = engine();
    // かいしゃ: romaji; kaishaku is in the word list but is not offered.
    type_str(&mut e, "kaisha");
    assert!(e.candidate_page().is_none());
    // `kai` is kana too.
    e.reset();
    type_str(&mut e, "kai");
    assert!(e.candidate_page().is_none());
    // `the` is てぇ in romaji: nothing until it stops being kana.
    e.reset();
    type_str(&mut e, "the");
    assert!(e.candidate_page().is_none());
    type_str(&mut e, "r");
    assert_eq!(words(&e), ["there"]);
}

#[test]
fn the_kana_table_in_use_decides() {
    // With gogyo `kai` is not kana, so the list is there.
    let cfg = Config::from_toml_str(
        "[layout.japanese]\ntable = \"builtin:gogyo\"\n",
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_english_dictionary(Some(en()));
    type_str(&mut e, "kai");
    assert!(e.kana_text().chars().any(|c| c.is_ascii_alphabetic()));
    assert_eq!(words(&e), ["kaishaku"]);
}

#[test]
fn not_in_chinese_mode_nor_in_password_fields() {
    let mut e = engine();
    e.set_last_mode(Language::Chinese);
    type_str(&mut e, "prog");
    assert!(e.candidate_page().is_none());
    e.reset();
    e.set_last_mode(Language::English);
    type_str(&mut e, "prog");
    assert!(e.candidate_page().is_some());
    e.reset();
    e.set_private(true);
    type_str(&mut e, "prog");
    assert!(e.candidate_page().is_none());
}

#[test]
fn emoji_names_conversion_and_registration_come_first() {
    let mut e = engine();
    // `:hel` is an emoji name: the emoji list (or none), not the words.
    type_str(&mut e, ":hel");
    assert!(words(&e).iter().all(|w| w.starts_with(":hel")));
    e.reset();
    type_str(&mut e, "prog");
    e.handle_key(&ctrl('e'));
    assert!(e.conversion().is_some());
    assert!(!words(&e).contains(&"programs".to_string()));
    e.reset();
    type_str(&mut e, "neko");
    e.handle_key(&ctrl('r'));
    type_str(&mut e, "prog");
    assert!(!words(&e).contains(&"programs".to_string()));
}

#[test]
fn digits_before_a_word_or_inside_it_list_nothing() {
    let mut e = engine();
    type_str(&mut e, "3prog");
    assert!(e.candidate_page().is_none());
    e.reset();
    type_str(&mut e, "pro9");
    assert!(e.candidate_page().is_none());
    // After a mark the word starts afresh; the text before it stays.
    e.reset();
    type_str(&mut e, "a.prog");
    e.handle_key(&key(Key::Down));
    assert_eq!(e.display(), "a.program");
    assert_eq!(commit(&mut e), "a.program");
}

#[test]
fn a_picked_word_is_listed_first_next_time() {
    let learner = Learner::in_memory().shared();
    let mut e = engine();
    e.set_learner(Some(learner.clone()));
    type_str(&mut e, "prog");
    for _ in 0..4 {
        e.handle_key(&key(Key::Down));
    }
    assert_eq!(commit(&mut e), "programming");
    type_str(&mut e, "pro");
    assert_eq!(words(&e)[0], "programming");
    // Stored as English, apart from conversions.
    let snap = learner.lock().unwrap().snapshot();
    assert_eq!(snap.completion.get("programming").len(), 1);
    assert!(snap.get(Language::English).is_none());
    // Learning off: not learned, not used.
    let mut e = engine_with("[learning]\nenabled = false\n");
    e.set_learner(Some(learner));
    type_str(&mut e, "pro");
    assert_eq!(words(&e)[0], "program");
}

#[test]
fn learned_completions_survive_the_history_file() {
    let mut h = crate::learn::History::default();
    assert!(!h.add(Language::English, "program", "program", 1, 5));
    let mut l = Learner::in_memory();
    assert!(l.learn_completion("program"));
    let text = l.history().to_text();
    assert!(text.contains("e\tprogram\tprogram\t1\t"), "{text}");
    h = crate::learn::History::from_text(&text).unwrap();
    assert!(h.get(Language::English, "program", "program").is_some());
}

#[test]
fn completion_can_be_turned_off() {
    let mut e = engine_with("[english]\ncompletion = false\n");
    let r = type_str(&mut e, "prog");
    assert!(matches!(
        r,
        Response::Update {
            converted: false,
            ..
        }
    ));
    assert!(e.candidate_page().is_none());
    e.handle_key(&key(Key::Down));
    assert_eq!(commit(&mut e), "prog");
}

#[test]
fn test_key_agrees_with_handle_key_while_listing() {
    let mut e = engine();
    type_str(&mut e, "prog");
    for k in [
        key(Key::Down),
        key(Key::Up),
        key(Key::Tab),
        key(Key::PageDown),
        key(Key::Enter),
        key(Key::Escape),
        key(Key::Backspace),
        KeyEvent::ch('1'),
        ctrl('n'),
    ] {
        let eaten = e.test_key(&k);
        let mut probe = e.clone();
        assert_eq!(probe.handle_key(&k) != Response::NotHandled, eaten, "{k:?}");
    }
}
