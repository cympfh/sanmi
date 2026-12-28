//! Smart conversion (Space).
//!
//! The classifier tests use features measured with the real dictionaries
//! (romaji table; see `examples/smart_eval.rs` and `tests/smart_eval.tsv`,
//! which CI runs on Windows after building them). The engine tests check
//! the key handling with the small fixture dictionaries.

use std::path::Path;
use std::sync::Arc;

use crate::config::Config;
use crate::engine::{Engine, Response};
use crate::keys::{Key, KeyEvent, Modifiers};
use crate::layout::Language;
use crate::learn::Learner;
use crate::smart::{
    classify, full_syllables, scores, EnFeatures, Features, JaFeatures, ZhFeatures,
    DEFAULT_MODE_BIAS,
};

const JA: Language = Language::Japanese;
const ZH: Language = Language::Chinese;
const EN: Language = Language::English;
const ALL: [Language; 3] = [JA, ZH, EN];

fn ja(clean: bool, units: usize, words: usize, unknown: usize, cost: i32) -> Option<JaFeatures> {
    Some(JaFeatures {
        clean,
        units,
        words,
        unknown_units: unknown,
        cost: Some(cost),
    })
}

fn zh(
    letters: usize,
    syllables: Option<usize>,
    words: usize,
    cost: i64,
    vowels: usize,
) -> Option<ZhFeatures> {
    Some(ZhFeatures {
        letters,
        syllables,
        words,
        unknown_letters: 0,
        cost,
        vowels,
    })
}

fn en(letters: usize, freq: Option<u64>) -> EnFeatures {
    EnFeatures {
        letters,
        freq,
        ..EnFeatures::default()
    }
}

// Measured with sanmi 0.4.1's dictionaries.

/// にはお / 你好.
fn nihao() -> Features {
    Features {
        ja: ja(true, 3, 3, 0, 6318),
        zh: zh(5, Some(2), 1, 791, 3),
        en: en(5, None),
    }
}

/// こんにちは; not pinyin.
fn konnichiha() -> Features {
    Features {
        ja: ja(true, 5, 2, 0, 10572),
        zh: zh(10, None, 4, 4773, 4),
        en: en(10, None),
    }
}

/// ←おんっぐお (romaji `zh` is ←) / 中国.
fn zhongguo() -> Features {
    Features {
        ja: ja(true, 6, 4, 0, 24928),
        zh: zh(8, Some(2), 1, 714, 3),
        en: en(8, None),
    }
}

/// へっぉ / not pinyin / a common English word.
fn hello() -> Features {
    Features {
        ja: ja(true, 3, 2, 0, 10834),
        zh: zh(5, None, 2, 2852, 2),
        en: en(5, Some(32_960_381)),
    }
}

fn pick(f: &Features, mode: Language) -> Language {
    classify(f, mode, DEFAULT_MODE_BIAS)
}

#[test]
fn nihao_follows_the_mode() {
    assert_eq!(pick(&nihao(), ZH), ZH);
    assert_eq!(pick(&nihao(), JA), JA);
    // Without a bias the pinyin reading (one word) is the better one.
    assert_eq!(classify(&nihao(), JA, 0.0), ZH);
}

#[test]
fn clear_chinese_leaves_japanese_mode() {
    assert_eq!(pick(&zhongguo(), JA), ZH);
    // 谢谢: しえしえ as romaji is junk.
    let xiexie = Features {
        ja: ja(true, 4, 3, 0, 19439),
        zh: zh(6, Some(2), 1, 809, 4),
        en: en(6, None),
    };
    for mode in ALL {
        assert_eq!(pick(&xiexie, mode), ZH, "{mode:?}");
    }
}

#[test]
fn clear_japanese_leaves_chinese_mode() {
    assert_eq!(pick(&konnichiha(), ZH), JA);
    for mode in ALL {
        assert_eq!(pick(&konnichiha(), mode), JA, "{mode:?}");
    }
    // わたし: valid pinyin (wa ta shi), but three dear single syllables.
    let watashi = Features {
        ja: ja(true, 3, 1, 0, 3689),
        zh: zh(7, Some(3), 3, 2216, 3),
        en: en(7, None),
    };
    assert_eq!(pick(&watashi, ZH), JA);
}

