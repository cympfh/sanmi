//! Evaluate sanmi conversion quality.
//!
//! ```text
//! sanmi-eval ja -d sanmi.dict [-c tests/ja_corpus.tsv] [--compare-learn]
//! sanmi-eval smart -d sanmi.dict [-z sanmi-zh.dict] [-e sanmi-en.dict] [-c tests/smart_eval.tsv]
//! ```

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use sanmi_engine::eval::{
    default_smart_dicts, format_json, format_plain, format_smart_json, format_smart_plain,
    run_ja_eval, run_smart_eval, EvalConfig, JaEvalRequest, SmartEvalRequest, DEFAULT_CORPUS,
    DEFAULT_MISSES, DEFAULT_PASSES, DEFAULT_SMART_CORPUS, DEFAULT_TOP_K,
};

fn main() -> ExitCode {
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") && args.len() == 1 {
        print_help();
        return ExitCode::from(if args.is_empty() { 2 } else { 0 });
    }
    let cmd = args.remove(0);
    match cmd.as_str() {
        "-h" | "--help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "ja" => match run_ja(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("sanmi-eval: {msg}");
                ExitCode::from(1)
            }
        },
        "smart" => match run_smart(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("sanmi-eval: {msg}");
                ExitCode::from(1)
            }
        },
        "en" | "zh" => {
            eprintln!("sanmi-eval: {cmd} evaluation is not implemented yet");
            ExitCode::from(2)
        }
        other => {
            eprintln!("sanmi-eval: unknown command {other:?}");
            print_help();
            ExitCode::from(2)
        }
    }
}

fn print_help() {
    println!(
        "\
sanmi-eval — measure conversion quality

Usage:
  sanmi-eval ja -d <sanmi.dict> [options]
  sanmi-eval smart -d <sanmi.dict> [options]
  sanmi-eval -h | --help

Japanese options:
  -d, --dict <sanmi.dict>         main dictionary (required)
  -c, --corpus <corpus.tsv>       reading<TAB>expected (default: {DEFAULT_CORPUS})
  -x, --extra <sanmi-ja-extra.dict>
                                  supplementary Japanese dictionary
  -u, --userdict <path>           user dictionary, read-only
  -l, --learn <learn.bin>         history file, read-only (preloaded mode; also reads <learn>.context)
      --compare-learn             no-learn vs online passes; with -l also preloaded
  -p, --passes <N>                online learning passes (default: {DEFAULT_PASSES})
  -k, --top-k <N>                 top-K and MRR cut-off (default: {DEFAULT_TOP_K})
  -m, --misses <N>                miss / diff examples to show (default: {DEFAULT_MISSES})
  -v, --verbose                   print every miss and every improved/regressed line
  -j, --json                      JSON output
  -h, --help                      this help

Smart options:
  -d, --dict <sanmi.dict>         main dictionary (required)
  -z, --zh <sanmi-zh.dict>        Chinese dictionary (default: next to -d)
  -e, --en <sanmi-en.dict>        English dictionary (default: next to -d)
  -x, --extra <sanmi-ja-extra.dict>
                                  supplementary Japanese dictionary
  -c, --corpus <smart_eval.tsv>   table<TAB>keys<TAB>mode<TAB>expected
                                  (default: {DEFAULT_SMART_CORPUS})
  -v, --verbose                   print every case
  -j, --json                      JSON output
  -h, --help                      this help

The Japanese corpus is UTF-8 TSV: hiragana reading, a tab, the expected conversion.
The smart corpus is UTF-8 TSV: table, keys, mode (ja/zh/en or *), expected language.
Blank lines and lines starting with # are ignored.

Learning:
  no-learn    dictionaries only
  online-N    in-memory history; each sentence is scored before it is learned
  preloaded   -l history, never written back

--compare-learn prints the modes side by side and counts sentences that
improved or regressed against no-learn."
    );
}

struct JaArgs {
    dict: Option<PathBuf>,
    corpus: PathBuf,
    extra: Option<PathBuf>,
    userdict: Option<PathBuf>,
    learn: Option<PathBuf>,
    compare_learn: bool,
    passes: usize,
    top_k: usize,
    misses: usize,
    verbose: bool,
    json: bool,
}

struct SmartArgs {
    dict: Option<PathBuf>,
    zh: Option<PathBuf>,
    en: Option<PathBuf>,
    extra: Option<PathBuf>,
    corpus: PathBuf,
    verbose: bool,
    json: bool,
}

