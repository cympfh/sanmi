//! Engine-level tests of learning: choices come back first, persist, and
//! stay out of private fields and English.

use std::path::Path;
use std::sync::Arc;

use crate::config::Config;
use crate::engine::{Engine, Response};
use crate::keys::{Key, KeyEvent, Modifiers};
use crate::layout::Language;
use crate::learn::{history_path, Learner, SharedLearner};

fn ctrl(c: char) -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char(c), m)
}

fn key(k: Key) -> KeyEvent {
    KeyEvent::plain(k)
}

fn engine_with(toml: &str, learner: Option<SharedLearner>) -> Engine {
    let cfg = Config::from_toml_str(
        &format!("[layout.japanese]\ntable = \"builtin:romaji\"\n{toml}"),
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
    e.set_chinese_dictionary(Some(Arc::new(crate::zh::tests::fixture())));
    e.set_learner(learner);
    e
}

fn engine(learner: &SharedLearner) -> Engine {
    engine_with("", Some(learner.clone()))
}

fn type_str(e: &mut Engine, s: &str) {
    for c in s.chars() {
        e.handle_key(&KeyEvent::ch(c));
    }
}

fn texts(e: &Engine) -> Vec<String> {
    e.conversion()
        .unwrap()
        .segments
        .iter()
        .map(|s| s.current().to_string())
        .collect()
}

fn commit(e: &mut Engine) -> String {
    match e.handle_key(&key(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    }
}

fn learner() -> SharedLearner {
    Learner::in_memory().shared()
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sanmi-learning-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Types `reading`, Ctrl+J, moves to candidate `n`, commits.
fn pick_japanese(e: &mut Engine, reading: &str, n: usize) -> String {
    type_str(e, reading);
    e.handle_key(&ctrl('j'));
    for _ in 0..n {
        e.handle_key(&key(Key::Down));
    }
    commit(e)
}

#[test]
fn japanese_choice_is_first_next_time() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(
        &e.conversion().unwrap().candidates()[..3],
        ["漢字", "感じ", "幹事"]
    );
    e.reset();

    // The user picks 幹事 (third candidate).
    assert_eq!(pick_japanese(&mut e, "kanji", 2), "幹事");

    // Next time it leads, and the others follow in the old order.
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(
        &e.conversion().unwrap().candidates()[..3],
        ["幹事", "漢字", "感じ"]
    );
    assert_eq!(texts(&e), ["幹事"]);
    // The hint (first Ctrl+J candidate) agrees.
    e.reset();
    type_str(&mut e, "kanji");
    assert_eq!(e.hints(false).below.as_deref(), Some("幹事"));
}

#[test]
fn a_new_choice_wins_over_a_habit_at_once() {
    let l = learner();
    let mut e = engine(&l);
    // 漢字 (the default) accepted many times...
    for _ in 0..5 {
        type_str(&mut e, "kanji");
        e.handle_key(&ctrl('j'));
        commit(&mut e);
    }
    // ...then 幹事 picked once.
    assert_eq!(pick_japanese(&mut e, "kanji", 2), "幹事");
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["幹事"]);
}

#[test]
fn another_engine_sharing_the_learner_sees_it() {
    let l = learner();
    let mut a = engine(&l);
    let mut b = engine(&l);
    pick_japanese(&mut a, "kanji", 1);
    type_str(&mut b, "kanji");
    b.handle_key(&ctrl('j'));
    assert_eq!(texts(&b), ["感じ"]);
}

#[test]
fn most_recent_and_most_frequent_win() {
    let l = learner();
    let mut e = engine(&l);
    pick_japanese(&mut e, "kanji", 1); // 感じ
    pick_japanese(&mut e, "kanji", 2); // then 幹事 (list is now 感じ, 漢字, 幹事)
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["幹事"], "same count: most recent leads");
    e.reset();
    // 感じ twice more beats one 幹事.
    for _ in 0..2 {
        type_str(&mut e, "kanji");
        e.handle_key(&ctrl('j'));
        let i = e
            .conversion()
            .unwrap()
            .candidates()
            .iter()
            .position(|c| c == "感じ")
            .unwrap();
        for _ in 0..i {
            e.handle_key(&key(Key::Down));
        }
        commit(&mut e);
    }
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["感じ"]);
}

