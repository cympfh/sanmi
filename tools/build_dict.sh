#!/usr/bin/env bash
# Fetches the Mozc OSS dictionary (pinned commit) and builds sanmi.dict.
#
# Usage: tools/build_dict.sh [-o OUTPUT] [-c CACHE_DIR]
#   -o  output file (default: target/dict/sanmi.dict)
#   -c  download cache (default: target/mozc-<commit>)
set -euo pipefail

MOZC_COMMIT=26a0f5ee9fafebf8524598194390d5510a51000c
cd "$(dirname "$0")/.."
OUT=target/dict/sanmi.dict
CACHE=target/mozc-$MOZC_COMMIT
while getopts "o:c:h" opt; do
  case $opt in
    o) OUT=$OPTARG ;;
    c) CACHE=$OPTARG ;;
    *) echo "usage: $0 [-o OUTPUT] [-c CACHE_DIR]"; exit 2 ;;
  esac
done

mkdir -p "$CACHE" "$(dirname "$OUT")"
BASE=https://raw.githubusercontent.com/google/mozc/$MOZC_COMMIT
files=(connection_single_column.txt id.def README.txt)
for i in 0 1 2 3 4 5 6 7 8 9; do files+=("dictionary0$i.txt"); done
for f in "${files[@]}"; do
  [ -s "$CACHE/$f" ] || curl -sSfL --retry 3 -o "$CACHE/$f" "$BASE/src/data/dictionary_oss/$f"
done
[ -s "$CACHE/LICENSE" ] || curl -sSfL --retry 3 -o "$CACHE/LICENSE" "$BASE/LICENSE"

cargo run --release -q -p sanmi-dictgen -- -i "$CACHE" -o "$OUT"
# License texts that must accompany the dictionary.
cp "$CACHE/LICENSE" "$(dirname "$OUT")/MOZC_LICENSE.txt"
cp "$CACHE/README.txt" "$(dirname "$OUT")/MOZC_DICTIONARY_README.txt"