#[test]
fn english_words_are_english_in_any_mode() {
    for mode in ALL {
        assert_eq!(pick(&hello(), mode), EN, "hello {mode:?}");
    }
    // `the` reads as てぇ, but it is the commonest English word.
    let the = Features {
        ja: ja(true, 2, 1, 0, 6784),
        zh: zh(3, None, 1, 1384, 1),
        en: en(3, Some(23_135_851_162)),
    };
    // `github`: not clean romaji, not pinyin, not in the word list.
    let github = Features {
        ja: ja(false, 4, 3, 0, 18834),
        zh: zh(6, None, 3, 9570, 2),
        en: en(6, None),
    };
    for mode in ALL {
        assert_eq!(pick(&the, mode), EN, "the {mode:?}");
        assert_eq!(pick(&github, mode), EN, "github {mode:?}");
    }
}

#[test]
fn capitals_mean_english() {
    let rust = Features {
        ja: ja(false, 4, 1, 1, 27402),
        zh: zh(4, None, 2, 2091, 1),
        en: EnFeatures {
            letters: 4,
            upper: true,
            freq: Some(3_629_881),
            registered: false,
        },
    };
    for mode in ALL {
        assert_eq!(pick(&rust, mode), EN, "{mode:?}");
    }
}

#[test]
fn keys_without_letters_are_typed_as_is() {
    let digits = Features {
        ja: ja(true, 3, 0, 3, 63471),
        zh: None,
        en: en(0, None),
    };
    for mode in ALL {
        assert_eq!(pick(&digits, mode), EN, "{mode:?}");
    }
}

#[test]
fn digit_prefixed_japanese_features_use_kana_units() {
    // After digits are dropped, `2ばい` is two kana units, fully covered.
    let f = Features {
        ja: ja(true, 2, 1, 0, 2400),
        zh: None,
        en: en(3, None),
    };
    assert_eq!(pick(&f, JA), JA);
}

#[test]
fn abbreviated_pinyin_needs_the_chinese_mode() {
    // `zg` (中国 as 简拼): Chinese only when Chinese was used last.
    let zg = Features {
        ja: ja(false, 2, 0, 2, 40000),
        zh: zh(2, None, 1, 900, 0),
        en: en(2, None),
    };
    assert_eq!(pick(&zg, ZH), ZH);
    assert_eq!(pick(&zg, JA), EN);
    assert_eq!(pick(&zg, EN), EN);
    // Letters with vowels that are not full pinyin are not 简拼.
    let s = scores(&Features {
        zh: zh(6, None, 3, 9570, 2),
        ..Features::default()
    });
    assert_eq!(s[1], None);
}

#[test]
fn a_registered_english_word_is_english() {
    let f = Features {
        ja: ja(true, 3, 1, 0, 3800),
        zh: None,
        en: EnFeatures {
            letters: 5,
            registered: true,
            ..EnFeatures::default()
        },
    };
    assert_eq!(pick(&f, EN), EN);
    assert_eq!(pick(&f, JA), JA);
}

#[test]
fn ties_go_to_the_mode() {
    let f = Features {
        ja: ja(true, 1, 1, 0, 1000),
        zh: zh(2, Some(1), 1, 400, 1),
        en: en(2, None),
    };
    let s = scores(&f);
    assert_eq!(s[0], s[1]);
    assert_eq!(classify(&f, JA, 0.0), JA);
    assert_eq!(classify(&f, ZH, 0.0), ZH);
}

#[test]
fn full_pinyin_syllables() {
    let syl = |s: &str| {
        [
            "ni", "hao", "zhong", "guo", "xi", "an", "xian", "a", "e", "wo", "men",
        ]
        .contains(&s)
    };
    assert_eq!(full_syllables("nihao", syl), Some(2));
    assert_eq!(full_syllables("zhongguo", syl), Some(2));
    assert_eq!(full_syllables("xian", syl), Some(1));
    assert_eq!(full_syllables("xi'an", syl), Some(2));
    assert_eq!(full_syllables("women", syl), Some(2));
    assert_eq!(full_syllables("zg", syl), None);
    assert_eq!(full_syllables("hello", syl), None);
    assert_eq!(full_syllables("", syl), None);
}

// ---- Engine ----

fn shift(k: Key) -> KeyEvent {
    KeyEvent::new(k, Modifiers::shift())
}

fn ctrl(c: char) -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char(c), m)
}

fn space() -> KeyEvent {
    KeyEvent::plain(Key::Space)
}