#[test]
fn each_phrase_is_learned_separately() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "kanjinihenkan");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["漢字に", "変換"]);
    // Pick 幹事 for the first phrase, leave the second as it is.
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Down));
    let first = texts(&e)[0].clone();
    assert_ne!(first, "漢字に");
    commit(&mut e);
    let l = l.lock().unwrap();
    assert!(l
        .history()
        .get(Language::Japanese, "かんじに", &first)
        .is_some());
    assert!(l
        .history()
        .get(Language::Japanese, "へんかん", "変換")
        .is_some());
}

#[test]
fn learned_phrase_acts_as_a_dictionary_entry() {
    let l = learner();
    // A phrase the dictionary does not have, as one unit: it also fixes the
    // segmentation (one phrase instead of 漢字に|変換).
    l.lock()
        .unwrap()
        .learn(Language::Japanese, "かんじにへんかん", "幹事に返還");
    let mut e = engine(&l);
    type_str(&mut e, "kanjinihenkan");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["幹事に返還"]);
    // Part of it is not affected.
    e.reset();
    type_str(&mut e, "henkan");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["変換"]);
}

#[test]
fn learned_word_shapes_the_sentence() {
    let l = learner();
    l.lock()
        .unwrap()
        .learn(Language::Japanese, "へんかん", "返還");
    let mut e = engine(&l);
    type_str(&mut e, "kanjinihenkan");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["漢字に", "返還"]);
}

#[test]
fn katakana_choice_is_learned() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('i'));
    assert_eq!(commit(&mut e), "カンジ");
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["カンジ"]);
}

#[test]
fn typing_on_and_space_commit_learn_too() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Down));
    // Typing the next word commits the candidate.
    assert!(matches!(
        e.handle_key(&KeyEvent::ch('k')),
        Response::CommitAndUpdate { .. }
    ));
    e.reset();
    // Shift+Space commits too.
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Down));
    e.handle_key(&KeyEvent::new(Key::Space, crate::keys::Modifiers::shift()));
    let l2 = l.lock().unwrap();
    assert!(l2
        .history()
        .get(Language::Japanese, "かんじ", "感じ")
        .is_some());
    assert!(l2
        .history()
        .get(Language::Japanese, "かんじ", "幹事")
        .is_some());
}

#[test]
fn defaults_taken_as_plain_text_and_english_are_not_learned() {
    let l = learner();
    let mut e = engine(&l);
    // Raw letters committed without conversion.
    type_str(&mut e, "kanji");
    commit(&mut e);
    // English conversion.
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('e'));
    commit(&mut e);
    // A particle left as the default plain text.
    type_str(&mut e, "ni");
    e.handle_key(&ctrl('j'));
    commit(&mut e);
    assert!(
        l.lock().unwrap().is_empty(),
        "{:?}",
        l.lock().unwrap().history()
    );
}

#[test]
fn escape_does_not_learn() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Escape));
    e.handle_key(&key(Key::Escape));
    assert!(l.lock().unwrap().is_empty());
}

#[test]
fn private_fields_are_not_learned() {
    let l = learner();
    let mut e = engine(&l);
    e.set_private(true);
    assert_eq!(pick_japanese(&mut e, "kanji", 1), "感じ");
    assert!(l.lock().unwrap().is_empty());
    e.set_private(false);
    pick_japanese(&mut e, "kanji", 1);
    assert!(!l.lock().unwrap().is_empty());
}

