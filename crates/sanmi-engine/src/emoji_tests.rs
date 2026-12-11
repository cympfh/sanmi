//! Emoji in the engine: mixed into the candidates of a Japanese reading
//! (`[emoji] kana`), and the `:name:` shortcodes (`[emoji] shortcode`).

use std::path::Path;
use std::sync::Arc;

use crate::dict::{Builder, Dictionary, FLAG_ATTACH};
use crate::keys::{Key, KeyEvent, Modifiers};
use crate::learn::Learner;
use crate::{Config, Engine, Response};

const HEARTS: [&str; 3] = ["❤️", "💕", "💖"];

/// A tiny dictionary: はーと has many surfaces, ねこ only one.
fn dict() -> Dictionary {
    let n = 5;
    let mut m = vec![1000i16; n * n];
    let mut set = |r: usize, l: usize, c: i16| m[r * n + l] = c;
    set(0, 1, 0); // BOS -> noun
    set(1, 2, 0); // noun -> particle
    set(2, 1, 50); // particle -> noun
    set(1, 0, 0); // noun -> EOS
    let mut b = Builder::new(n, m, 4);
    b.set_flags(2, FLAG_ATTACH);
    b.add("はーと", 1, 1, 1000, "ハート");
    b.add("はーと", 1, 1, 1100, "破斗");
    b.add("はーと", 1, 1, 1200, "刃斗");
    b.add("はーと", 1, 1, 1300, "覇人");
    b.add("はーと", 1, 1, 1400, "葉と");
    b.add("ねこ", 1, 1, 1000, "猫");
    b.add("が", 2, 2, 100, "が");
    b.add("すき", 1, 1, 800, "好き");
    b.add("ひ", 1, 1, 800, "火");
    Dictionary::from_bytes(b.build().unwrap()).unwrap()
}

fn engine_with(toml: &str) -> Engine {
    let cfg = Config::from_toml_str(
        &format!("{toml}\n[layout.japanese]\ntable = \"builtin:romaji\"\n"),
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_dictionary(Some(Arc::new(dict())));
    e
}

fn engine() -> Engine {
    engine_with("")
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
        last = e.handle_key(&KeyEvent::ch(c));
    }
    last
}

