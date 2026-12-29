#!/usr/bin/env bash
# Regenerates tools/ja_bigram.tsv (word bigram counts for Japanese ranking)
# from permissively licensed sentence corpora; see tools/ja_bigram_sources.txt.
# The output is committed, so building the dictionary (tools/build_dict.sh)
# does not download corpora.
#
# Usage: tools/build_ja_bigram.sh [-c CACHE_DIR] [-t TATOEBA_JPN_TSV_BZ2]
#   -c  download cache (default: target/ja-src)
#   -t  a saved Tatoeba jpn_sentences.tsv.bz2 (default: download the current
#       weekly export; Tatoeba keeps no dated archive, so its sha256 is
#       printed and should be recorded in ja_bigram_sources.txt)
set -euo pipefail

COMMON_VOICE_COMMIT=dd431302324c3b8e11ffcfa99bcb1714a188eaab
cd "$(dirname "$0")/.."
CACHE=target/ja-src
TATOEBA=
while getopts "c:t:h" opt; do
  case $opt in
    c) CACHE=$OPTARG ;;
    t) TATOEBA=$OPTARG ;;
    *) echo "usage: $0 [-c CACHE_DIR] [-t TATOEBA_JPN_TSV_BZ2]"; exit 2 ;;
  esac
done
WORK=$CACHE/bigram
rm -rf "$WORK"
mkdir -p "$WORK/corpus"

# Segmentation uses sanmi's Mozc dictionary without the bigram being built.
if [ ! -s target/dict/sanmi.dict ]; then
  tools/build_dict.sh
fi
# If the current dict already contains a bigram section, rebuild without it
# so counting does not depend on the model under construction.
DICT=target/dict/sanmi-ja-count.dict
MOZC_COMMIT=$(sed -n 's/^MOZC_COMMIT=//p' tools/build_dict.sh)
MOZC=target/mozc-$MOZC_COMMIT
if [ ! -s "$MOZC/dictionary00.txt" ]; then
  tools/build_dict.sh -o "$DICT"
fi
rm -f "$MOZC/ja_bigram.tsv"
cargo run --release -q -p sanmi-dictgen -- -i "$MOZC" -o "$DICT"
cp "$DICT" "$WORK/sanmi.dict"
cp tests/ja_corpus.tsv "$WORK/exclude.tsv"

CV=https://raw.githubusercontent.com/common-voice/common-voice/$COMMON_VOICE_COMMIT/server/data/ja
# name  url  sha256
SOURCES=(
  "corpus/cv_sentence-collector.txt $CV/sentence-collector.txt 964acfaa4c6ed0f968fbeb152300ab800bb30fce5b2e4c234201ffb3a971598b"
  "corpus/cv_yumie-text-1.txt $CV/yumie-text-1.txt 97e4f3214c4477c3b6402cd719b784b73c8b7c29968b0f37b2bd8290d68f97ae"
)
for s in "${SOURCES[@]}"; do
  read -r name url sum <<<"$s"
  curl -sSfL --retry 3 -o "$WORK/$name" "$url"
  echo "$sum  $WORK/$name" | sha256sum -c --status || { echo "checksum mismatch: $name" >&2; exit 1; }
done

if [ -z "$TATOEBA" ]; then
  TATOEBA=$WORK/jpn_sentences.tsv.bz2
  curl -sSfL --retry 3 -o "$TATOEBA" https://downloads.tatoeba.org/exports/per_language/jpn/jpn_sentences.tsv.bz2
fi
echo "Tatoeba jpn_sentences.tsv.bz2 sha256: $(sha256sum "$TATOEBA" | cut -d' ' -f1)"
# id <TAB> lang <TAB> text
python3 -c 'import bz2,sys; sys.stdout.buffer.write(bz2.open(sys.argv[1]).read())' "$TATOEBA" \
  | cut -f3 >"$WORK/corpus/tatoeba_jpn.txt"

cargo run --release -q -p sanmi-dictgen -- --ja-count -i "$WORK" -o tools/ja_bigram.tsv