#[test]
fn learning_can_be_turned_off() {
    let l = learner();
    let mut off = engine_with("[learning]\nenabled = false\n", Some(l.clone()));
    pick_japanese(&mut off, "kanji", 1);
    assert!(l.lock().unwrap().is_empty());
    // Existing history is neither used nor lost while off.
    l.lock()
        .unwrap()
        .learn(Language::Japanese, "かんじ", "幹事");
    type_str(&mut off, "kanji");
    off.handle_key(&ctrl('j'));
    assert_eq!(texts(&off), ["漢字"]);
    off.reset();
    // Back on at runtime, through the config.
    off.set_config(Config::default());
    off.set_config(
        Config::from_toml_str(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n[learning]\nenabled = true\n",
            Path::new("."),
        )
        .unwrap(),
    );
    type_str(&mut off, "kanji");
    off.handle_key(&ctrl('j'));
    assert_eq!(texts(&off), ["幹事"]);
}

#[test]
fn without_a_learner_nothing_changes() {
    let mut e = engine_with("", None);
    assert_eq!(pick_japanese(&mut e, "kanji", 1), "感じ");
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["漢字"]);
}

#[test]
fn history_survives_a_restart() {
    let dir = temp_dir("restart");
    let path = history_path(&dir);
    {
        let l = Learner::open(&path).shared();
        let mut e = engine(&l);
        pick_japanese(&mut e, "kanji", 2);
        type_str(&mut e, "beijing");
        e.handle_key(&ctrl('k'));
        e.handle_key(&key(Key::Down));
        commit(&mut e);
        assert!(l.lock().unwrap().save());
    }
    let l = Learner::open(&path).shared();
    let mut e = engine(&l);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["幹事"]);
    e.reset();
    type_str(&mut e, "beijing");
    e.handle_key(&ctrl('k'));
    assert_ne!(texts(&e), ["北京"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn chinese_choice_is_first_next_time() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "beijing");
    e.handle_key(&ctrl('k'));
    assert_eq!(texts(&e), ["北京"]);
    let alt = e.conversion().unwrap().candidates()[1].clone();
    e.handle_key(&key(Key::Down));
    assert_eq!(texts(&e), [alt.as_str()]);
    commit(&mut e);

    type_str(&mut e, "beijing");
    e.handle_key(&ctrl('k'));
    assert_eq!(texts(&e), [alt.as_str()]);
    // The Ctrl+K hint agrees.
    e.reset();
    type_str(&mut e, "beijing");
    assert_eq!(e.hints(false).above.as_deref(), Some(alt.as_str()));
}

#[test]
fn chinese_learned_word_is_a_dictionary_entry() {
    let l = learner();
    // A word the dictionary lacks, typed with jianpin.
    l.lock().unwrap().learn(Language::Chinese, "wobj", "我北京");
    let mut e = engine(&l);
    type_str(&mut e, "wobj");
    e.handle_key(&ctrl('k'));
    assert_eq!(texts(&e), ["我北京"]);
    // The syllables can still be resized.
    e.reset();
    type_str(&mut e, "woaibeijing");
    e.handle_key(&ctrl('k'));
    assert_eq!(texts(&e), ["我", "爱", "北京"]);
}

#[test]
fn chinese_raw_letters_are_not_learned() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "qvq");
    e.handle_key(&ctrl('k'));
    commit(&mut e);
    assert!(l.lock().unwrap().is_empty());
}

#[test]
fn chinese_shift_resize_keeps_working_with_learned_words() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "woaibeijing");
    e.handle_key(&ctrl('k'));
    commit(&mut e);
    type_str(&mut e, "woaibeijing");
    e.handle_key(&ctrl('k'));
    e.handle_key(&key(Key::Right));
    let before = texts(&e);
    let mut shift = Modifiers::NONE;
    shift.shift = true;
    e.handle_key(&KeyEvent::new(Key::Right, shift));
    assert_ne!(texts(&e), before);
}

