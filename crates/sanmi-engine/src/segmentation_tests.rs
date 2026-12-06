//! Engine-level tests of segmentation learning: what the user does with
//! Shift+←/→ during a Japanese conversion comes back next time.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::config::Config;
use crate::engine::{Engine, Response};
use crate::keys::{Key, KeyEvent, Modifiers};
use crate::layout::Language;
use crate::learn::{history_path, Learner, SharedLearner, SEG_MARK};

fn ctrl_j() -> KeyEvent {
    let mut m = Modifiers::NONE;
    m.ctrl = true;
    KeyEvent::new(Key::Char('j'), m)
}

fn shift_left() -> KeyEvent {
    KeyEvent::new(Key::Left, Modifiers::shift())
}

fn shift_right() -> KeyEvent {
    KeyEvent::new(Key::Right, Modifiers::shift())
}

/// A clock that moves one second per call, so "newest" is well defined.
fn tick() -> u64 {
    static T: AtomicU64 = AtomicU64::new(1_800_000_000);
    T.fetch_add(1, Ordering::SeqCst)
}

fn learner() -> SharedLearner {
    Learner::in_memory().with_clock(tick).shared()
}

fn engine(l: &SharedLearner) -> Engine {
    let cfg = Config::from_toml_str(
        "[layout.japanese]\ntable = \"builtin:romaji\"\n",
        Path::new("."),
    )
    .unwrap();
    let mut e = Engine::new(cfg);
    e.set_dictionary(Some(Arc::new(crate::convert::tests::fixture())));
    e.set_learner(Some(l.clone()));
    e
}

fn type_str(e: &mut Engine, s: &str) {
    for c in s.chars() {
        e.handle_key(&KeyEvent::ch(c));
    }
}

fn commit(e: &mut Engine) -> String {
    match e.handle_key(&KeyEvent::plain(Key::Enter)) {
        Response::Commit { text } => text,
        r => panic!("{r:?}"),
    }
}

/// The phrases of the conversion of `keys`, as (reading span, text).
fn convert(e: &mut Engine, keys: &str) -> Vec<(usize, usize, String)> {
    e.reset();
    type_str(e, keys);
    e.handle_key(&ctrl_j());
    spans(e)
}

fn spans(e: &Engine) -> Vec<(usize, usize, String)> {
    e.conversion()
        .unwrap()
        .segments
        .iter()
        .map(|s| (s.start, s.end, s.current().to_string()))
        .collect()
}

fn words(v: &[(usize, usize, String)]) -> Vec<&str> {
    v.iter().map(|s| s.2.as_str()).collect()
}

fn patterns(l: &SharedLearner) -> Vec<String> {
    let mut v: Vec<String> = l
        .lock()
        .unwrap()
        .history()
        .iter()
        .filter(|(_, _, s, _)| *s == SEG_MARK)
        .map(|(_, r, _, _)| r.to_string())
        .collect();
    v.sort();
    v
}

#[test]
fn a_split_the_user_made_comes_back() {
    let l = learner();
    let mut e = engine(&l);
    let keys = "kanjinihenkansuru";
    // By default the particle sticks to the noun.
    assert_eq!(words(&convert(&mut e, keys)), ["漢字に", "変換", "する"]);

    // Shrink the first phrase to かんじ and commit.
    e.handle_key(&shift_left());
    assert_eq!(words(&spans(&e)), ["漢字", "に", "変換", "する"]);
    assert_eq!(commit(&mut e), "漢字に変換する");

    // The pattern says: cut between かんじ and に.
    assert_eq!(patterns(&l), ["かんじ", "かんじ|に"]);
    // Next time the same reading is split the same way, without Shift.
    assert_eq!(
        words(&convert(&mut e, keys)),
        ["漢字", "に", "変換", "する"]
    );
    // And so is a longer input that contains it.
    assert_eq!(
        words(&convert(&mut e, "kanjinihenkansurukanji")),
        ["漢字", "に", "変換", "する", "漢字"]
    );
    // Other readings are left alone.
    assert_eq!(words(&convert(&mut e, "kotonisuru")), ["事に", "する"]);
}

