//! Spelling-correction accuracy on `tests/en_eval.tsv` with the real
//! dictionary: `cargo run --release -p sanmi-engine --example en_eval
//! [target/dict/sanmi-en.dict]`. Also prints lookup time.

use std::time::Instant;

use sanmi_engine::en::candidates;
use sanmi_engine::EnDictionary;

fn main() {
    let dict_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/dict/sanmi-en.dict".into());
    let dict = EnDictionary::open(std::path::Path::new(&dict_path)).expect("dictionary");
    let tsv = std::fs::read_to_string("tests/en_eval.tsv").expect("tests/en_eval.tsv");
    let (mut n, mut top1, mut top3, mut top8) = (0, 0, 0, 0);
    let t = Instant::now();
    for line in tsv.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let (typed, want) = line.split_once('\t').unwrap();
        let c = candidates(Some(&dict), typed, 9);
        // c[0] is the typed spelling; corrections follow.
        let pos = c.iter().skip(1).position(|w| w == want);
        n += 1;
        if want == typed {
            // A correctly spelled word must come back alone.
            if c.len() == 1 {
                top1 += 1;
                top3 += 1;
                top8 += 1;
            } else {
                println!("noise: {typed} -> {:?}", &c[1..]);
            }
            continue;
        }
        match pos {
            Some(0) => {
                top1 += 1;
                top3 += 1;
                top8 += 1;
            }
            Some(p) if p < 3 => {
                top3 += 1;
                top8 += 1;
                println!("top3: {typed} -> {:?} (want {want})", &c[1..]);
            }
            Some(_) => {
                top8 += 1;
                println!("top8: {typed} -> {:?} (want {want})", &c[1..]);
            }
            None => println!("miss: {typed} -> {:?} (want {want})", &c[1..]),
        }
    }
    let el = t.elapsed();
    println!(
        "{n} cases: top1 {top1} ({:.1}%), top3 {top3} ({:.1}%), top8 {top8} ({:.1}%); {:.2} ms/lookup",
        top1 as f64 * 100.0 / n as f64,
        top3 as f64 * 100.0 / n as f64,
        top8 as f64 * 100.0 / n as f64,
        el.as_secs_f64() * 1000.0 / n as f64
    );
}