fn commit(e: &mut Engine) -> String {
    match e.handle_key(&key(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    }
}

/// The candidates of the focused phrase after typing `s` and Ctrl+J.
fn candidates(e: &mut Engine, s: &str) -> Vec<String> {
    type_str(e, s);
    e.handle_key(&ctrl('j'));
    e.conversion().unwrap().candidates().to_vec()
}

fn is_emoji(s: &str) -> bool {
    crate::emoji::data().offers("はーと", s) || crate::emoji::data().offers("ねこ", s)
}

// --- by reading --------------------------------------------------------

#[test]
fn a_reading_offers_emoji_after_the_first_four_candidates() {
    let mut e = engine();
    let c = candidates(&mut e, "ha-to");
    assert_eq!(c[0], "ハート");
    // Plain candidates first: the four dictionary words and the kana forms
    // that go with them come before any emoji.
    let first = c.iter().position(|s| is_emoji(s)).unwrap();
    assert_eq!(first, 4, "{c:?}");
    assert!(c[..4].iter().all(|s| !is_emoji(s)), "{c:?}");
    for h in HEARTS {
        assert!(c.contains(&h.to_string()), "{h} in {c:?}");
    }
}

#[test]
fn an_emoji_is_never_the_first_candidate() {
    let mut e = engine();
    let c = candidates(&mut e, "neko");
    assert_eq!(c[0], "猫");
    // Fewer than four ordinary candidates: the emoji follow all of them.
    let first = c.iter().position(|s| is_emoji(s)).unwrap();
    assert!(first >= 1, "{c:?}");
    assert!(c[..first].iter().all(|s| !is_emoji(s)));
    assert!(c.contains(&"🐱".to_string()), "{c:?}");
    // Space (smart conversion) lands on the ordinary first candidate too.
    let mut e = engine();
    type_str(&mut e, "neko");
    e.handle_key(&key(Key::Space));
    assert_eq!(commit(&mut e), "猫");
}

#[test]
fn emoji_can_be_picked_and_committed() {
    let mut e = engine();
    let c = candidates(&mut e, "ha-to");
    let i = c.iter().position(|s| s == "💕").unwrap();
    for _ in 0..i {
        e.handle_key(&key(Key::Down));
    }
    assert_eq!(commit(&mut e), "💕");
}

#[test]
fn a_phrase_with_its_particle_has_no_emoji_until_it_is_shrunk() {
    let mut e = engine();
    type_str(&mut e, "ha-togasuki");
    e.handle_key(&ctrl('j'));
    let c = e.conversion().unwrap();
    let texts: Vec<&str> = c.segments.iter().map(|s| s.current()).collect();
    assert_eq!(texts, ["ハートが", "好き"]);
    // はーとが is not a reading of any emoji, and 好き has none either.
    assert!(!c.segments[0].candidates.iter().any(|s| is_emoji(s)));
    assert!(!c.segments[1].candidates.iter().any(|s| is_emoji(s)));
    // Shortened to はーと it is.
    e.handle_key(&KeyEvent::new(Key::Left, shift()));
    let c = e.conversion().unwrap();
    assert_eq!(c.focused().current(), "ハート");
    assert!(c.focused().candidates.iter().any(|s| s == "❤️"));
}

#[test]
fn a_one_kana_reading_offers_no_emoji() {
    // ひ is 🔥 in the data (and 火 here), but one kana is too short.
    let mut e = engine();
    let c = candidates(&mut e, "hi");
    assert_eq!(c[0], "火");
    assert!(!c.iter().any(|s| s == "🔥"), "{c:?}");
}

#[test]
fn kana_can_be_turned_off() {
    let mut e = engine_with("[emoji]\nkana = false\n");
    let c = candidates(&mut e, "ha-to");
    assert!(!c.iter().any(|s| is_emoji(s)), "{c:?}");
    // And on again by a reload.
    let on = Config::from_toml_str(
        "[layout.japanese]\ntable = \"builtin:romaji\"\n",
        Path::new("."),
    )
    .unwrap();
    e.set_config(on);
    e.reset();
    let c = candidates(&mut e, "ha-to");
    assert!(c.iter().any(|s| s == "❤️"), "{c:?}");
}

fn shift() -> Modifiers {
    let mut m = Modifiers::NONE;
    m.shift = true;
    m
}

#[test]
fn picking_an_emoji_is_not_learned() {
    let learner = Learner::in_memory().shared();
    let mut e = engine();
    e.set_learner(Some(learner));
    let c = candidates(&mut e, "ha-to");
    let i = c.iter().position(|s| s == "💖").unwrap();
    for _ in 0..i {
        e.handle_key(&key(Key::Down));
    }
    assert_eq!(commit(&mut e), "💖");
    // Next time the ordinary first candidate is still first.
    let c = candidates(&mut e, "ha-to");
    assert_eq!(c[0], "ハート", "{c:?}");
    assert_eq!(c.iter().position(|s| s == "💖"), Some(i));
}

#[test]
fn katakana_and_hiragana_conversion_stay_plain() {
    let mut e = engine();
    type_str(&mut e, "ha-to");
    e.handle_key(&ctrl('i'));
    let c = e.conversion().unwrap();
    assert_eq!(c.focused().current(), "ハート");
    assert!(!c.candidates().iter().any(|s| is_emoji(s)));
}

// --- :name: ------------------------------------------------------------

fn items(e: &Engine) -> Vec<(String, String)> {
    e.candidate_page().map(|p| p.items).unwrap_or_default()
}

fn phrases(e: &Engine) -> Vec<(String, bool)> {
    e.segment_view()
        .unwrap()
        .into_iter()
        .map(|s| (s.text, s.focused))
        .collect()
}

#[test]
fn a_colon_and_part_of_a_name_list_the_emoji() {
    let mut e = engine();
    // Just a colon, or one name character: still plain text.
    assert!(matches!(
        type_str(&mut e, ":"),
        Response::Update {
            converted: false,
            ..
        }
    ));
    assert!(e.candidate_page().is_none());
    type_str(&mut e, "h");
    assert!(e.candidate_page().is_none());
    // Two: the list.
    let r = type_str(&mut e, "e");
    assert_eq!(
        r,
        Response::Update {
            display: ":he".into(),
            converted: true
        }
    );
    let page = e.candidate_page().unwrap();
    assert_eq!(page.selected, None);
    assert!(page.items.iter().all(|(_, n)| n.starts_with(":he")));
    type_str(&mut e, "a");
    // The shortest name first, with the emoji beside it.
    assert_eq!(
        items(&e)[0],
        ("❤️".to_string(), ":heart:".to_string()),
        "{:?}",
        items(&e)
    );
    assert_eq!(phrases(&e), [(":hea".to_string(), true)]);
    // Nothing is hinted below or above it.
    assert!(e.hints(false).is_empty());
}

#[test]
fn enter_commits_the_typed_name_unless_one_is_picked() {
    let mut e = engine();
    type_str(&mut e, ":hea");
    assert_eq!(commit(&mut e), ":hea");
    assert!(!e.is_composing());
    type_str(&mut e, ":hea");
    e.handle_key(&key(Key::Down));
    assert_eq!(commit(&mut e), "❤️");
}

#[test]
fn arrows_move_through_the_list_and_show_the_pick() {
    let mut e = engine();
    type_str(&mut e, ":hea");
    assert!(items(&e).len() > 2);
    let r = e.handle_key(&key(Key::Down));
    assert_eq!(
        r,
        Response::Update {
            display: "❤️".into(),
            converted: true
        }
    );
    assert_eq!(e.candidate_page().unwrap().selected, Some(0));
    assert_eq!(phrases(&e), [("❤️".to_string(), true)]);
    e.handle_key(&key(Key::Tab));
    assert_eq!(e.candidate_page().unwrap().selected, Some(1));
    e.handle_key(&KeyEvent::new(Key::Tab, shift()));
    assert_eq!(e.candidate_page().unwrap().selected, Some(0));
    // Up from the top wraps to the last.
    e.handle_key(&key(Key::Up));
    let page = e.candidate_page().unwrap();
    assert_eq!(page.page, page.pages - 1);
    assert_eq!(page.selected, Some(page.items.len() - 1));
}

#[test]
fn a_closing_colon_confirms_a_complete_name() {
    let mut e = engine();
    type_str(&mut e, ":heart");
    assert_eq!(
        e.handle_key(&KeyEvent::ch(':')),
        Response::Commit {
            text: "❤️".into()
        }
    );
    assert!(!e.is_composing());
    // Upper case is the same name.
    type_str(&mut e, ":Heart");
    assert_eq!(
        e.handle_key(&KeyEvent::ch(':')),
        Response::Commit {
            text: "❤️".into()
        }
    );
}

#[test]
fn a_closing_colon_confirms_the_pick() {
    let mut e = engine();
    type_str(&mut e, ":hea");
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Down));
    let second = items(&e)[1].0.clone();
    assert_eq!(
        e.handle_key(&KeyEvent::ch(':')),
        Response::Commit { text: second }
    );
    assert!(!e.is_composing());
}

