#!/usr/bin/env python3
"""Render the sanmi language-mix icon to PNG and a multi-size ICO."""
from __future__ import annotations

import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SIZES_SM = (16, 20, 24, 32, 48)
SIZES_ALL = (16, 20, 24, 32, 48, 256)


def rsvg(svg: Path, px: int, dest: Path) -> None:
    subprocess.check_call(
        ["rsvg-convert", "-w", str(px), "-h", str(px), "-o", str(dest), str(svg)]
    )


def main() -> None:
    sources = {s: ROOT / "sanmi-sm.svg" for s in SIZES_SM}
    sources[256] = ROOT / "sanmi-lg.svg"
    pngs = []
    for px in SIZES_ALL:
        dest = ROOT / f"sanmi-{px}.png"
        rsvg(sources[px], px, dest)
        pngs.append(dest)
        print(f"wrote {dest}")
    ico = ROOT / "sanmi.ico"
    subprocess.check_call(["icotool", "-c", "-o", str(ico), *[str(p) for p in pngs]])
    print(f"wrote {ico}")
    # RGBA dump for the settings window icon (32x32, no extra crate).
    try:
        from PIL import Image

        raw = ROOT / "sanmi-32.rgba"
        raw.write_bytes(Image.open(ROOT / "sanmi-32.png").convert("RGBA").tobytes())
        print(f"wrote {raw}")
    except ImportError:
        print("Pillow not found; skipped sanmi-32.rgba")


if __name__ == "__main__":
    main()
