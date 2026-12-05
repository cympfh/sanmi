#!/usr/bin/env bash
# Regenerates tools/zh_bigram.tsv (word bigram counts for Chinese ranking)
# from permissively licensed sentence corpora; see tools/zh_bigram_sources.txt.
# The output is committed, so building the dictionary (tools/build_zh_dict.sh)
# does not download corpora.
#
# Usage: tools/build_zh_bigram.sh [-c CACHE_DIR] [-t TATOEBA_CMN_TSV_BZ2]
#   -c  download cache (default: target/zh-src)
#   -t  a saved Tatoeba cmn_sentences.tsv.bz2 (default: download the current
#       weekly export; Tatoeba keeps no dated archive, so its sha256 is
#       printed and should be recorded in zh_bigram_sources.txt)
set -euo pipefail

JIEBA_COMMIT=67fa2e36e72f69d9134b8a1037b83fbb070b9775
COMMON_VOICE_COMMIT=dd431302324c3b8e11ffcfa99bcb1714a188eaab
OPENCC_COMMIT=3c518094b40d5fe2a2761b5845b911b7943d4252
cd "$(dirname "$0")/.."
CACHE=target/zh-src
TATOEBA=
while getopts "c:t:h" opt; do
  case $opt in
    c) CACHE=$OPTARG ;;
    t) TATOEBA=$OPTARG ;;
    *) echo "usage: $0 [-c CACHE_DIR] [-t TATOEBA_CMN_TSV_BZ2]"; exit 2 ;;
  esac
done
WORK=$CACHE/bigram
rm -rf "$WORK"
mkdir -p "$WORK/corpus"

CV=https://raw.githubusercontent.com/common-voice/common-voice/$COMMON_VOICE_COMMIT/server/data/zh-CN
# name  url  sha256
SOURCES=(
  "dict.txt https://raw.githubusercontent.com/fxsjy/jieba/$JIEBA_COMMIT/jieba/dict.txt 7197c3211ddd98962b036cdf40324d1ea2bfaa12bd028e68faa70111a88e12a8"
  "TSCharacters.txt https://raw.githubusercontent.com/BYVoid/OpenCC/$OPENCC_COMMIT/data/dictionary/TSCharacters.txt 9ff46a7d30e5765375eb13d33f2b03a34d298913caf2b120380679f33ae1642d"
  "corpus/cv_cn.txt $CV/cn.txt f2ff2dd62368539d1de60bc6f92c1bd2a55814817afee3772bd7264ffe253f00"
  "corpus/cv_sentence-collector.txt $CV/sentence-collector.txt c3431534ec4dc0a087546c6e9f254295babec6a42f70bce738da629d41c76ca8"
  "corpus/cv_wiki.zh-cn.txt $CV/wiki.zh-cn.txt a4ca1650995b070d72cb200123d3bd592c69668cd270870cc994c08c39135050"
)
for s in "${SOURCES[@]}"; do
  read -r name url sum <<<"$s"
  curl -sSfL --retry 3 -o "$WORK/$name" "$url"
  echo "$sum  $WORK/$name" | sha256sum -c --status || { echo "checksum mismatch: $name" >&2; exit 1; }
done
cp tools/zh_extra.txt "$WORK/zh_extra.txt"

if [ -z "$TATOEBA" ]; then
  TATOEBA=$WORK/cmn_sentences.tsv.bz2
  curl -sSfL --retry 3 -o "$TATOEBA" https://downloads.tatoeba.org/exports/per_language/cmn/cmn_sentences.tsv.bz2
fi
echo "Tatoeba cmn_sentences.tsv.bz2 sha256: $(sha256sum "$TATOEBA" | cut -d' ' -f1)"
# id <TAB> lang <TAB> text
python3 -c 'import bz2,sys; sys.stdout.buffer.write(bz2.open(sys.argv[1]).read())' "$TATOEBA" \
  | cut -f3 >"$WORK/corpus/tatoeba_cmn.txt"

cargo run --release -q -p sanmi-dictgen -- --zh-count -i "$WORK" -o tools/zh_bigram.tsv
