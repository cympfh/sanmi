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
GREY = (0x4B, 0x51, 0x5B, 255)  # the "off" chip (dark grey: dimmed)
DIM = (0xD5, 0xD9, 0xDF, 255)  # the dimmed glyph of "off"
RED = (0xE8, 0x3A, 0x30, 255)  # the strike of "off"
WHITE = (255, 255, 255, 255)
SIZES = (16, 20, 24, 32, 40, 48)  # what the tray asks for; no 256 (keeps the DLL small)
SS = 16  # supersampling

# name, glyph, font index in the TTC (JP = 0, SC = 2), glyph height / icon,
# chip color, glyph color, strike. "off" is the keyboard closed (the IME is
# off): a dimmed grey "A" struck through by a red diagonal.
MODES = [
    ("ja", "あ", 0, 0.70, TEAL, WHITE, False),
    ("zh", "中", 2, 0.70, TEAL, WHITE, False),
    ("en", "A", 0, 0.64, TEAL, WHITE, False),
    ("off", "A", 0, 0.60, GREY, DIM, True),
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


def strike_layer(n: int) -> Image.Image:
    """A red diagonal (top-left to bottom-right) with a light halo, so it
    reads on the dark grey chip at 16 px, on light and dark taskbars."""
    big = n * SS
    halo = Image.new("L", (big, big), 0)
    core = Image.new("L", (big, big), 0)
    a, b = (0.2 * big, 0.2 * big), (0.8 * big, 0.8 * big)
    # widths in 1/16 units: core 1.6, halo 3.2
    for layer, w in ((halo, 3.2 / 16 * big), (core, 1.6 / 16 * big)):
        d = ImageDraw.Draw(layer)
        d.line((a, b), fill=255, width=int(w))
        for x, y in (a, b):
            d.ellipse((x - w / 2, y - w / 2, x + w / 2, y + w / 2), fill=255)
    halo = halo.resize((n, n), Image.LANCZOS)
    core = core.resize((n, n), Image.LANCZOS)
    out = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    out.paste(Image.new("RGBA", (n, n), WHITE), (0, 0), halo)
    out.paste(Image.new("RGBA", (n, n), RED), (0, 0), core)
    return out


def render(ch: str, index: int, height: float, n: int, color=TEAL,
           glyph_color=WHITE, strike=False) -> Image.Image:
    im = chip(n, color)
    glyph = glyph_layer(n, ch, index, height)
    im.paste(Image.new("RGBA", (n, n), glyph_color), (0, 0), glyph)
    if strike:
        sl = strike_layer(n)
        im.alpha_composite(sl)
    return im


def main() -> None:
    """Writes mode-{ja,zh,en,off}.ico; with an argument, also a preview PNG."""
    preview = Image.new("RGBA", (len(MODES) * 300, 360), (255, 255, 255, 255))
    dark = Image.new("RGBA", (len(MODES) * 300, 60), (32, 32, 32, 255))
    preview.paste(dark, (0, 300))
    with tempfile.TemporaryDirectory() as tmp:
        for k, (name, ch, index, height, color, gcolor, strike) in enumerate(MODES):
            pngs = []
            for n in SIZES:
                dest = Path(tmp) / f"{name}-{n}.png"
                render(ch, index, height, n, color, gcolor, strike).save(dest)
                pngs.append(str(dest))
            ico = ROOT / f"mode-{name}.ico"
            subprocess.check_call(["icotool", "-c", "-b", "32", "-o", str(ico), *pngs])
            print(f"wrote {ico}")
            preview.paste(render(ch, index, height, 256, color, gcolor, strike), (k * 300 + 22, 22))
            for j, n in enumerate((16, 24, 32)):
                small = render(ch, index, height, n, color, gcolor, strike)
                preview.paste(small, (k * 300 + 60 + j * 70, 312 + (32 - n) // 2 - 4), small)
    if len(sys.argv) > 1:
        preview.save(sys.argv[1])


if __name__ == "__main__":
    main()