#[test]
fn a_join_the_user_made_comes_back() {
    let l = learner();
    let mut e = engine(&l);
    let keys = "kanjihenkansuru";
    assert_eq!(words(&convert(&mut e, keys)), ["漢字", "変換", "する"]);

    // Grow the first phrase over 変換 (4 more kana) and commit.
    for _ in 0..4 {
        e.handle_key(&shift_right());
    }
    let joined = spans(&e);
    assert_eq!((joined[0].0, joined[0].1), (0, 7));
    assert_eq!(words(&joined)[1], "する");
    commit(&mut e);
    assert!(patterns(&l).contains(&"かんじへんかん|する".to_string()));
    assert!(patterns(&l).contains(&"かんじへんかん".to_string()));

    let again = convert(&mut e, keys);
    assert_eq!((again[0].0, again[0].1), (0, 7));
    assert_eq!(again.len(), 2);
    // Inside a longer input, the joined part is still one phrase.
    let longer = convert(&mut e, "kanjihenkankanjihenkansuru");
    assert_eq!((longer[0].0, longer[0].1), (0, 7));
}

#[test]
fn changing_your_mind_wins() {
    let l = learner();
    let mut e = engine(&l);
    let keys = "kanjinihenkansuru";
    convert(&mut e, keys);
    e.handle_key(&shift_left());
    commit(&mut e);
    assert_eq!(
        words(&convert(&mut e, keys)),
        ["漢字", "に", "変換", "する"]
    );
    // Join them again: かんじ + に.
    e.handle_key(&shift_right());
    assert_eq!(words(&spans(&e))[0], "漢字に");
    commit(&mut e);
    // The newer decision is the one that applies.
    assert_eq!(words(&convert(&mut e, keys)), ["漢字に", "変換", "する"]);
}

#[test]
fn accepting_the_default_teaches_no_boundary() {
    let l = learner();
    let mut e = engine(&l);
    convert(&mut e, "kanjinihenkansuru");
    commit(&mut e);
    assert_eq!(patterns(&l), Vec::<String>::new());
    // Moving between phrases is not sizing them either.
    convert(&mut e, "kanjinihenkansuru");
    e.handle_key(&KeyEvent::plain(Key::Right));
    commit(&mut e);
    assert_eq!(patterns(&l), Vec::<String>::new());
}

#[test]
fn segmentation_patterns_are_not_words() {
    let l = learner();
    let mut e = engine(&l);
    convert(&mut e, "kanjinihenkansuru");
    e.handle_key(&shift_left());
    commit(&mut e);
    let snap = l.lock().unwrap().snapshot();
    // No learned surface for a pattern, and nothing like "|" offered.
    assert!(snap.japanese.get("かんじ|に").is_empty());
    e.reset();
    type_str(&mut e, "kanji");
    e.handle_key(&ctrl_j());
    let c = e.conversion().unwrap().candidates().to_vec();
    assert!(!c.iter().any(|s| s.contains('|')), "{c:?}");
}

#[test]
fn nothing_is_learned_when_learning_is_off_or_private() {
    for private in [true, false] {
        let l = learner();
        let mut e = engine(&l);
        if private {
            e.set_private(true);
        } else {
            e.set_learner(None);
        }
        convert(&mut e, "kanjinihenkansuru");
        e.handle_key(&shift_left());
        commit(&mut e);
        assert_eq!(patterns(&l), Vec::<String>::new());
    }
}

#[test]
fn learned_segmentation_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("sanmi-seg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = history_path(&dir);
    let keys = "kanjinihenkansuru";
    {
        let l = Learner::open(&path).with_clock(tick).shared();
        let mut e = engine(&l);
        convert(&mut e, keys);
        e.handle_key(&shift_left());
        commit(&mut e);
        l.lock().unwrap().flush();
    }
    // The file holds the pattern like any other entry.
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.lines().any(|l| l.starts_with("j\tかんじ|に\t|\t")),
        "{text}"
    );
    // A new process (a new learner on the same file) applies it.
    let l = Learner::open(&path).with_clock(tick).shared();
    let mut e = engine(&l);
    assert_eq!(
        words(&convert(&mut e, keys)),
        ["漢字", "に", "変換", "する"]
    );
    assert_eq!(
        l.lock()
            .unwrap()
            .history()
            .get(Language::Japanese, "かんじ|に", SEG_MARK)
            .map(|s| s.count),
        Some(1)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn another_engine_sharing_the_learner_sees_it() {
    let l = learner();
    let mut a = engine(&l);
    let mut b = engine(&l);
    convert(&mut a, "kanjinihenkansuru");
    a.handle_key(&shift_left());
    commit(&mut a);
    assert_eq!(
        words(&convert(&mut b, "kanjinihenkansuru")),
        ["漢字", "に", "変換", "する"]
    );
}
