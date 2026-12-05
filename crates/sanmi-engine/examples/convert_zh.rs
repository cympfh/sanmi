//! Try Chinese (pinyin / 简拼) conversion from the command line.
//!
//! cargo run --release -p sanmi-engine --example convert_zh -- -d sanmi-zh.dict <pinyin>...

use sanmi_engine::zh::{convert, ZhDictionary};

fn main() {
    let mut dict = None;
    let mut inputs = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-d" => dict = args.next(),
            _ => inputs.push(a),
        }
    }
    let dict = dict.map(|p| ZhDictionary::open(p.as_ref()).expect("open dictionary"));
    for keys in inputs {
        let t = std::time::Instant::now();
        let c = convert(dict.as_ref(), &keys, 10);
        println!("{keys} ({:?})", t.elapsed());
        for (i, s) in c.iter().enumerate() {
            println!("  {i}: {s}");
        }
    }
}
