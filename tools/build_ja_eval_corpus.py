#!/usr/bin/env python3
"""Build a sanmi Japanese evaluation corpus: reading<TAB>expected.

Reads Japanese sentences (one per line, or TSV) and writes hiragana readings
with SudachiPy, in the same format as tests/ja_eval.tsv and tests/ja_corpus.tsv.

Usage:
  python3 tools/build_ja_eval_corpus.py --help
  python3 tools/build_ja_eval_corpus.py -i sentences.txt -o tests/my_corpus.tsv
  python3 tools/build_ja_eval_corpus.py -i sentences.tsv --tsv -o out.tsv

Input:
  Plain text: one sentence per line. Empty lines and # comments are skipped.
  TSV (--tsv): column 1 is ignored or kept as a hint; the last column is the
  sentence (or column 2 if there are two columns). The expected surface is
  the original sentence with ASCII whitespace stripped.

Reading:
  SudachiPy split mode C, reading_form of each morpheme, katakana folded to
  hiragana. Long-vowel ー is kept. Characters that are already hiragana stay
  as they are. The output reading is hiragana plus ー, matching
  sanmi_engine::kana::is_kana_str.

Requires:
  pip install sudachipy sudachidict_core
"""

from __future__ import annotations

import argparse
import sys
import unicodedata
from pathlib import Path


def kata_to_hira(text: str) -> str:
    out = []
    for ch in text:
        code = ord(ch)
        if 0x30A1 <= code <= 0x30F6:
            out.append(chr(code - 0x60))
        else:
            out.append(ch)
    return "".join(out)


def is_reading_char(ch: str) -> bool:
    return ("ぁ" <= ch <= "ゖ") or ch in "ゝゞー" or ("\u3041" <= ch <= "\u309f")


def normalize_reading(text: str) -> str:
    text = kata_to_hira(unicodedata.normalize("NFKC", text))
    return "".join(ch for ch in text if is_reading_char(ch))


def sentence_from_line(line: str, tsv: bool) -> str | None:
    raw = line.rstrip("\n\r")
    if not raw.strip() or raw.lstrip().startswith("#"):
        return None
    if tsv:
        cols = raw.split("\t")
        if len(cols) >= 2:
            return cols[-1].strip() or cols[1].strip()
        return cols[0].strip()
    return raw.strip()


def load_tokenizer():
    try:
        from sudachipy import dictionary, tokenizer
    except ImportError as e:
        raise SystemExit(
            "SudachiPy is required: pip install sudachipy sudachidict_core"
        ) from e
    tok = dictionary.Dictionary(dict="core").create()
    mode = tokenizer.Tokenizer.SplitMode.C
    return tok, mode


def reading_of(tok, mode, sentence: str) -> str:
    parts = []
    for m in tok.tokenize(sentence, mode):
        surface = m.surface()
        reading = m.reading_form() or surface
        parts.append(reading)
    return normalize_reading("".join(parts))


def parse_args(argv: list[str]) -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Convert Japanese sentences to reading<TAB>expected TSV with SudachiPy.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=__doc__,
    )
    p.add_argument("-i", "--input", required=True, help="input text or TSV file")
    p.add_argument("-o", "--output", required=True, help="output TSV path")
    p.add_argument(
        "--tsv",
        action="store_true",
        help="treat input as TSV; the last column is the sentence",
    )
    p.add_argument(
        "--keep-empty-reading",
        action="store_true",
        help="keep lines whose reading is empty (default: skip them)",
    )
    return p.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    src = Path(args.input)
    dst = Path(args.output)
    tok, mode = load_tokenizer()
    n_in = n_out = n_skip = 0
    seen: set[tuple[str, str]] = set()
    lines_out = [
        "# reading<TAB>expected  (built by tools/build_ja_eval_corpus.py)",
    ]
    for line in src.read_text(encoding="utf-8").splitlines():
        sent = sentence_from_line(line, args.tsv)
        if sent is None:
            continue
        n_in += 1
        expected = "".join(sent.split())
        reading = reading_of(tok, mode, expected)
        if not reading and not args.keep_empty_reading:
            n_skip += 1
            print(f"skip (empty reading): {expected}", file=sys.stderr)
            continue
        key = (reading, expected)
        if key in seen:
            n_skip += 1
            continue
        seen.add(key)
        lines_out.append(f"{reading}\t{expected}")
        n_out += 1
    dst.write_text("\n".join(lines_out) + "\n", encoding="utf-8")
    print(f"wrote {dst} ({n_out} sentences, skipped {n_skip}, read {n_in})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
