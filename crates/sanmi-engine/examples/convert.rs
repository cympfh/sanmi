//! Try conversion from the command line.
//!
//! cargo run --release -p sanmi-engine --example convert -- -d sanmi.dict [-t romaji|gogyo] <keys>...

use sanmi_engine::convert::{candidates, InputGraph, Lattice};
use sanmi_engine::{Dictionary, KanaTable};

fn main() {
    let mut dict = None;
    let mut table = KanaTable::gogyo();
    let mut inputs = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-d" => dict = args.next(),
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
    for keys in inputs {
        let view = table.convert(&keys);
        let t = std::time::Instant::now();
        let c = candidates(dict.as_ref(), &view, Some(&table), 10);
        println!("{keys} [{view}] ({:?})", t.elapsed());
        for (i, s) in c.iter().enumerate() {
            println!("  {i}: {s}");
        }
        if let Some(d) = dict.as_ref() {
            let g = InputGraph::new(&view, Some(&table));
            let l = Lattice::new(d, &g);
            let p: Vec<String> = l
                .phrases(d, 0, g.len())
                .into_iter()
                .map(|p| p.text)
                .collect();
            println!("  phrases: {}", p.join(" | "));
        }
    }
}
