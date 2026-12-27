"""Writes native/kernel/view_corners.hpp: Pillow's corners of `rounded_rectangle` for the sizes a LabelStyle can have."""
from pathlib import Path
from PIL import Image, ImageDraw

def draw(w, h, r, b):
    im = Image.new("L", (w, h), 0)
    ImageDraw.Draw(im).rounded_rectangle([(0, 0), (w - 1, h - 1)], radius=r, fill=1, outline=2, width=b)
    return im

pairs = sorted({(max(2, s // 4), max(1, s // 12)) for s in range(1, 73)})
rows = []
for r, b in pairs:
    n = max(r, b) + 1
    im = draw(4 * n, 4 * n, r, b)
    text = ""
    for x0, y0 in ((0, 0), (3 * n, 0), (0, 3 * n), (3 * n, 3 * n)):
        text += "".join(str(im.getpixel((x0 + x, y0 + y))) for y in range(n) for x in range(n))
    # Check that any larger box is these corners joined by straight sides.
    for w, h in ((2 * r + 4, 2 * r + 4), (8 * n + 3, 3 * n + 1)):
        other = draw(w, h, r, b)
        for y in range(h):
            for x in range(w):
                cx = x if x < n else x - w + 4 * n if x >= w - n else n + 1
                cy = y if y < n else y - h + 4 * n if y >= h - n else n + 1
                assert other.getpixel((x, y)) == im.getpixel((cx, cy)), (r, b, w, h, x, y)
    rows.append('{%d, %d, "%s"},' % (r, b, text))
Path(__file__).resolve().parents[2].joinpath("native/kernel/view_corners.hpp").write_text(
    "// Made by programs/render/rounded.py from Pillow 13.0.0: the four corners of rounded_rectangle, row by row;\n"
    "// 0 outside, 1 fill, 2 outline.\n#pragma once\nstatic const struct Corners { int radius, width; const char* pixels; } view_corners[] = {\n"
    + "\n".join(rows) + "\n};\n")
print(len(pairs))
