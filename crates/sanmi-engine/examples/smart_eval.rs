//! Checks which language smart conversion (Space) picks, with the real
//! dictionaries.
//!
//! ```text
//! cargo run --release -p sanmi-engine --example smart_eval -- target/dict tests/smart_eval.tsv [-v]
//! ```
//!
//! The first argument is the folder with `sanmi.dict`, `sanmi-zh.dict`,
//! `sanmi-en.dict` (and `sanmi-ja-extra.dict` if present). Each line of
//! the test set: `table<TAB>keys<TAB>mode<TAB>expected`, where `table` is
//! `romaji` or `gogyo`, `mode` (the language used last) and `expected`
//! are `ja`, `zh` or `en`, and `mode` may be `*` (every mode). `#` starts
//! a comment. Exits with 1 if any line fails.

use std::path::Path;
use std::sync::Arc;

use sanmi_engine::smart::scores;
use sanmi_engine::{
    Config, Dictionary, EnDictionary, Engine, ExtraDictionary, KeyEvent, Language, ZhDictionary,
};

fn lang(s: &str) -> Option<Language> {
    match s {
        "ja" => Some(Language::Japanese),
        "zh" => Some(Language::Chinese),
        "en" => Some(Language::English),
        _ => None,
    }
}

fn name(l: Language) -> &'static str {
    match l {
        Language::Japanese => "ja",
        Language::Chinese => "zh",
        Language::English => "en",
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "-v");
    let pos: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    if pos.len() < 2 {
        eprintln!("usage: smart_eval <dict folder> <eval.tsv> [-v]");
        std::process::exit(2);
    }
    let dir = Path::new(pos[0]);
    let dict = Arc::new(Dictionary::open(&dir.join("sanmi.dict")).expect("sanmi.dict"));
    let zh = Arc::new(ZhDictionary::open(&dir.join("sanmi-zh.dict")).expect("sanmi-zh.dict"));
    let en = Arc::new(EnDictionary::open(&dir.join("sanmi-en.dict")).expect("sanmi-en.dict"));
    let extra = ExtraDictionary::open(&dir.join("sanmi-ja-extra.dict"))
        .ok()
        .map(Arc::new);
    let engine = |table: &str| {
        let toml = format!("[layout.japanese]\ntable = \"builtin:{table}\"\n");
        let mut e = Engine::new(Config::from_toml_str(&toml, Path::new(".")).expect("config"));
        e.set_dictionary(Some(dict.clone()));
        e.set_chinese_dictionary(Some(zh.clone()));
        e.set_english_dictionary(Some(en.clone()));
        e.set_japanese_extra_dictionary(extra.clone());
        e
    };
    let mut engines = [("romaji", engine("romaji")), ("gogyo", engine("gogyo"))];
    let text = std::fs::read_to_string(pos[1]).expect("test set");
    let (mut n, mut failed) = (0, 0);
    for line in text.lines() {
        let line = line.split(" #").next().unwrap_or("");
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        let [table, keys, mode, want] = cols[..] else {
            eprintln!("bad line: {line}");
            std::process::exit(2);
        };
        let want = lang(want).expect("expected language");
        let modes: Vec<Language> = match mode {
            "*" => vec![Language::Japanese, Language::Chinese, Language::English],
            m => vec![lang(m).expect("mode")],
        };
        let e = &mut engines
            .iter_mut()
            .find(|(t, _)| *t == table)
            .expect("table: romaji or gogyo")
            .1;
        e.reset();
        for c in keys.chars() {
            e.handle_key(&KeyEvent::ch(c));
        }
        let f = e.smart_features();
        for m in modes {
            e.set_last_mode(m);
            let got = e.smart_language();
            n += 1;
            let ok = got == want;
            if !ok {
                failed += 1;
            }
            if verbose || !ok {
                let s = scores(&f);
                println!(
                    "{} {table} {keys:<14} mode={} want={} got={}  ja={:?} zh={:?} en={:?}",
                    if ok { "ok  " } else { "FAIL" },
                    name(m),
                    name(want),
                    name(got),
                    s[0],
                    s[1],
                    s[2]
                );
                if verbose {
                    println!("       {f:?}");
                }
            }
        }
        e.reset();
    }
    println!("smart_eval: {} / {n} as expected", n - failed);
    if failed > 0 {
        std::process::exit(1);
    }
}
