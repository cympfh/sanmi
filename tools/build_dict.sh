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

# SHA-256 of each source file at MOZC_COMMIT.
sha256_of() {
  case $1 in
    LICENSE) echo 44cdd923b91ea9199293abecc2762c70c87dbf1e581c027a94c416368d1a648c ;;
    README.txt) echo 6b1de66bc6fa30e0b45dc45b8c8f6c57bd78aff923c261a3efffac8eb86f7bac ;;
    connection_single_column.txt) echo 07aa59453223ecbff74739b5219da7bfdc6a3691a6f8a13a56fc2d4d509432c5 ;;
    id.def) echo 07a05a268c3783b7e02b36e4aa591555a2dd19a1f3c93891576740761c154f2d ;;
    dictionary00.txt) echo 039b20a4b438ab7093b5ac4cef156dac0b14b1a9085eaa8e2f1fb22be7c25e69 ;;
    dictionary01.txt) echo 520eff6061e4c5e353c9be3e5c1a15045073cf9f0a923dddac49a9ad326c1271 ;;
    dictionary02.txt) echo 179724de6225d211ccaff4b9cffc77bb3c0efdb741b8048d732cc21f5732c2f1 ;;
    dictionary03.txt) echo ce17e3b0bcc99e93f62bfffce2a90b949cbddd1888ae39f8eed5ce1e39db8886 ;;
    dictionary04.txt) echo 344ffdeb3e47da57bd61f205d44c7e603a3133c650efbe6fb2ebf1ba1d2cb85e ;;
    dictionary05.txt) echo 9b19fc5846dd7cb99ce8c042b4323221c612fe7a4ad74dae76d8709b3f3a188f ;;
    dictionary06.txt) echo 81fdbd1c2c43be71c9fb29008be4816f2b67077a19c3ce9360c6f7a9b0de983b ;;
    dictionary07.txt) echo 22313f1e26bf6c79ae01e1097f64a610014025e3ae3de3ff9f0687084ec7f835 ;;
    dictionary08.txt) echo 65bb3f78f21dbe07597dbf484cdbf36a3d8a287c7eb02e32bdbb0523679d21bb ;;
    dictionary09.txt) echo 4de999526072040953294b2b326db4a0064a2e896213246f6eb0969caf7cf5ce ;;
    *) echo "unknown file $1" >&2; return 1 ;;
  esac
}

fetch() {
  local dest=$1 url=$2 name
  name=$(basename "$dest")
  if [ -s "$dest" ]; then
    echo "$(sha256_of "$name")  $dest" | sha256sum -c --status && return
    rm -f "$dest"
  fi
  curl -sSfL --retry 3 -o "$dest.part" "$url"
  echo "$(sha256_of "$name")  $dest.part" | sha256sum -c --status
  mv -f "$dest.part" "$dest"
}

files=(connection_single_column.txt id.def README.txt)
for i in 0 1 2 3 4 5 6 7 8 9; do files+=("dictionary0$i.txt"); done
for f in "${files[@]}"; do
  fetch "$CACHE/$f" "$BASE/src/data/dictionary_oss/$f"
done
fetch "$CACHE/LICENSE" "$BASE/LICENSE"

# Word bigram counts (committed; regenerate with tools/build_ja_bigram.sh).
if [ -f tools/ja_bigram.tsv ]; then
  cp tools/ja_bigram.tsv "$CACHE/ja_bigram.tsv"
else
  rm -f "$CACHE/ja_bigram.tsv"
fi

cargo run --release -q -p sanmi-dictgen -- -i "$CACHE" -o "$OUT"
cp "$CACHE/LICENSE" "$(dirname "$OUT")/MOZC_LICENSE.txt"
cp "$CACHE/README.txt" "$(dirname "$OUT")/MOZC_DICTIONARY_README.txt"