#[test]
fn ctrl_u_does_not_learn_a_kanji_candidate() {
    let l = learner();
    let mut e = engine(&l);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Down));
    e.handle_key(&key(Key::Down));
    assert_eq!(e.display(), "幹事");
    assert_eq!(
        e.handle_key(&ctrl('u')),
        Response::Update {
            display: "かんじ".into(),
            converted: true
        }
    );
    // Converting to hiragana does not itself learn the earlier kanji pick.
    assert!(l.lock().unwrap().is_empty());
    assert_eq!(commit(&mut e), "かんじ");

    // 幹事 was not learned.
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_ne!(texts(&e)[0], "幹事");

    // Raw romaji + Ctrl+U also learns nothing (and does not commit).
    e.reset();
    let before = l.lock().unwrap().len();
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('u'));
    assert!(e.is_composing());
    assert_eq!(l.lock().unwrap().len(), before);
}

// --- symbols and brackets -------------------------------------------------

/// Types `keys`, Ctrl+J, moves the first phrase to its candidate `n`
/// (Down), commits.
fn pick_first_phrase(e: &mut Engine, keys: &str, n: usize) -> String {
    type_str(e, keys);
    e.handle_key(&ctrl('j'));
    for _ in 0..n {
        e.handle_key(&key(Key::Down));
    }
    commit(e)
}

fn convert_ja(e: &mut Engine, keys: &str) -> Vec<String> {
    type_str(e, keys);
    e.handle_key(&ctrl('j'));
    texts(e)
}

fn convert_zh(e: &mut Engine, keys: &str) -> Vec<String> {
    type_str(e, keys);
    e.handle_key(&ctrl('k'));
    texts(e)
}

#[test]
fn default_order_before_anything_is_learned() {
    let l = learner();
    let mut e = engine(&l);
    assert_eq!(convert_ja(&mut e, "(kanji)"), ["（", "漢字", "）"]);
    e.reset();
    assert_eq!(convert_ja(&mut e, "[kanji]"), ["「", "漢字", "」"]);
}

#[test]
fn picked_halfwidth_paren_comes_first_next_time() {
    let l = learner();
    let mut e = engine(&l);
    // （ → ( (second candidate).
    assert_eq!(pick_first_phrase(&mut e, "(kanji)", 1), "(漢字)");
    // The closer follows the opener, with nothing learned for it.
    assert_eq!(convert_ja(&mut e, "(kanji)"), ["(", "漢字", ")"]);
    assert_eq!(
        &e.conversion().unwrap().segments[0].candidates[..2],
        ["(", "（"]
    );
    assert_eq!(
        &e.conversion().unwrap().segments[2].candidates[..2],
        [")", "）"]
    );
    // The hint agrees.
    e.reset();
    type_str(&mut e, "(kanji)");
    assert_eq!(e.hints(false).below.as_deref(), Some("(漢字)"));
    assert!(l
        .lock()
        .unwrap()
        .history()
        .get(Language::Japanese, "sym:)", ")")
        .is_none());
}

#[test]
fn picked_bracket_comes_first_and_the_closer_mirrors_it() {
    let l = learner();
    let mut e = engine(&l);
    // 「 → 『 (second candidate).
    assert_eq!(pick_first_phrase(&mut e, "[kanji]", 1), "『漢字』");
    assert_eq!(convert_ja(&mut e, "[kanji]"), ["『", "漢字", "』"]);
    assert_eq!(
        e.conversion().unwrap().segments[0].candidates[..3],
        ["『", "「", "【"]
    );
    e.reset();

    // Newest choice wins: now 【.
    assert_eq!(pick_first_phrase(&mut e, "[kanji]", 2), "【漢字】"); // 『 「 【
    assert_eq!(convert_ja(&mut e, "[kanji]"), ["【", "漢字", "】"]);
    e.reset();
    // And going back to 「 sticks too (now behind 【 and 『).
    assert_eq!(pick_first_phrase(&mut e, "[kanji]", 2), "「漢字」");
    assert_eq!(convert_ja(&mut e, "[kanji]"), ["「", "漢字", "」"]);
}

