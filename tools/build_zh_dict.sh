#!/usr/bin/env bash
# Fetches the jieba word list and pinyin data (pinned commits, MIT / Unicode
# License only; no GPL data) and builds sanmi-zh.dict.
#
# Usage: tools/build_zh_dict.sh [-o OUTPUT] [-c CACHE_DIR]
#   -o  output file (default: target/dict/sanmi-zh.dict)
#   -c  download cache (default: target/zh-src)
set -euo pipefail

JIEBA_COMMIT=67fa2e36e72f69d9134b8a1037b83fbb070b9775
PINYIN_DATA_COMMIT=056e333e26926c3f532519264ec32a6c71aafed2
PHRASE_PINYIN_COMMIT=99b9fa87503f6598c94dd7c083c170b71675410b
cd "$(dirname "$0")/.."
OUT=target/dict/sanmi-zh.dict
CACHE=target/zh-src
while getopts "o:c:h" opt; do
  case $opt in
    o) OUT=$OPTARG ;;
    c) CACHE=$OPTARG ;;
    *) echo "usage: $0 [-o OUTPUT] [-c CACHE_DIR]"; exit 2 ;;
  esac
done
mkdir -p "$CACHE" "$(dirname "$OUT")"

# name  url  sha256
SOURCES=(
  "dict.txt https://raw.githubusercontent.com/fxsjy/jieba/$JIEBA_COMMIT/jieba/dict.txt 7197c3211ddd98962b036cdf40324d1ea2bfaa12bd028e68faa70111a88e12a8"
  "kMandarin.txt https://raw.githubusercontent.com/mozillazg/pinyin-data/$PINYIN_DATA_COMMIT/kMandarin.txt 643c38f4a533ac6f25d16390c3b09df41bac8e8f476da88cd18371fdb299198a"
  "kTGHZ2013.txt https://raw.githubusercontent.com/mozillazg/pinyin-data/$PINYIN_DATA_COMMIT/kTGHZ2013.txt 83be5ecdfe0b8fcc1202ae45882a2f983c013db87ba68369d94a4dad775382bb"
  "kXHC1983.txt https://raw.githubusercontent.com/mozillazg/pinyin-data/$PINYIN_DATA_COMMIT/kXHC1983.txt 7ade5b5750c92d39dec2151075ebcca323afe6af452349f54438d950b1dd4eeb"
  "kHanyuPinyin.txt https://raw.githubusercontent.com/mozillazg/pinyin-data/$PINYIN_DATA_COMMIT/kHanyuPinyin.txt edb91d53e81b158242ecc2ea779c70a4ae9391054300eafe7fa60d18ad237504"
  "phrase_pinyin.txt https://raw.githubusercontent.com/mozillazg/phrase-pinyin-data/$PHRASE_PINYIN_COMMIT/pinyin.txt 8dc18f4d07772759d8a96ca3a0882d5aa8b5db012fe654c71ed5e48a6a457aa8"
)

for s in "${SOURCES[@]}"; do
  read -r name url sum <<<"$s"
  dest=$CACHE/$name
  if [ -s "$dest" ] && echo "$sum  $dest" | sha256sum -c --status; then
    continue
  fi
  rm -f "$dest"
  curl -sSfL --retry 3 -o "$dest.part" "$url"
  echo "$sum  $dest.part" | sha256sum -c --status || { echo "checksum mismatch: $name" >&2; exit 1; }
  mv -f "$dest.part" "$dest"
done
cp tools/zh_extra.txt "$CACHE/zh_extra.txt"
# Word bigram counts (committed; regenerate with tools/build_zh_bigram.sh).
cp tools/zh_bigram.tsv "$CACHE/zh_bigram.tsv"

cargo run --release -q -p sanmi-dictgen -- --zh -i "$CACHE" -o "$OUT"
cp tools/zh_dict_licenses.txt "$(dirname "$OUT")/ZH_DICT_LICENSES.txt"
