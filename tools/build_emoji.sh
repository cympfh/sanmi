#!/usr/bin/env bash
# Regenerates crates/sanmi-engine/data/emoji.tsv (the emoji data compiled into
# sanmi.dll) from the pinned upstream files:
#   - Mozc src/data/emoji/emoji_data.tsv (BSD-3-Clause): Japanese readings
#   - github/gemoji db/emoji.json (MIT): GitHub :shortcode: names
# The result is committed; CI does not run this. Run it to move the pins.
#
# Usage: tools/build_emoji.sh [-o OUTPUT] [-c CACHE_DIR]
#   -o  output file (default: crates/sanmi-engine/data/emoji.tsv)
#   -c  download cache (default: target/emoji-src)
set -euo pipefail

MOZC_COMMIT=26a0f5ee9fafebf8524598194390d5510a51000c   # the same commit as tools/build_dict.sh
GEMOJI_COMMIT=5476a66d2794e0d1551b1f96e449afc72e9f7bec  # v4.1.0
cd "$(dirname "$0")/.."
OUT=crates/sanmi-engine/data/emoji.tsv
CACHE=target/emoji-src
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
  "mozc_emoji_data.tsv https://raw.githubusercontent.com/google/mozc/$MOZC_COMMIT/src/data/emoji/emoji_data.tsv cd469564e1cc4e5ec4dc4035cde38568e86da4528849ca7374c96bf628160572"
  "gemoji_emoji.json https://raw.githubusercontent.com/github/gemoji/$GEMOJI_COMMIT/db/emoji.json b174ae2aeb321b52f64adb9ff412f966a7f338839d780784dd15dcad702c2dd6"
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

python3 tools/gen_emoji.py "$CACHE/mozc_emoji_data.tsv" "$CACHE/gemoji_emoji.json" > "$OUT.part"
mv -f "$OUT.part" "$OUT"
echo "wrote $OUT ($(wc -l < "$OUT") lines)"