#[test]
fn the_choice_is_per_symbol_and_applies_anywhere_in_the_text() {
    let l = learner();
    let mut e = engine(&l);
    pick_first_phrase(&mut e, "!kanji", 1); // ！ → !
    e.reset();
    // `!` is half-width now; `?` and `(` are untouched.
    assert_eq!(convert_ja(&mut e, "kanji!"), ["漢字", "!"]);
    e.reset();
    assert_eq!(convert_ja(&mut e, "kanji?"), ["漢字", "？"]);
    e.reset();
    assert_eq!(convert_ja(&mut e, "(kanji)"), ["（", "漢字", "）"]);
}

#[test]
fn accepting_the_default_learns_nothing() {
    let l = learner();
    let mut e = engine(&l);
    assert_eq!(pick_first_phrase(&mut e, "(kanji)", 0), "（漢字）");
    assert_eq!(pick_first_phrase(&mut e, "kanji,", 0), "漢字、");
    let hist = l.lock().unwrap();
    for ((lang, reading, surface), _) in [
        ((Language::Japanese, "sym:(", "（"), ()),
        ((Language::Japanese, "sym:,", "、"), ()),
        ((Language::Japanese, "sym:)", "）"), ()),
    ] {
        assert!(
            hist.history().get(lang, reading, surface).is_none(),
            "{reading}"
        );
    }
}

#[test]
fn closing_brackets_are_not_learned_on_their_own() {
    let l = learner();
    let mut e = engine(&l);
    // Pick the second candidate of the closer only.
    type_str(&mut e, "(kanji)");
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Right));
    e.handle_key(&key(Key::Right));
    e.handle_key(&key(Key::Down));
    // The opener follows the picked closer (0.13.0).
    assert_eq!(commit(&mut e), "(漢字)");
    let h = l.lock().unwrap();
    assert!(h.history().get(Language::Japanese, "sym:)", ")").is_none());
    assert!(h.history().get(Language::Japanese, "sym:(", "（").is_none());
    // What is remembered is the opener's kind; the closer follows it.
    assert!(h.history().get(Language::Japanese, "sym:(", "(").is_some());
    drop(h);
    assert_eq!(convert_ja(&mut e, "(kanji)"), ["(", "漢字", ")"]);
}

#[test]
fn symbols_are_learned_per_language() {
    let l = learner();
    let mut e = engine(&l);
    // Japanese: [ → 『.
    pick_first_phrase(&mut e, "[kanji]", 1);
    e.reset();
    // Chinese `[` is still the raw key first (the 0.8.0 order).
    assert_eq!(convert_zh(&mut e, "[nihao]")[0], "[");
    e.reset();
    // Chinese: [ → 《 (second candidate), and the closer mirrors it.
    type_str(&mut e, "[nihao]");
    e.handle_key(&ctrl('k'));
    e.handle_key(&key(Key::Down));
    assert_eq!(commit(&mut e), "《你好》");
    assert_eq!(convert_zh(&mut e, "[nihao]"), ["《", "你好", "》"]);
    e.reset();
    // Japanese keeps its own choice.
    assert_eq!(convert_ja(&mut e, "[kanji]"), ["『", "漢字", "』"]);
}

#[test]
fn learned_symbols_follow_smart_space() {
    let l = learner();
    let mut e = engine(&l);
    pick_first_phrase(&mut e, "(kanji)", 1);
    e.set_last_mode(Language::Japanese);
    type_str(&mut e, "(kanji)");
    e.handle_key(&key(Key::Space));
    assert_eq!(texts(&e), ["(", "漢字", ")"]);
}