fn engine(extra: &str) -> Engine {
    let toml = format!("[layout.japanese]\ntable = \"builtin:romaji\"\n{extra}");
    let mut e = Engine::new(Config::from_toml_str(&toml, Path::new(".")).unwrap());
    e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
    e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
    let words = [("hello".to_string(), 32_960_381u64)];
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

/// What Ctrl+`key` shows for the current keys.
fn shown_by(e: &Engine, key: char) -> Response {
    let mut c = e.clone();
    c.handle_key(&ctrl(key))
}

#[test]
fn space_converts_as_the_language_the_keys_read_as() {
    // A huge bias: the mode decides whenever it reads the keys at all.
    let mut e = engine("[smart_convert]\nmode_bias = 100.0\n");
    typed(&mut e, "nihao");
    e.set_last_mode(Language::Chinese);
    let want = shown_by(&e, 'k');
    assert_eq!(e.handle_key(&space()), want);
    assert_eq!(e.language_used(), Some(Language::Chinese));
    e.reset();

    typed(&mut e, "nihao");
    e.set_last_mode(Language::Japanese);
    let want = shown_by(&e, 'j');
    assert_eq!(e.handle_key(&space()), want);
    assert_eq!(e.conversion_language(), Some(Language::Japanese));
    assert_eq!(e.last_mode(), Language::Japanese);
}

#[test]
fn space_starts_the_english_conversion() {
    let mut e = engine("");
    for mode in [Language::Japanese, Language::Chinese, Language::English] {
        e.set_last_mode(mode);
        typed(&mut e, "hello");
        // Like Ctrl+E: nothing is committed and no space is typed.
        let r = e.handle_key(&space());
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
        assert_eq!(e.display(), "hello", "{mode:?}");
        assert_eq!(e.conversion_language(), Some(Language::English));
        // The taskbar mode follows (A).
        assert_eq!(e.language_used(), Some(Language::English));
        assert_eq!(e.last_mode(), Language::English);
        assert!(e.is_composing());
        // Enter commits the word alone.
        assert_eq!(
            e.handle_key(&KeyEvent::plain(Key::Enter)),
            Response::Commit {
                text: "hello".into()
            },
            "{mode:?}"
        );
    }
    // Capitals and digits stay as typed.
    for keys in ["GitHub", "123"] {
        typed(&mut e, keys);
        let r = e.handle_key(&space());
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
        assert_eq!(e.display(), keys);
        assert_eq!(
            e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift())),
            Response::Commit {
                text: format!("{keys} ")
            }
        );
    }
    // The next key clears the one-shot "English was used".
    typed(&mut e, "a");
    assert_eq!(e.language_used(), None);
}

/// From there it behaves like any conversion: Escape returns to the typed
/// keys, and the candidates after the typed spelling are spelling
/// corrections. The difference: the space it owes (see
/// `the_space_after_english_waits_for_the_next_key`).
#[test]
fn the_english_conversion_of_space_is_ctrl_e() {
    let mut e = engine("");
    typed(&mut e, "hello");
    let mut ctrl_e = e.clone();
    ctrl_e.handle_key(&ctrl('e'));
    let want = e.handle_key(&space());
    assert_eq!(
        e.conversion().unwrap().candidates(),
        ctrl_e.conversion().unwrap().candidates()
    );
    assert_eq!(e.conversion().unwrap().text(), "hello");
    assert!(matches!(
        want,
        Response::Update {
            converted: true,
            ..
        }
    ));
    // Escape: back to the typed keys, still composing.
    e.handle_key(&KeyEvent::plain(Key::Escape));
    assert!(e.conversion().is_none());
    assert_eq!(e.display(), "hello");
    // Space again is the same conversion; Space in it is the next candidate
    // (when there is one), and nothing is ever committed by Space.
    for _ in 0..3 {
        let r = e.handle_key(&space());
        assert!(!matches!(r, Response::Commit { .. }), "{r:?}");
        assert!(e.is_composing());
    }
    // Typing on commits the conversion as shown, and the space Space owes.
    let first = e.conversion().unwrap().text();
    assert_eq!(
        e.handle_key(&KeyEvent::ch('x')),
        Response::CommitAndUpdate {
            text: first + " ",
            display: "x".into()
        }
    );
}

