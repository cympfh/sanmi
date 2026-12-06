#!/usr/bin/env bash
# Prints the CHANGELOG.md body for one version (the heading itself is omitted).
# Usage: tools/changelog_notes.sh 0.1.0 [CHANGELOG.md]
set -euo pipefail
ver=${1:?usage: tools/changelog_notes.sh VERSION [CHANGELOG.md]}
file=${2:-CHANGELOG.md}
if [[ ! -f $file ]]; then
  echo "missing $file" >&2
  exit 1
fi
if ! awk -v ver="$ver" '
  $0 ~ "^## \\[" ver "\\]" { p=1; next }
  p && /^## / { exit }
  p && /^\[[^]]+\]: / { exit }
  p { lines[++n] = $0 }
  END {
    start=1; end=n
    while (start<=end && lines[start] ~ /^[ \t]*$/) start++
    while (end>=start && lines[end] ~ /^[ \t]*$/) end--
    if (end < start) exit 1
    for (i=start; i<=end; i++) print lines[i]
  }
' "$file"; then
  echo "no CHANGELOG section for $ver" >&2
  exit 1
fi
