//! Builds `sanmi.dict` from the Mozc OSS dictionary sources
//! (`src/data/dictionary_oss`: dictionary00-09.txt, connection_single_column.txt, id.def).
//!
//! Usage: sanmi-dictgen -i <mozc dictionary_oss dir> -o <sanmi.dict>
//!
//! With `--zh`, builds `sanmi-zh.dict` instead, from a directory holding the
//! jieba word list (`dict.txt`), pinyin-data per-character readings
//! (`kMandarin.txt`, `kTGHZ2013.txt`, `kXHC1983.txt`, `kHanyuPinyin.txt`) and
//! phrase-pinyin-data (`phrase_pinyin.txt`), plus the word bigram counts
//! `zh_bigram.tsv` if present. See `zh.rs`.
//!
//! With `--en`, builds `sanmi-en.dict` (English spelling correction) from a
//! directory holding `frequency_dictionary_en_82_765.txt` ("word count" per
//! line). See `en.rs`.
//!
//! With `--ja-extra`, builds `sanmi-ja-extra.dict` (SudachiDict words the
//! Mozc dictionary lacks) from a directory holding the SudachiDict V1
//! lexicon sources (`*_lex.csv`); `--mozc <dir>` is the Mozc
//! `dictionary_oss` directory (POS ids and words to skip), `--main
//! sanmi.dict` also skips words it already converts to, and each
//! `--meta key=value` is recorded in the file header (`version`, `mozc`).
//! See `ja_extra.rs`.
//!
//! With `--ja-words`, builds `sanmi-dict.dict` (the user's own word list,
//! `words.tsv` of the `sanmi-dict` repository) from a TSV file or a
//! directory of them; `--mozc <dir>` gives the POS ids and `--main
//! sanmi.dict` is checked against them. `--ja-words-check` lists the
//! entries that `--main sanmi.dict` (and `--extra sanmi-ja-extra.dict`)
//! already has; with `--strict` they are an error. See `ja_words.rs`.
//!
//! With `--zh-count`, writes those bigram counts from plain-text corpora
//! (`corpus/*.txt` beside `dict.txt` and OpenCC `TSCharacters.txt`). See
//! `zh_count.rs`.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::ExitCode;

use sanmi_engine::dict::Builder;

mod en;
mod ja_extra;
mod ja_words;
mod zh;
mod zh_count;

fn usage() -> ExitCode {
    eprintln!("usage: sanmi-dictgen [--zh | --en | --zh-count] -i <source dir> -o <output dict>");
    eprintln!("       sanmi-dictgen --ja-extra -i <sudachi dir> --mozc <mozc dir> [--main sanmi.dict] [--meta k=v]... -o <output dict>");
    eprintln!("       sanmi-dictgen --ja-words -i <words.tsv|dir> --mozc <mozc dir> [--main sanmi.dict] [--meta k=v]... -o <output dict>");
    eprintln!("       sanmi-dictgen --ja-words-check -i <words.tsv|dir> --main sanmi.dict [--extra sanmi-ja-extra.dict] [--strict]");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut zh = false;
    let mut zh_count = false;
    let mut en = false;
    let mut ja_extra = false;
    let mut ja_words = false;
    let mut ja_words_check = false;
    let mut strict = false;
    let mut extra: Option<PathBuf> = None;
    let mut mozc: Option<PathBuf> = None;
    let mut main_dict: Option<PathBuf> = None;
    let mut meta: Vec<(String, String)> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-i" | "--input" => input = args.next().map(PathBuf::from),
            "-o" | "--output" => output = args.next().map(PathBuf::from),
            "--zh" => zh = true,
            "--zh-count" => zh_count = true,
            "--en" => en = true,
            "--ja-extra" => ja_extra = true,
            "--ja-words" => ja_words = true,
            "--ja-words-check" => ja_words_check = true,
            "--strict" => strict = true,
            "--extra" => extra = args.next().map(PathBuf::from),
            "--mozc" => mozc = args.next().map(PathBuf::from),
            "--main" => main_dict = args.next().map(PathBuf::from),
            "--meta" => match args.next().as_deref().and_then(|kv| kv.split_once('=')) {
                Some((k, v)) => meta.push((k.to_string(), v.to_string())),
                None => return usage(),
            },
            "-h" | "--help" => return usage(),
            _ => return usage(),
        }
    }
    if ja_words_check {
        let (Some(input), Some(main)) = (input, main_dict) else {
            return usage();
        };
        return match ja_words::check(&input, &main, extra.as_deref(), strict) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("sanmi-dictgen: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let (Some(input), Some(output)) = (input, output) else {
        return usage();
    };
    let result = if ja_words {
        match mozc {
            Some(m) => ja_words::run(&input, &m, main_dict.as_deref(), &output, &meta),
            None => return usage(),
        }
    } else if ja_extra {
        match mozc {
            Some(m) => ja_extra::run(&input, &m, main_dict.as_deref(), &output, &meta),
            None => return usage(),
        }
    } else if zh_count {
        zh_count::run(&input, &output)
    } else if en {
        en::run(&input, &output)
    } else if zh {
        zh::run(&input, &output)
    } else {
        run(&input, &output)
    };
    match result {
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

    // POS id for unknown words: the first "名詞,一般" id. Words whose POS
    // attaches to the previous phrase (particles, auxiliaries, suffixes,
    // dependent nouns) get FLAG_ATTACH.
    let mut unknown_id = None;
    let mut attach: Vec<u16> = Vec::new();
    for line in std::fs::read_to_string(dir.join("id.def"))?.lines() {
        let Some((id, pos)) = line.split_once(' ') else {
            continue;
        };
        let id: u16 = id.parse()?;
        if unknown_id.is_none() && pos.starts_with("名詞,一般,*,*,*,*,*") {
            unknown_id = Some(id);
        }
        let mut f = pos.split(',');
        let (major, minor) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
        if major == "助詞"
            || major == "助動詞"
            || minor == "接尾"
            || (major == "名詞" && minor == "非自立")
            || (major == "動詞" && minor == "非自立")
            || (major == "動詞" && pos.contains("サ変・スル"))
        {
            attach.push(id);
        }
    }

    let mut b = Builder::new(n, matrix, unknown_id.unwrap_or(0));
    for id in &attach {
        b.set_flags(*id, sanmi_engine::dict::FLAG_ATTACH);
    }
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
        "wrote {} ({} entries, {} ids, {} attaching, {:.1} MB)",
        output.display(),
        entries,
        n,
        attach.len(),
        bytes.len() as f64 / 1e6
    );
    Ok(())
}