#[test]
fn names_with_digits_and_signs_are_typed_not_selected() {
    let mut e = engine();
    // 1-9 select candidates in a conversion; here they are name characters.
    type_str(&mut e, ":10");
    assert!(items(&e).iter().any(|(_, n)| n == ":100:"));
    assert_eq!(
        type_str(&mut e, "0:"),
        Response::Commit {
            text: "💯".into()
        }
    );
    type_str(&mut e, ":+1");
    assert_eq!(
        e.handle_key(&KeyEvent::ch(':')),
        Response::Commit {
            text: "👍".into()
        }
    );
    type_str(&mut e, ":-1");
    assert_eq!(
        e.handle_key(&KeyEvent::ch(':')),
        Response::Commit {
            text: "👎".into()
        }
    );
    // One-character names close too, although they list nothing.
    type_str(&mut e, ":x");
    assert!(e.candidate_page().is_none());
    assert_eq!(
        e.handle_key(&KeyEvent::ch(':')),
        Response::Commit { text: "❌".into() }
    );
}

#[test]
fn text_before_the_colon_stays_and_the_emoji_follows_it() {
    let mut e = engine();
    type_str(&mut e, "ab:hea");
    assert_eq!(
        phrases(&e),
        [("ab".to_string(), false), (":hea".to_string(), true)]
    );
    e.handle_key(&key(Key::Down));
    assert_eq!(e.display(), "ab❤️");
    assert_eq!(commit(&mut e), "ab❤️");
    type_str(&mut e, "ab:heart");
    assert_eq!(
        e.handle_key(&KeyEvent::ch(':')),
        Response::Commit {
            text: "ab❤️".into()
        }
    );
}

#[test]
fn the_text_before_the_colon_follows_the_display_mode() {
    let mut e = engine_with("display_default = \"kana\"\n");
    type_str(&mut e, "arigatou:hea");
    assert_eq!(
        phrases(&e),
        [
            ("ありがとう".to_string(), false),
            (":hea".to_string(), true)
        ]
    );
    assert_eq!(
        type_str(&mut e, "rt:"),
        Response::Commit {
            text: "ありがとう❤️".into()
        }
    );
}

#[test]
fn a_pick_then_a_name_character_goes_on_with_the_name() {
    let mut e = engine();
    type_str(&mut e, ":hea");
    e.handle_key(&key(Key::Down));
    let r = e.handle_key(&KeyEvent::ch('r'));
    assert_eq!(
        r,
        Response::Update {
            display: ":hear".into(),
            converted: true
        }
    );
    assert_eq!(e.candidate_page().unwrap().selected, None);
}

