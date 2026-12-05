//! Builds `sanmi.dict` from the Mozc OSS dictionary sources
//! (`src/data/dictionary_oss`: dictionary00-09.txt, connection_single_column.txt, id.def).
//!
//! Usage: sanmi-dictgen -i <mozc dictionary_oss dir> -o <sanmi.dict>

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::ExitCode;

use sanmi_engine::dict::Builder;

fn usage() -> ExitCode {
    eprintln!("usage: sanmi-dictgen -i <mozc dictionary_oss dir> -o <output sanmi.dict>");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-i" | "--input" => input = args.next().map(PathBuf::from),
            "-o" | "--output" => output = args.next().map(PathBuf::from),
            "-h" | "--help" => return usage(),
            _ => return usage(),
        }
    }
    let (Some(input), Some(output)) = (input, output) else {
        return usage();
    };
    match run(&input, &output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("sanmi-dictgen: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(dir: &std::path::Path, output: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    // Connection matrix: first line n, then n*n costs.
    let f = BufReader::new(std::fs::File::open(
        dir.join("connection_single_column.txt"),
    )?);
    let mut lines = f.lines();
    let n: usize = lines
        .next()
        .ok_or("empty connection file")??
        .trim()
        .parse()?;
    let mut matrix = Vec::with_capacity(n * n);
    for line in lines {
        let line = line?;
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let c: i32 = t.parse()?;
        matrix.push(c.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
    }
    if matrix.len() != n * n {
        return Err(format!(
            "connection matrix has {} values, expected {}",
            matrix.len(),
            n * n
        )
        .into());
    }

    // POS id for unknown words: the first "名詞,一般" id.
    let mut unknown_id = 0u16;
    for line in std::fs::read_to_string(dir.join("id.def"))?.lines() {
        if let Some((id, pos)) = line.split_once(' ') {
            if pos.starts_with("名詞,一般,*,*,*,*,*") {
                unknown_id = id.parse()?;
                break;
            }
        }
    }

    let mut b = Builder::new(n, matrix, unknown_id);
    for k in 0..10 {
        let path = dir.join(format!("dictionary{k:02}.txt"));
        let f = BufReader::new(std::fs::File::open(&path)?);
        for line in f.lines() {
            let line = line?;
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 5 {
                continue;
            }
            let (Ok(lid), Ok(rid), Ok(cost)) = (
                cols[1].parse::<u16>(),
                cols[2].parse::<u16>(),
                cols[3].parse::<i32>(),
            ) else {
                continue;
            };
            let cost = cost.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            b.add(cols[0], lid, rid, cost, cols[4]);
        }
    }
    let entries = b.len();
    let bytes = b.build()?;
    std::fs::write(output, &bytes)?;
    println!(
        "wrote {} ({} entries, {} ids, {:.1} MB)",
        output.display(),
        entries,
        n,
        bytes.len() as f64 / 1e6
    );
    Ok(())
}
