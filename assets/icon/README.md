# sanmi icon

Teal rounded square with three white horizontal bars. This is the mark
that `drawn_icon` in `crates/sanmi-tsf/src/langbar.rs` already painted
on the taskbar; these files are the same geometry, as a proper icon.

- Canvas is a 16-unit grid: corner radius 2.5, bars at y 3.5–5.0 /
  7.25–8.75 / 11.0–12.5 and x 3.5–12.5, fill `#006E96` and `#FFFFFF`.
- 16–48px PNGs are pixel-hinted so the three bars stay equal and
  sharp (the raw point-sample of the 16-unit grid made the bottom bar
  thinner at some sizes).
- 256px is rendered from the SVG.

## Files

- `sanmi.svg` — source
- `sanmi.ico` — 16, 20, 24, 32, 48, 256 (what Windows actually uses)
- `sanmi-*.png` — the same sizes; `sanmi-32.rgba` is the settings window icon
- `render.py` — rebuilds the PNG and ICO from the SVG / hinted grid

## Rebuild

Needs `rsvg-convert` (librsvg), `icotool` (icoutils), and Pillow.

```
python3 assets/icon/render.py
```

## Mode icons

`mode-ja.ico` (あ), `mode-zh.ico` (中), `mode-en.ico` (A) and, for the IME being
off (`[keys] toggle_ime`), `mode-off-ja.ico`, `mode-off-zh.ico` and `mode-off-en.ico`
(the same letter in dimmed grey on a dark grey chip, with a red x badge in the
bottom right corner and a light ring, so it reads on light and dark taskbars) are the
taskbar indicator's mode icon (`GUID_LBI_INPUTMODE`, shown to the left of
the sanmi mark; see `docs/design.md`). Same teal rounded square as the
mark, one white glyph in Noto Sans CJK Bold (SIL OFL 1.1; only the rendered
pixels are shipped). The solid chip keeps them legible on both light and
dark taskbars. Sizes 16, 20, 24, 32, 40, 48 (what the tray asks for).
They are embedded in `sanmi.dll` as resources 102-107 (off: 105 ja, 106 zh, 107 en).

```
python3 assets/icon/render_modes.py [preview.png]
```