fn run_ja(args: &[String]) -> Result<(), String> {
    let parsed = parse_ja(args)?;
    let dict = parsed
        .dict
        .ok_or_else(|| "ja: -d/--dict is required".to_string())?;
    if parsed.top_k == 0 {
        return Err("ja: --top-k must be at least 1".into());
    }
    if parsed.passes == 0 {
        return Err("ja: --passes must be at least 1".into());
    }
    let req = JaEvalRequest {
        dict_path: &dict,
        corpus_path: &parsed.corpus,
        extra_path: parsed.extra.as_deref(),
        userdict_path: parsed.userdict.as_deref(),
        learn_path: parsed.learn.as_deref(),
        compare_learn: parsed.compare_learn,
        passes: parsed.passes,
        cfg: EvalConfig {
            top_k: parsed.top_k,
            misses: parsed.misses,
        },
        verbose: parsed.verbose,
    };
    let report = run_ja_eval(&req).map_err(|e| e.to_string())?;
    if parsed.json {
        println!("{}", format_json(&report).map_err(|e| e.to_string())?);
    } else {
        print!("{}", format_plain(&report, parsed.verbose, parsed.misses));
    }
    Ok(())
}

fn run_smart(args: &[String]) -> Result<(), String> {
    let parsed = parse_smart(args)?;
    let dict = parsed
        .dict
        .ok_or_else(|| "smart: -d/--dict is required".to_string())?;
    let (default_zh, default_en, default_extra) = default_smart_dicts(&dict);
    let zh = parsed.zh.unwrap_or(default_zh);
    let en = parsed.en.unwrap_or(default_en);
    let extra = parsed.extra.or(default_extra);
    let req = SmartEvalRequest {
        dict_path: &dict,
        zh_path: &zh,
        en_path: &en,
        extra_path: extra.as_deref(),
        corpus_path: &parsed.corpus,
    };
    let report = run_smart_eval(&req).map_err(|e| e.to_string())?;
    if parsed.json {
        println!("{}", format_smart_json(&report).map_err(|e| e.to_string())?);
    } else {
        print!("{}", format_smart_plain(&report, parsed.verbose));
    }
    Ok(())
}

fn parse_ja(args: &[String]) -> Result<JaArgs, String> {
    let mut out = JaArgs {
        dict: None,
        corpus: PathBuf::from(DEFAULT_CORPUS),
        extra: None,
        userdict: None,
        learn: None,
        compare_learn: false,
        passes: DEFAULT_PASSES,
        top_k: DEFAULT_TOP_K,
        misses: DEFAULT_MISSES,
        verbose: false,
        json: false,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut take = |name: &str| -> Result<String, String> {
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("ja: {name} needs a value"))
        };
        match a {
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            "-d" | "--dict" => out.dict = Some(PathBuf::from(take("-d")?)),
            "-c" | "--corpus" => out.corpus = PathBuf::from(take("-c")?),
            "-x" | "--extra" => out.extra = Some(PathBuf::from(take("-x")?)),
            "-u" | "--userdict" => out.userdict = Some(PathBuf::from(take("-u")?)),
            "-l" | "--learn" => out.learn = Some(PathBuf::from(take("-l")?)),
            "--compare-learn" => out.compare_learn = true,
            "-p" | "--passes" => {
                out.passes = take("-p")?
                    .parse()
                    .map_err(|_| "ja: --passes must be a number".to_string())?
            }
            "-k" | "--top-k" => {
                out.top_k = take("-k")?
                    .parse()
                    .map_err(|_| "ja: --top-k must be a number".to_string())?
            }
            "-m" | "--misses" => {
                out.misses = take("-m")?
                    .parse()
                    .map_err(|_| "ja: --misses must be a number".to_string())?
            }
            "-v" | "--verbose" => out.verbose = true,
            "-j" | "--json" => out.json = true,
            other if other.starts_with('-') => {
                return Err(format!("ja: unknown option {other}"));
            }
            other => return Err(format!("ja: unexpected argument {other}")),
        }
        i += 1;
    }
    Ok(out)
}

fn parse_smart(args: &[String]) -> Result<SmartArgs, String> {
    let mut out = SmartArgs {
        dict: None,
        zh: None,
        en: None,
        extra: None,
        corpus: PathBuf::from(DEFAULT_SMART_CORPUS),
        verbose: false,
        json: false,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut take = |name: &str| -> Result<String, String> {
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("smart: {name} needs a value"))
        };
        match a {
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            "-d" | "--dict" => out.dict = Some(PathBuf::from(take("-d")?)),
            "-z" | "--zh" => out.zh = Some(PathBuf::from(take("-z")?)),
            "-e" | "--en" => out.en = Some(PathBuf::from(take("-e")?)),
            "-x" | "--extra" => out.extra = Some(PathBuf::from(take("-x")?)),
            "-c" | "--corpus" => out.corpus = PathBuf::from(take("-c")?),
            "-v" | "--verbose" => out.verbose = true,
            "-j" | "--json" => out.json = true,
            other if other.starts_with('-') => {
                return Err(format!("smart: unknown option {other}"));
            }
            other => return Err(format!("smart: unexpected argument {other}")),
        }
        i += 1;
    }
    Ok(out)
}