#[test]
fn space_while_converting_goes_to_the_next_candidate() {
    for (keys, conv) in [("kana", 'j'), ("ni", 'k')] {
        let mut e = engine("");
        typed(&mut e, keys);
        e.handle_key(&ctrl(conv));
        let cands = e.conversion().unwrap().candidates().to_vec();
        assert!(cands.len() >= 2, "{keys}: {cands:?}");
        assert_eq!(e.conversion().unwrap().text(), cands[0]);

        let mut down = e.clone();
        let want = down.handle_key(&KeyEvent::plain(Key::Down));
        assert_ne!(down.conversion().unwrap().text(), cands[0], "{keys}");
        assert_eq!(e.handle_key(&space()), want, "{keys}");
        assert_eq!(
            e.conversion().unwrap().text(),
            down.conversion().unwrap().text()
        );
        assert!(e.is_composing());
    }
}

#[test]
fn space_while_converting_wraps_around() {
    let mut e = engine("");
    typed(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    let cands = e.conversion().unwrap().candidates().to_vec();
    assert!(cands.len() >= 2, "{cands:?}");
    for want in cands.iter().skip(1).chain(cands.iter().take(1)) {
        e.handle_key(&space());
        assert_eq!(e.conversion().unwrap().text(), want.as_str());
        assert!(e.is_composing());
    }
}

#[test]
fn a_candidate_chosen_with_space_is_learned() {
    let learner = Learner::in_memory().shared();
    let mut e = engine("");
    e.set_learner(Some(learner.clone()));
    typed(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    let first = e.conversion().unwrap().text().to_string();
    e.handle_key(&space());
    let chosen = e.conversion().unwrap().text().to_string();
    assert_ne!(chosen, first);
    assert_eq!(
        e.handle_key(&KeyEvent::plain(Key::Enter)),
        Response::Commit {
            text: chosen.clone()
        }
    );

    let mut e = engine("");
    e.set_learner(Some(learner));
    typed(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    assert_eq!(e.conversion().unwrap().text(), chosen);
}

#[test]
fn space_with_nothing_typed_goes_to_the_application() {
    let mut e = engine("");
    assert!(!e.test_key(&space()));
    assert_eq!(e.handle_key(&space()), Response::NotHandled);
}

#[test]
fn shift_space_is_always_a_space() {
    let mut e = engine("[smart_convert]\nmode_bias = 100.0\n");
    e.set_last_mode(Language::Japanese);
    typed(&mut e, "kana");
    assert_eq!(
        e.handle_key(&shift(Key::Space)),
        Response::Commit {
            // Shift shows the smart conversion; what is shown is committed.
            text: "仮名 ".into()
        }
    );
    typed(&mut e, "kana");
    e.handle_key(&ctrl('j'));
    let shown = e.conversion().unwrap().text();
    assert_eq!(
        e.handle_key(&shift(Key::Space)),
        Response::Commit {
            text: format!("{shown} ")
        }
    );
}

#[test]
fn smart_convert_can_be_turned_off() {
    let mut e = engine("[keys]\nsmart_convert = []\n");
    typed(&mut e, "nihao");
    assert_eq!(
        e.handle_key(&space()),
        Response::Commit {
            text: "nihao ".into()
        }
    );
}

#[test]
fn space_in_a_registration_types_a_space_into_the_word() {
    let mut e = engine("");
    typed(&mut e, "kana");
    e.handle_key(&ctrl('r'));
    assert!(e.is_registering());
    typed(&mut e, "hello");
    e.handle_key(&KeyEvent::new(Key::Space, Modifiers::shift()));
    typed(&mut e, "hello");
    e.handle_key(&KeyEvent::plain(Key::Enter));
    // Nothing typed: Space is a space in the word.
    e.handle_key(&space());
    assert!(e.is_registering());
    assert!(e.display().contains("hello hello "), "{}", e.display());
}

#[test]
fn english_words_of_sanmi_dict_count_as_registered_english() {
    let mut e = engine("");
    typed(&mut e, "btw");
    assert!(!e.smart_features().en.registered);
    e.reset();

    let mut b = crate::jaextra::ExtraBuilder::new(1, crate::jaextra::Meta::new());
    b.add("btw", 0, 0, 5000, "by the way");
    b.add("nagato", 0, 0, 5000, "Nagato");
    e.set_sanmi_english_dictionary(Some(Arc::new(
        crate::jaextra::ExtraDictionary::from_bytes(b.build().unwrap()).unwrap(),
    )));
    // By the typed keys and by the word itself, like the user's own.
    typed(&mut e, "btw");
    assert!(e.smart_features().en.registered);
    e.reset();
    typed(&mut e, "nagato");
    assert!(e.smart_features().en.registered);
    e.reset();
    typed(&mut e, "negate");
    assert!(!e.smart_features().en.registered);
    // With `[dict] sanmi_dict = false` they are not used.
    let mut off = engine("[dict]\nsanmi_dict = false\n");
    off.set_sanmi_english_dictionary(e.sanmi_english_dictionary().cloned());
    typed(&mut off, "btw");
    assert!(!off.smart_features().en.registered);
}

/// The result of a key typed right after `hello` + Space.
fn after_space(keys: &str, ev: KeyEvent) -> (Engine, Response) {
    let mut e = engine("");
    typed(&mut e, keys);
    e.handle_key(&space());
    assert_eq!(e.conversion_language(), Some(Language::English), "{keys}");
    let r = e.handle_key(&ev);
    (e, r)
}

fn commit_and(text: &str, display: &str) -> Response {
    Response::CommitAndUpdate {
        text: text.into(),
        display: display.into(),
    }
}

#[test]
fn the_space_after_english_waits_for_the_next_key() {
    // A letter, a digit or an opening bracket starts the next word: the
    // word and ONE space are committed, the key is typed.
    for k in ['w', 'W', '1', '9', '(', '[', '{'] {
        let (e, r) = after_space("hello", KeyEvent::ch(k));
        assert_eq!(r, commit_and("hello ", &k.to_string()), "{k}");
        assert!(e.conversion().is_none());
        assert!(e.is_composing());
    }
    // Closing symbols, punctuation and quotes follow the word directly.
    for k in [
        '.', ',', '!', '?', ';', ':', ')', ']', '}', '\'', '"', '-', '/',
    ] {
        let (_, r) = after_space("hello", KeyEvent::ch(k));
        assert_eq!(r, commit_and("hello", &k.to_string()), "{k}");
    }
    // Enter commits the word alone (no newline, no space).
    let (e, r) = after_space("hello", KeyEvent::plain(Key::Enter));
    assert_eq!(
        r,
        Response::Commit {
            text: "hello".into()
        }
    );
    assert!(!e.is_composing());
    // Shift+Space commits it and exactly one space.
    let (_, r) = after_space("hello", KeyEvent::new(Key::Space, Modifiers::shift()));
    assert_eq!(
        r,
        Response::Commit {
            text: "hello ".into()
        }
    );
    // Escape: back to the typed keys; Space again is the same conversion.
    let (mut e, r) = after_space("hello", KeyEvent::plain(Key::Escape));
    assert!(matches!(r, Response::Update { .. }), "{r:?}");
    assert!(e.conversion().is_none());
    assert_eq!(e.display(), "hello");
    e.handle_key(&space());
    assert_eq!(e.handle_key(&KeyEvent::ch('.')), commit_and("hello", "."));
}

#[test]
fn the_number_keys_end_the_word_instead_of_picking_a_candidate() {
    let (e, r) = after_space("teh", KeyEvent::ch('2'));
    assert_eq!(r, commit_and("teh ", "2"));
    assert!(e.conversion().is_none());
}

#[test]
fn space_goes_through_the_candidates_without_a_space() {
    let mut e = engine("");
    typed(&mut e, "teh");
    e.handle_key(&space());
    let first = e.display();
    for _ in 0..3 {
        e.handle_key(&space());
        assert!(e.conversion().is_some());
    }
    // Whatever candidate is shown is committed, plus the owed space.
    let shown = e.display();
    assert_eq!(
        e.handle_key(&KeyEvent::ch('x')),
        commit_and(&format!("{shown} "), "x")
    );
    assert_eq!(first, "teh");
}

#[test]
fn a_ctrl_e_conversion_owes_no_space() {
    let mut e = engine("");
    typed(&mut e, "hello");
    e.handle_key(&ctrl('e'));
    assert_eq!(e.handle_key(&KeyEvent::ch('w')), commit_and("hello", "w"));
    // Esc, then Ctrl+E is still Ctrl+E (not Space-started).
    e.reset();
    typed(&mut e, "hello");
    e.handle_key(&space());
    e.handle_key(&KeyEvent::plain(Key::Escape));
    e.handle_key(&ctrl('e'));
    assert_eq!(e.handle_key(&KeyEvent::ch('w')), commit_and("hello", "w"));
}

#[test]
fn english_then_japanese_or_chinese_gets_a_space() {
    for (mode, keys) in [(Language::Japanese, "kana"), (Language::Chinese, "nihao")] {
        let mut e = engine("");
        e.set_last_mode(mode);
        typed(&mut e, "hello");
        e.handle_key(&space());
        // The first key of the next word is a letter: space, new composition.
        let r = e.handle_key(&KeyEvent::ch(keys.chars().next().unwrap()));
        assert_eq!(r, commit_and("hello ", &keys[..1]), "{keys}");
        typed(&mut e, &keys[1..]);
        assert_eq!(e.display(), keys);
        let r = e.handle_key(&space());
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
        assert!(matches!(
            e.conversion_language(),
            Some(Language::Japanese | Language::Chinese)
        ));
    }
}

#[test]
fn the_layout_remap_decides_what_a_key_types() {
    // `q` types `;` in the English layout: no space before it.
    let mut e = engine("[layout.english.remap]\nq = \";\"\n");
    typed(&mut e, "hello");
    e.handle_key(&space());
    assert_eq!(e.handle_key(&KeyEvent::ch('q')), commit_and("hello", ";"));
    // `;` types `a`: a letter, so a space.
    let mut e = engine("[layout.english.remap]\n\";\" = \"a\"\n");
    typed(&mut e, "hello");
    e.handle_key(&space());
    assert_eq!(e.handle_key(&KeyEvent::ch(';')), commit_and("hello ", "a"));
}

#[test]
fn inside_a_registration_the_space_goes_into_the_word_when_the_next_word_starts() {
    let mut e = engine("");
    typed(&mut e, "kana");
    e.handle_key(&ctrl('r'));
    assert!(e.is_registering());
    typed(&mut e, "hello");
    e.handle_key(&space());
    typed(&mut e, "world");
    e.handle_key(&space());
    e.handle_key(&KeyEvent::plain(Key::Enter));
    assert!(e.display().contains("hello world"), "{}", e.display());
    // Enter with nothing typed registers `hello world` (no trailing space).
    let r = e.handle_key(&KeyEvent::plain(Key::Enter));
    assert_eq!(
        r,
        Response::Commit {
            text: "hello world".into()
        }
    );
}

#[test]
fn smart_features_use_best_stats_units_without_digits() {
    let mut e = engine("");
    typed(&mut e, "3gatsu");
    let ja = e.smart_features().ja.expect("japanese features");
    assert!(ja.clean, "{ja:?}");
    // `3` is dropped; `がつ` is two kana units.
    assert_eq!(ja.units, 2, "{ja:?}");
    assert_eq!(ja.unknown_units, 0, "{ja:?}");

    e.reset();
    typed(&mut e, "gatsu");
    let plain = e.smart_features().ja.expect("japanese features");
    assert_eq!(plain.units, 2, "{plain:?}");
    assert_eq!(ja.units, plain.units);
}

#[test]
fn digit_prefixed_japanese_is_japanese_in_japanese_mode() {
    let mut e = engine("");
    e.set_last_mode(Language::Japanese);
    for keys in ["2bai", "100en", "3gatsu", "2026nen", "5fun", "2kai"] {
        e.reset();
        e.set_last_mode(Language::Japanese);
        typed(&mut e, keys);
        let ja = e.smart_features().ja.expect(keys);
        assert!(ja.clean, "{keys} {ja:?}");
        assert!(ja.units > 0, "{keys} {ja:?}");
        assert_eq!(e.smart_language(), Language::Japanese, "{keys} {ja:?}");
    }
}

#[test]
fn digit_mixed_english_and_plain_numbers_stay_english() {
    let mut e = engine("");
    for keys in ["mp4", "v2", "3d", "utf8", "h264", "123", "3.14"] {
        e.reset();
        e.set_last_mode(Language::Japanese);
        typed(&mut e, keys);
        let f = e.smart_features();
        if keys.chars().any(|c| c.is_ascii_alphabetic()) {
            let ja = f.ja.expect(keys);
            assert!(!ja.clean, "{keys} {ja:?}");
        } else {
            assert_eq!(f.en.letters, 0, "{keys}");
        }
        assert_eq!(e.smart_language(), Language::English, "{keys} {f:?}");
    }
}
