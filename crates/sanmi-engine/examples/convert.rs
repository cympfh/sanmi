//! Try conversion from the command line.
//!
//! cargo run --release -p sanmi-engine --example convert -- -d sanmi.dict [-x sanmi-ja-extra.dict] [-t romaji|gogyo] <keys>...

use sanmi_engine::convert::{candidates_full, InputGraph, Lattice};
use sanmi_engine::{Dictionary, ExtraDictionary, KanaTable};

fn main() {
    let mut dict = None;
    let mut extra = None;
    let mut table = KanaTable::gogyo();
    let mut inputs = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-d" => dict = args.next(),
            "-x" => extra = args.next(),
            "-t" => {
                table = match args.next().as_deref() {
                    Some("romaji") => KanaTable::romaji(),
                    _ => KanaTable::gogyo(),
                }
            }
            _ => inputs.push(a),
        }
    }
    let dict = dict.map(|p| Dictionary::open(p.as_ref()).expect("open dictionary"));
    let extra = extra.map(|p| ExtraDictionary::open(p.as_ref()).expect("open extra dictionary"));
    for keys in inputs {
        let view = table.convert(&keys);
        let t = std::time::Instant::now();
        let c = candidates_full(dict.as_ref(), &view, Some(&table), 10, None, extra.as_ref());
        println!("{keys} [{view}] ({:?})", t.elapsed());
        for (i, s) in c.iter().enumerate() {
            println!("  {i}: {s}");
        }
        if let Some(d) = dict.as_ref() {
            let g = InputGraph::new(&view, Some(&table));
            let l = Lattice::new_full(d, &g, None, extra.as_ref());
            let p: Vec<String> = l
                .phrases(d, 0, g.len())
                .into_iter()
                .map(|p| p.text)
                .collect();
            println!("  phrases: {}", p.join(" | "));
        }
    }
}
