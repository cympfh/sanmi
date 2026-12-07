#!/usr/bin/env python3
"""Render the input-mode icons (あ / 中 / A, and the grey A of "off") used by the taskbar indicator.

Same teal rounded square as `sanmi.ico`, with one white glyph in Noto Sans
CJK Bold (SIL OFL 1.1; only the rendered pixels are shipped). Each size is
drawn at 16x and reduced, then the glyph is centred on its ink box so it
stays optically centred at 16px.

Needs Pillow, icoutils (`icotool`) and the Noto Sans CJK font.
"""
from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent
FONT = "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc"
TEAL = (0x00, 0x6E, 0x96, 255)
GREY = (0x6B, 0x72, 0x80, 255)  # the "off" chip
WHITE = (255, 255, 255, 255)
SIZES = (16, 20, 24, 32, 40, 48)  # what the tray asks for; no 256 (keeps the DLL small)
SS = 16  # supersampling

# name, glyph, font index in the TTC (JP = 0, SC = 2), glyph height / icon,
# chip color. "off" is the keyboard closed (the IME is off): a grey "A".
MODES = [
    ("ja", "あ", 0, 0.70, TEAL),
    ("zh", "中", 2, 0.70, TEAL),
    ("en", "A", 0, 0.64, TEAL),
    ("off", "A", 0, 0.64, GREY),
]


def chip(n: int, color=TEAL) -> Image.Image:
    """The rounded square at n px (radius 2.5/16 of the side)."""
    big = n * SS
    r = 2.5 / 16 * big
    m = Image.new("L", (big, big), 0)
    ImageDraw.Draw(m).rounded_rectangle((0, 0, big - 1, big - 1), r, fill=255)
    m = m.resize((n, n), Image.LANCZOS)
    im = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    im.paste(Image.new("RGBA", (n, n), color), (0, 0), m)
    return im


def glyph_layer(n: int, ch: str, index: int, height: float) -> Image.Image:
    big = n * SS
    target = height * big
    font = ImageFont.truetype(FONT, int(big * 0.8), index=index)
    # scale the font so the ink height of the glyph matches `target`
    l, t, r, b = font.getbbox(ch)
    size = int(big * 0.8 * target / (b - t))
    font = ImageFont.truetype(FONT, size, index=index)
    l, t, r, b = font.getbbox(ch)
    layer = Image.new("L", (big, big), 0)
    d = ImageDraw.Draw(layer)
    d.text(((big - (r - l)) / 2 - l, (big - (b - t)) / 2 - t), ch, font=font, fill=255)
    return layer.resize((n, n), Image.LANCZOS)


def render(ch: str, index: int, height: float, n: int, color=TEAL) -> Image.Image:
    im = chip(n, color)
    glyph = glyph_layer(n, ch, index, height)
    im.paste(Image.new("RGBA", (n, n), WHITE), (0, 0), glyph)
    return im


def main() -> None:
    """Writes mode-{ja,zh,en,off}.ico; with an argument, also a preview PNG."""
    preview = Image.new("RGBA", (len(MODES) * 300, 360), (255, 255, 255, 255))
    dark = Image.new("RGBA", (len(MODES) * 300, 60), (32, 32, 32, 255))
    preview.paste(dark, (0, 300))
    with tempfile.TemporaryDirectory() as tmp:
        for k, (name, ch, index, height, color) in enumerate(MODES):
            pngs = []
            for n in SIZES:
                dest = Path(tmp) / f"{name}-{n}.png"
                render(ch, index, height, n, color).save(dest)
                pngs.append(str(dest))
            ico = ROOT / f"mode-{name}.ico"
            subprocess.check_call(["icotool", "-c", "-b", "32", "-o", str(ico), *pngs])
            print(f"wrote {ico}")
            preview.paste(render(ch, index, height, 256, color), (k * 300 + 22, 22))
            for j, n in enumerate((16, 24, 32)):
                small = render(ch, index, height, n, color)
                preview.paste(small, (k * 300 + 60 + j * 70, 312 + (32 - n) // 2 - 4), small)
    if len(sys.argv) > 1:
        preview.save(sys.argv[1])


if __name__ == "__main__":
    main()
