#!/usr/bin/env bash
# Fetches the SymSpell English frequency list (pinned commit, MIT) and builds
# sanmi-en.dict, the word list behind Ctrl+E spelling candidates.
#
# Usage: tools/build_en_dict.sh [-o OUTPUT] [-c CACHE_DIR]
#   -o  output file (default: target/dict/sanmi-en.dict)
#   -c  download cache (default: target/en-src)
set -euo pipefail

SYMSPELL_COMMIT=91fe939e9c1259813ee817e95239629c5badf8ec
cd "$(dirname "$0")/.."
OUT=target/dict/sanmi-en.dict
CACHE=target/en-src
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
  "frequency_dictionary_en_82_765.txt https://raw.githubusercontent.com/wolfgarbe/SymSpell/$SYMSPELL_COMMIT/SymSpell/frequency_dictionary_en_82_765.txt c604e1121e398ae7c7fbf777f11e0a0f2fa66eda932cb9fba1321466cf3acd7b"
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

cargo run --release -q -p sanmi-dictgen -- --en -i "$CACHE" -o "$OUT"
cp tools/en_dict_licenses.txt "$(dirname "$OUT")/EN_DICT_LICENSES.txt"