#[test]
fn quotes_close_after_the_opener_and_learn_the_opener() {
    let l = learner();
    let mut e = engine(&l);
    assert_eq!(pick_first_phrase(&mut e, "\"kanji\"", 0), "“漢字”");
    assert!(l
        .lock()
        .unwrap()
        .history()
        .get(Language::Japanese, "sym:\"", "“")
        .is_none());
    // Pick the half-width quote for the opener (the closer follows).
    type_str(&mut e, "\"kanji\"");
    e.handle_key(&ctrl('j'));
    let pos = e.conversion().unwrap().segments[0]
        .candidates
        .iter()
        .position(|c| c == "\"")
        .unwrap();
    for _ in 0..pos {
        e.handle_key(&key(Key::Down));
    }
    assert_eq!(commit(&mut e), "\"漢字\"");
    // Next time both are half-width from the start.
    assert_eq!(convert_ja(&mut e, "\"kanji\""), ["\"", "漢字", "\""]);
}

#[test]
fn symbol_choices_survive_a_restart() {
    let dir = temp_dir("symbols-restart");
    let path = history_path(&dir);
    {
        let l = Learner::open(&path).shared();
        let mut e = engine(&l);
        assert_eq!(pick_first_phrase(&mut e, "[kanji]", 1), "『漢字』");
        assert_eq!(pick_first_phrase(&mut e, "@kanji", 1), "@漢字");
        assert!(l.lock().unwrap().save());
    }
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("sym:["), "{text}");
    let l = Learner::open(&path).shared();
    let mut e = engine(&l);
    assert_eq!(convert_ja(&mut e, "[kanji]"), ["『", "漢字", "』"]);
    e.reset();
    assert_eq!(convert_ja(&mut e, "@kanji"), ["@", "漢字"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn symbols_are_not_learned_when_learning_is_off() {
    let l = learner();
    let mut e = engine_with("[learning]\nenabled = false\n", Some(l.clone()));
    assert_eq!(pick_first_phrase(&mut e, "[kanji]", 1), "『漢字』");
    assert_eq!(convert_ja(&mut e, "[kanji]"), ["「", "漢字", "」"]);
    assert!(l.lock().unwrap().is_empty());
}

fn ctrl_delete() -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Delete, m)
}

fn history_of(path: &Path) -> Learner {
    Learner::open(path)
}

#[test]
fn forgetting_a_candidate_drops_its_learning_and_keeps_the_word() {
    let dir = temp_dir("forget");
    let path = history_path(&dir);
    let l = Learner::open(&path).shared();
    let mut e = engine(&l);
    // The user picks 幹事 (third) and it is learned.
    assert_eq!(pick_japanese(&mut e, "kanji", 2), "幹事");
    l.lock().unwrap().flush();
    assert!(history_of(&path)
        .history()
        .get(Language::Japanese, "かんじ", "幹事")
        .is_some());

    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["幹事"]);
    // Forget it: the conversion goes back to the dictionary's order, the
    // file loses the entry, and the word is still a candidate.
    e.handle_key(&ctrl_delete());
    assert_eq!(texts(&e), ["漢字"]);
    assert!(e
        .conversion()
        .unwrap()
        .candidates()
        .contains(&"幹事".to_string()));
    assert!(history_of(&path)
        .history()
        .get(Language::Japanese, "かんじ", "幹事")
        .is_none());
    assert!(!l.lock().unwrap().has_unsaved());

    // Nothing learned any more for it: next time it is not first.
    e.reset();
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["漢字"]);
}

