# sanmi icon

Language-mix mark: three overlapping circles (日本語 / 中国語 / English),
with あ / 中 / A at large sizes. The small (tray) render drops the glyphs
so the mark stays clear at 16px.

## Files

- `sanmi-lg.svg`, `sanmi-sm.svg` — sources
- `sanmi.ico` — 16, 20, 24, 32, 48, 256 (what Windows actually uses)
- `sanmi-*.png` — the same sizes, for previews and the settings window
- `render.py` — rebuilds the PNG and ICO from the SVG

## Rebuild

Needs `rsvg-convert` (librsvg) and `icotool` (icoutils).

```
python3 assets/icon/render.py
```
