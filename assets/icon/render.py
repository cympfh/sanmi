#!/usr/bin/env python3
"""Render the sanmi icon (teal square, three white bars) to PNG and ICO."""
from __future__ import annotations

import subprocess
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent
TEAL = (0x00, 0x6E, 0x96, 255)
WHITE = (255, 255, 255, 255)
TRANSPARENT = (0, 0, 0, 0)
# Integer snap of the 16-unit grid in langbar.rs drawn_icon, with equal bar
# heights (the raw point-sample made the last bar shorter at 16px and 24px).
HINT = {
    16: dict(x=(3, 11), bars=[(3, 4), (7, 8), (11, 12)]),
    20: dict(x=(4, 15), bars=[(4, 5), (9, 10), (14, 15)]),
    24: dict(x=(5, 18), bars=[(5, 6), (11, 12), (17, 18)]),
    32: dict(x=(7, 24), bars=[(7, 9), (14, 16), (22, 24)]),
    48: dict(x=(10, 37), bars=[(10, 14), (21, 25), (33, 37)]),
}


def rounded_mask(n: int) -> Image.Image:
    s = n / 16.0
    r = 2.5 * s
    m = Image.new("L", (n, n), 0)
    px = m.load()
    for y in range(n):
        for x in range(n):
            fx, fy = x + 0.5, y + 0.5
            cx = min(max(fx, r), n - r)
            cy = min(max(fy, r), n - r)
            if (fx - cx) ** 2 + (fy - cy) ** 2 <= r * r:
                px[x, y] = 255
    return m


def hinted(n: int) -> Image.Image:
    mask = rounded_mask(n)
    im = Image.new("RGBA", (n, n), TRANSPARENT)
    px, m = im.load(), mask.load()
    x0, x1 = HINT[n]["x"]
    rows = {y for a, b in HINT[n]["bars"] for y in range(a, b + 1)}
    for y in range(n):
        for x in range(n):
            if m[x, y] == 0:
                continue
            px[x, y] = WHITE if (x0 <= x <= x1 and y in rows) else TEAL
    return im


def main() -> None:
    pngs: list[Path] = []
    for n in (16, 20, 24, 32, 48):
        dest = ROOT / f"sanmi-{n}.png"
        hinted(n).save(dest)
        pngs.append(dest)
        print(f"wrote {dest}")

    dest256 = ROOT / "sanmi-256.png"
    subprocess.check_call(
        ["rsvg-convert", "-w", "256", "-h", "256", "-o", str(dest256), str(ROOT / "sanmi.svg")]
    )
    pngs.append(dest256)
    print(f"wrote {dest256}")

    raw = ROOT / "sanmi-32.rgba"
    raw.write_bytes(Image.open(ROOT / "sanmi-32.png").convert("RGBA").tobytes())
    print(f"wrote {raw}")

    ico = ROOT / "sanmi.ico"
    subprocess.check_call(["icotool", "-c", "-b", "32", "-o", str(ico), *[str(p) for p in pngs]])
    print(f"wrote {ico}")


if __name__ == "__main__":
    main()
