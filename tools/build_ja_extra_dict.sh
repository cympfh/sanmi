#!/usr/bin/env bash
# Fetches the SudachiDict V1 lexicon sources (release and SHA-256 pinned in
# tools/sudachi_version.txt, Apache-2.0) and builds sanmi-ja-extra.dict: the
# SudachiDict nouns the Mozc dictionary lacks. Needs sanmi.dict and the Mozc
# sources (built first by tools/build_dict.sh if missing).
#
# Usage: tools/build_ja_extra_dict.sh [-o OUTPUT] [-c CACHE_DIR]
#   -o  output file (default: target/dict/sanmi-ja-extra.dict); a .sha256
#       file is written next to it
#   -c  download cache (default: target/sudachi-<version>)
set -euo pipefail

cd "$(dirname "$0")/.."
PIN=tools/sudachi_version.txt
pin() { sed -n "s/^$1=//p" "$PIN"; }
VERSION=$(pin version)
[ -n "$VERSION" ] || { echo "no version in $PIN" >&2; exit 1; }
MOZC_COMMIT=$(sed -n 's/^MOZC_COMMIT=//p' tools/build_dict.sh)
OUT=target/dict/sanmi-ja-extra.dict
CACHE=target/sudachi-$VERSION
while getopts "o:c:h" opt; do
  case $opt in
    o) OUT=$OPTARG ;;
    c) CACHE=$OPTARG ;;
    *) echo "usage: $0 [-o OUTPUT] [-c CACHE_DIR]"; exit 2 ;;
  esac
done
MOZC=${MOZC_DIR:-target/mozc-$MOZC_COMMIT}
MAIN=${MAIN_DICT:-target/dict/sanmi.dict}
if [ ! -s "$MAIN" ] || [ ! -s "$MOZC/id.def" ]; then
  tools/build_dict.sh -o "$MAIN" -c "$MOZC"
fi

mkdir -p "$CACHE" "$(dirname "$OUT")"
BASE=https://sudachi.s3.ap-northeast-1.amazonaws.com/sudachidict-raw/v1/$VERSION
unpack() {
  if command -v unzip >/dev/null; then
    unzip -o -q "$1" -d "$2"
  else
    "$(command -v python3 || command -v python)" -m zipfile -e "$1" "$2"
  fi
}
for name in small_lex core_lex notcore_lex; do
  sum=$(pin "$name.zip")
  zip=$CACHE/$name.zip
  if ! { [ -s "$zip" ] && echo "$sum  $zip" | sha256sum -c --status; }; then
    rm -f "$zip"
    curl -sSfL --retry 3 -o "$zip.part" "$BASE/$name.zip"
    echo "$sum  $zip.part" | sha256sum -c --status || { echo "checksum mismatch: $name.zip" >&2; exit 1; }
    mv -f "$zip.part" "$zip"
    rm -f "$CACHE/$name.csv"
  fi
  [ -s "$CACHE/$name.csv" ] || unpack "$zip" "$CACHE"
done

cargo run --release -q -p sanmi-dictgen -- --ja-extra -i "$CACHE" --mozc "$MOZC" --main "$MAIN" \
  --meta "version=$VERSION" --meta "edition=full (small+core+notcore)" --meta "mozc=$MOZC_COMMIT" \
  -o "$OUT"
(cd "$(dirname "$OUT")" && sha256sum "$(basename "$OUT")" > "$(basename "$OUT").sha256")
cp tools/ja_extra_licenses.txt "$(dirname "$OUT")/JA_EXTRA_DICT_LICENSES.txt"
