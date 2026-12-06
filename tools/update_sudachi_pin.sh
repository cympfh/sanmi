#!/usr/bin/env bash
# Points tools/sudachi_version.txt at the newest SudachiDict V1 release (or
# the one given), with the SHA-256 of its lexicon sources. Prints the
# version; exits 3 if the pin is already there.
#
# Usage: tools/update_sudachi_pin.sh [VERSION]
set -euo pipefail
cd "$(dirname "$0")/.."
PIN=tools/sudachi_version.txt
S3=https://sudachi.s3.ap-northeast-1.amazonaws.com
latest() {
  curl -sSfL --retry 3 "$S3/?prefix=sudachidict-raw/v1/&delimiter=/" \
    | grep -o '<Prefix>sudachidict-raw/v1/[0-9][0-9._]*/</Prefix>' \
    | sed 's#.*/v1/\([^/]*\)/.*#\1#' | sort | tail -1
}
VERSION=${1:-$(latest)}
[ -n "$VERSION" ] || { echo "cannot find the latest SudachiDict release" >&2; exit 1; }
CURRENT=$(sed -n 's/^version=//p' "$PIN")
if [ "$VERSION" = "$CURRENT" ]; then
  echo "$VERSION"
  exit 3
fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
{
  sed -n '/^#/p' "$PIN"
  echo "version=$VERSION"
  for name in small_lex core_lex notcore_lex; do
    curl -sSfL --retry 3 -o "$tmp/$name.zip" "$S3/sudachidict-raw/v1/$VERSION/$name.zip"
    echo "$name.zip=$(sha256sum "$tmp/$name.zip" | cut -d' ' -f1)"
    mkdir -p "target/sudachi-$VERSION"
    mv -f "$tmp/$name.zip" "target/sudachi-$VERSION/$name.zip"
  done
} > "$tmp/pin"
mv -f "$tmp/pin" "$PIN"
echo "$VERSION"