#[test]
fn forgetting_leaves_other_entries_phrase_boundaries_and_the_user_dictionary() {
    let dir = temp_dir("forget-others");
    let path = history_path(&dir);
    let l = Learner::open(&path).shared();
    {
        let mut g = l.lock().unwrap();
        g.learn(Language::Japanese, "かんじ", "幹事");
        g.learn(Language::Japanese, "かんじ", "感じ");
        g.learn(Language::Japanese, "かな", "仮名");
        g.learn(Language::Chinese, "kanji", "x");
        g.learn_segmentation("かんじ|かな");
    }
    let mut e = engine(&l);
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    let first = e.conversion().unwrap().candidates()[0].clone();
    let other = if first == "幹事" {
        "感じ"
    } else {
        "幹事"
    };
    assert!(first == "幹事" || first == "感じ", "{first}");
    e.handle_key(&ctrl_delete());
    let g = l.lock().unwrap();
    let h = g.history();
    assert!(h.get(Language::Japanese, "かんじ", &first).is_none());
    assert!(h.get(Language::Japanese, "かんじ", other).is_some());
    assert!(h.get(Language::Japanese, "かな", "仮名").is_some());
    assert!(h.get(Language::Chinese, "kanji", "x").is_some());
    assert!(h
        .get(Language::Japanese, "かんじ|かな", crate::learn::SEG_MARK)
        .is_some());
}

#[test]
fn forgetting_a_phrase_learned_as_a_whole() {
    let l = learner();
    // A whole-input entry the dictionary has no word for.
    l.lock()
        .unwrap()
        .learn(Language::Japanese, "かんじへんかん", "幹事変換");
    let mut e = engine(&l);
    type_str(&mut e, "kanjihenkan");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e).concat(), "幹事変換");
    e.handle_key(&ctrl_delete());
    assert_eq!(texts(&e).concat(), "漢字変換");
    assert!(l
        .lock()
        .unwrap()
        .history()
        .get(Language::Japanese, "かんじへんかん", "幹事変換")
        .is_none());
}

#[test]
fn forget_does_nothing_when_not_converting_or_nothing_was_learned() {
    let l = learner();
    l.lock()
        .unwrap()
        .learn(Language::Japanese, "かんじ", "幹事");
    let mut e = engine(&l);
    type_str(&mut e, "kanji");
    // Composing, not converting: the key is not for us.
    e.handle_key(&ctrl_delete());
    assert!(e.conversion().is_none());
    assert_eq!(l.lock().unwrap().history().len(), 1);
    // Converting a candidate nothing was learned for: no change.
    e.handle_key(&ctrl('j'));
    e.handle_key(&key(Key::Down));
    let before = texts(&e);
    e.handle_key(&ctrl_delete());
    assert_eq!(texts(&e), before);
    assert_eq!(l.lock().unwrap().history().len(), 1);
}

#[test]
fn the_forget_key_is_configurable() {
    let l = learner();
    l.lock()
        .unwrap()
        .learn(Language::Japanese, "かんじ", "幹事");
    let mut e = engine_with("[keys]\nforget_candidate = [\"Ctrl+X\"]\n", Some(l.clone()));
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl('j'));
    assert_eq!(texts(&e), ["幹事"]);
    e.handle_key(&ctrl_delete());
    assert_eq!(texts(&e), ["幹事"]);
    e.handle_key(&ctrl('x'));
    assert_eq!(texts(&e), ["漢字"]);
}

#[test]
fn a_forgotten_entry_does_not_come_back_from_another_process() {
    let dir = temp_dir("forget-merge");
    let path = history_path(&dir);
    let mut a = Learner::open(&path);
    a.learn(Language::Japanese, "かんじ", "幹事");
    assert!(a.save());
    let mut b = Learner::open(&path);
    assert!(b
        .history()
        .get(Language::Japanese, "かんじ", "幹事")
        .is_some());
    // a forgets it and the file is updated at once.
    assert!(a.forget(Language::Japanese, "かんじ", "幹事"));
    assert!(history_of(&path).is_empty());
    // b, still holding the old entry, saves something else: the entry
    // stays gone (only b's new events are merged in).
    b.learn(Language::Japanese, "かな", "仮名");
    assert!(b.save());
    let c = history_of(&path);
    assert!(c
        .history()
        .get(Language::Japanese, "かんじ", "幹事")
        .is_none());
    assert!(c
        .history()
        .get(Language::Japanese, "かな", "仮名")
        .is_some());
    // Forgetting what is not there is harmless.
    assert!(!a.forget(Language::Japanese, "かんじ", "幹事"));
}
