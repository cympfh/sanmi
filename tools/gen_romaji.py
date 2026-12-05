#!/usr/bin/env python3
"""Generate data/romaji.txt: a standard (Google IME / MS-IME compatible) romaji table.

Output format is the Google IME romaji table TSV: input<TAB>output[<TAB>next].
Run: python3 tools/gen_romaji.py > crates/sanmi-engine/data/romaji.txt
"""

rows = []


def add(k, v, nxt=None):
    rows.append((k, v, nxt))


V = "aiueo"
basic = {
    "": "あいうえお",
    "k": "かきくけこ", "s": "さしすせそ", "t": "たちつてと", "n": "なにぬねの",
    "h": "はひふへほ", "m": "まみむめも", "y": "や\0ゆいぇよ", "r": "らりるれろ",
    "w": "わうぃ\0うぇを", "g": "がぎぐげご", "z": "ざじずぜぞ", "d": "だぢづでど",
    "b": "ばびぶべぼ", "p": "ぱぴぷぺぽ", "f": "ふぁふぃふふぇふぉ",
    "j": "じゃじじゅじぇじょ", "v": "ゔぁゔぃゔゔぇゔぉ", "l": "ぁぃぅぇぉ", "x": "ぁぃぅぇぉ",
    "c": "かしくせこ", "q": "くぁくぃくくぇくぉ",
}


def row_entries(kana):
    """Split a row into 5 entries. NUL marks a missing cell."""
    out = []
    for ch in kana:
        if ch == "\0":
            out.append(None)
        elif ch in "ぁぃぅぇぉゃゅょ" and out and out[-1] is not None:
            out[-1] += ch
        else:
            out.append(ch)
    return out


for c, kana in basic.items():
    entries = list("ぁぃぅぇぉ") if c in ("l", "x") else row_entries(kana)
    assert len(entries) == 5, (c, entries)
    for v, k in zip(V, entries):
        if k is not None:
            add(c + v, k)

# y-row gaps / extras
add("yi", "い")
add("ye", "いぇ")
add("wu", "う")
add("wi", "うぃ")
add("we", "うぇ")
add("whi", "うぃ")
add("whe", "うぇ")
add("wha", "うぁ")
add("who", "うぉ")
add("wyi", "ゐ")
add("wye", "ゑ")
add("si", "し")
add("shi", "し")
add("ti", "ち")
add("chi", "ち")
add("tu", "つ")
add("tsu", "つ")
add("hu", "ふ")
add("fu", "ふ")
add("zi", "じ")
add("ji", "じ")
add("ca", "か")
add("ci", "し")
add("cu", "く")
add("ce", "せ")
add("co", "こ")
add("qa", "くぁ")
add("qi", "くぃ")
add("qe", "くぇ")
add("qo", "くぉ")

# youon: consonant + y + vowel
youon = {
    "k": "き", "s": "し", "t": "ち", "n": "に", "h": "ひ", "m": "み", "r": "り",
    "g": "ぎ", "z": "じ", "j": "じ", "d": "ぢ", "b": "び", "p": "ぴ", "c": "ち", "f": "ふ", "v": "ゔ",
}
ysmall = {"a": "ゃ", "i": "ぃ", "u": "ゅ", "e": "ぇ", "o": "ょ"}
for c, base in youon.items():
    for v, sm in ysmall.items():
        add(c + "y" + v, base + sm)
for v, sm in ysmall.items():
    add("sh" + v, "し" + (sm if v != "i" else ""))
    add("ch" + v, "ち" + (sm if v != "i" else ""))
add("ja", "じゃ")
add("ju", "じゅ")
add("je", "じぇ")
add("jo", "じょ")
# th/dh/tw/dw/ts
for v, sm in ysmall.items():
    add("th" + v, "て" + sm)
    add("dh" + v, "で" + sm)
add("tsa", "つぁ")
add("tsi", "つぃ")
add("tse", "つぇ")
add("tso", "つぉ")
add("twu", "とぅ")
add("dwu", "どぅ")
add("kwa", "くぁ")
add("gwa", "ぐぁ")

# small kana
for p in ("x", "l"):
    add(p + "ya", "ゃ")
    add(p + "yu", "ゅ")
    add(p + "yo", "ょ")
    add(p + "tu", "っ")
    add(p + "tsu", "っ")
    add(p + "wa", "ゎ")
    add(p + "ka", "ヵ")
    add(p + "ke", "ヶ")

# n
add("nn", "ん")
add("n'", "ん")
add("xn", "ん")
add("n", "ん")

# sokuon: doubled consonant -> っ + consonant
for c in "bcdfghjklmpqrstvwxyz":
    add(c + c, "っ", c)

# "tch" (matcha -> まっちゃ)
for v, sm in ysmall.items():
    add("tch" + v, "っち" + (sm if v != "i" else ""))

# symbols
for k, v in [
    ("-", "ー"), (",", "、"), (".", "。"), ("[", "「"), ("]", "」"), ("~", "〜"),
    ("z/", "・"), ("z.", "…"), ("z,", "‥"), ("zh", "←"), ("zj", "↓"), ("zk", "↑"), ("zl", "→"),
    ("z-", "〜"), ("z[", "『"), ("z]", "』"),
]:
    add(k, v)

seen = {}
for k, v, n in rows:
    seen[k] = (v, n)  # later definitions win
for k, (v, n) in seen.items():
    print(f"{k}\t{v}" + (f"\t{n}" if n else ""))
