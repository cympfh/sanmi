//! Top-1 / top-5 accuracy of Chinese conversion on a test set.
//!
//! ```text
//! cargo run --release -p sanmi-engine --example zh_eval -- target/dict/sanmi-zh.dict tests/zh_eval.tsv [-v]
//! ```
//!
//! Each line of the test set: `pinyin<TAB>expected` (`#` starts a comment).

use std::time::Instant;

use sanmi_engine::zh::{convert, ZhDictionary};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: zh_eval <sanmi-zh.dict> <eval.tsv> [-v]");
        std::process::exit(2);
    }
    let verbose = args.iter().any(|a| a == "-v");
    let t = Instant::now();
    let dict = ZhDictionary::open(args[0].as_ref()).expect("dictionary");
    let load = t.elapsed();
    let text = std::fs::read_to_string(&args[1]).expect("test set");
    let (mut n, mut top1, mut top5) = (0, 0, 0);
    let t = Instant::now();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let Some((py, want)) = line.split_once('\t') else {
            continue;
        };
        let cands = convert(Some(&dict), py, 5);
        n += 1;
        let first = cands.first().map(String::as_str).unwrap_or("");
        if first == want {
            top1 += 1;
        } else if verbose {
            println!("MISS {py}\t{want}\tgot {}", cands.join(" / "));
        }
        if cands.iter().any(|c| c == want) {
            top5 += 1;
        }
    }
    let conv = t.elapsed();
    println!(
        "top-1 {top1}/{n} ({:.1}%), top-5 {top5}/{n} ({:.1}%); load {:.1} ms, convert {:.2} ms/sentence",
        100.0 * top1 as f64 / n.max(1) as f64,
        100.0 * top5 as f64 / n.max(1) as f64,
        load.as_secs_f64() * 1e3,
        conv.as_secs_f64() * 1e3 / n.max(1) as f64
    );
}
