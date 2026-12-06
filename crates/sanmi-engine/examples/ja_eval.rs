//! Top-1 / top-5 accuracy of Japanese conversion on a test set, optionally
//! with the supplementary dictionary; `-x` also lists every sentence whose
//! top-1 the supplementary dictionary changes.
//!
//! ```text
//! cargo run --release -p sanmi-engine --example ja_eval -- target/dict/sanmi.dict tests/ja_eval.tsv [-x target/dict/sanmi-ja-extra.dict] [-v]
//! ```
//!
//! Each line of the test set: `hiragana<TAB>expected` (`#` starts a comment).

use std::time::Instant;

use sanmi_engine::convert::{convert_full, InputGraph};
use sanmi_engine::{Dictionary, ExtraDictionary, KanaPiece, KanaView};

fn top(d: &Dictionary, x: Option<&ExtraDictionary>, reading: &str, n: usize) -> Vec<String> {
    let view = KanaView {
        pieces: vec![KanaPiece::Kana(reading.to_string())],
    };
    let g = InputGraph::new(&view, None);
    convert_full(d, &g, n, None, x)
        .into_iter()
        .map(|c| c.text)
        .collect()
}

fn main() {
    let mut pos = Vec::new();
    let mut extra = None;
    let mut verbose = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-x" => extra = args.next(),
            "-v" => verbose = true,
            _ => pos.push(a),
        }
    }
    if pos.len() < 2 {
        eprintln!("usage: ja_eval <sanmi.dict> <eval.tsv> [-x sanmi-ja-extra.dict] [-v]");
        std::process::exit(2);
    }
    let dict = Dictionary::open(pos[0].as_ref()).expect("dictionary");
    let extra = extra.map(|p| ExtraDictionary::open(p.as_ref()).expect("extra dictionary"));
    if let Some(x) = &extra {
        let m = x.meta();
        println!(
            "extra: {} {} rev {} ({} readings, fits: {})",
            m.get("source").unwrap_or("?"),
            m.version(),
            m.rev(),
            x.readings(),
            x.fits(&dict)
        );
    }
    let text = std::fs::read_to_string(&pos[1]).expect("test set");
    let (mut n, mut top1, mut top5, mut changed) = (0, 0, 0, 0);
    let t = Instant::now();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let Some((reading, want)) = line.split_once('\t') else {
            continue;
        };
        n += 1;
        let cands = top(&dict, extra.as_ref(), reading, 5);
        let first = cands.first().map(String::as_str).unwrap_or("");
        if first == want {
            top1 += 1;
        } else if verbose {
            println!("MISS {reading}\t{want}\tgot {}", cands.join(" / "));
        }
        if cands.iter().any(|c| c == want) {
            top5 += 1;
        }
        if extra.is_some() {
            let base = top(&dict, None, reading, 1);
            let base = base.first().map(String::as_str).unwrap_or("");
            if base != first {
                changed += 1;
                println!("CHANGED {reading}\t{base} -> {first}");
            }
        }
    }
    println!(
        "top-1 {top1}/{n} ({:.1}%), top-5 {top5}/{n} ({:.1}%), changed by extra {changed}; {:.2} ms/sentence",
        100.0 * top1 as f64 / n.max(1) as f64,
        100.0 * top5 as f64 / n.max(1) as f64,
        t.elapsed().as_secs_f64() * 1e3 / n.max(1) as f64
    );
}