#[test]
fn a_pick_then_another_character_commits_it() {
    let mut e = engine();
    type_str(&mut e, ":hea");
    e.handle_key(&key(Key::Down));
    assert_eq!(
        e.handle_key(&KeyEvent::ch('.')),
        Response::CommitAndUpdate {
            text: "❤️".into(),
            display: ".".into()
        }
    );
    assert!(e.candidate_page().is_none());
    // Space commits the pick and a space.
    e.handle_key(&key(Key::Escape));
    type_str(&mut e, ":hea");
    e.handle_key(&key(Key::Down));
    assert_eq!(
        e.handle_key(&key(Key::Space)),
        Response::Commit {
            text: "❤️ ".into()
        }
    );
}

#[test]
fn escape_and_backspace_first_drop_the_pick() {
    let mut e = engine();
    type_str(&mut e, ":hea");
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Escape));
    assert_eq!(e.display(), ":hea");
    assert_eq!(e.candidate_page().unwrap().selected, None);
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Backspace));
    assert_eq!(e.display(), ":hea");
    // Without a pick they are the usual Backspace and Escape.
    e.handle_key(&key(Key::Backspace));
    assert_eq!(e.display(), ":he");
    assert_eq!(e.handle_key(&key(Key::Escape)), Response::Cancel);
}

#[test]
fn the_list_pages_like_a_conversion() {
    let mut e = engine();
    type_str(&mut e, ":sm");
    let page = e.candidate_page().unwrap();
    assert!(page.pages > 1, "{page:?}");
    assert_eq!(page.items.len(), 9);
    e.handle_key(&key(Key::PageDown));
    let p = e.candidate_page().unwrap();
    assert_eq!((p.page, p.selected), (1, Some(0)));
    e.handle_key(&key(Key::PageUp));
    assert_eq!(e.candidate_page().unwrap().page, 0);
}

#[test]
fn what_is_not_a_shortcode_is_untouched() {
    for typed in [":)", ":(", ":/", ":hea)", "10:30", "a::bc", "zzzzz:"] {
        let mut e = engine();
        let r = type_str(&mut e, typed);
        assert!(e.candidate_page().is_none(), "{typed}");
        assert!(
            matches!(
                r,
                Response::Update {
                    converted: false,
                    ..
                }
            ),
            "{typed}: {r:?}"
        );
        assert_eq!(e.display(), typed, "{typed}");
    }
    // A closing colon after a name that is none keeps the colon.
    let mut e = engine();
    type_str(&mut e, ":hea");
    let r = e.handle_key(&KeyEvent::ch(':'));
    assert!(matches!(
        r,
        Response::Update {
            converted: false,
            ..
        }
    ));
    assert_eq!(e.display(), ":hea:");
    // Without a list the keys are what they are without the colon.
    let mut e = engine();
    type_str(&mut e, "10:30");
    let mut plain = engine();
    type_str(&mut plain, "1030");
    for k in [key(Key::Down), key(Key::Tab), KeyEvent::ch('1')] {
        assert_eq!(e.test_key(&k), plain.test_key(&k), "{k:?}");
    }
}

#[test]
fn keys_agree_with_test_key_while_the_list_is_shown() {
    let mut e = engine();
    type_str(&mut e, ":hea");
    for k in [
        key(Key::Down),
        key(Key::Up),
        key(Key::Tab),
        key(Key::PageDown),
        key(Key::Enter),
        key(Key::Escape),
        key(Key::Backspace),
        KeyEvent::ch('1'),
        KeyEvent::ch(':'),
        ctrl('n'),
    ] {
        let eaten = e.test_key(&k);
        let mut probe = e.clone();
        assert_eq!(probe.handle_key(&k) != Response::NotHandled, eaten, "{k:?}");
    }
}

#[test]
fn shortcode_can_be_turned_off() {
    let mut e = engine_with("[emoji]\nshortcode = false\n");
    let r = type_str(&mut e, ":hea");
    assert!(matches!(
        r,
        Response::Update {
            converted: false,
            ..
        }
    ));
    assert!(e.candidate_page().is_none());
    type_str(&mut e, "rt:");
    assert_eq!(e.display(), ":heart:");
    // Kana emoji are separate.
    e.reset();
    assert!(candidates(&mut e, "ha-to").iter().any(|s| s == "❤️"));
}

#[test]
fn japanese_and_english_conversion_still_work_around_it() {
    let mut e = engine();
    // Ctrl+J on keys that end in a name converts them as before.
    type_str(&mut e, "neko:he");
    e.handle_key(&ctrl('j'));
    assert!(e.conversion().is_some());
    // Typing on commits the conversion; the new composition starts there.
    let r = e.handle_key(&KeyEvent::ch(':'));
    assert!(matches!(r, Response::CommitAndUpdate { .. }), "{r:?}");
    assert_eq!(e.display(), ":");
    let mut e = engine();
    type_str(&mut e, "hello:smile");
    e.handle_key(&ctrl('e'));
    assert_eq!(commit(&mut e), "hello:smile");
}
