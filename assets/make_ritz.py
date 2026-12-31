"""Draw the original Ritz release card at pixel resolution. Requires Pillow."""
from pathlib import Path
from random import Random
from PIL import Image, ImageDraw

W, H = 352, 78
rng = Random(1404)
im = Image.new("RGB", (W, H), "#101d30")
d = ImageDraw.Draw(im)
for y in range(H):
    d.line((0, y, W, y), fill=(16 + y // 4, 29 + y // 3, 48 + y // 5))
for _ in range(65):
    d.point((rng.randrange(W), rng.randrange(45)), fill=rng.choice(("#d4c8a4", "#789c9e", "#e5bc7d")))
for x in range(-4, W, 17):
    top = rng.randrange(24, 52)
    d.rectangle((x, top, x + 15, H), fill=rng.choice(("#182c36", "#213940", "#172731")))
    d.rectangle((x + 3, top - 3, x + 12, top), fill="#365057")
    for wy in range(top + 5, H, 6):
        for wx in range(x + 3, x + 14, 5):
            if rng.randrange(4):
                d.rectangle((wx, wy, wx + 1, wy + 2), fill=rng.choice(("#d4a65e", "#69a69c", "#e9c782")))
# Theater, stepped crown, vertical fluting and marquee.
d.rectangle((115, 18, 238, 77), fill="#182d32")
d.rectangle((124, 13, 229, 18), fill="#476158")
d.rectangle((137, 10, 216, 13), fill="#d9b66e")
for x in (119, 123, 228, 232):
    d.line((x, 20, x, 76), fill="#68b8aa")
d.rectangle((120, 42, 233, 65), fill="#ab7c43")
d.rectangle((124, 46, 229, 61), fill="#11232a")
# Twin fans and separate gold faces on the marquee, drawn on a 2px grid.
for x, direction in ((146, -1), (207, 1)):
    for i, length in enumerate((7, 12, 17, 12, 7)):
        y = 50 + 2 * i
        d.line((x, y, x + direction * length, y), fill="#66bdae")
    d.polygon([(x, 51), (x + 3, 54), (x, 57), (x - 3, 54)], fill="#ffe29a")
letters = (
    (30, 17, 17, 30, 20, 18, 17),
    (31, 4, 4, 4, 4, 4, 31),
    (31, 4, 4, 4, 4, 4, 4),
    (31, 1, 2, 4, 8, 16, 31),
)
for n, glyph in enumerate(letters):
    for row, bits in enumerate(glyph):
        for col in range(5):
            if bits & (16 >> col):
                x, y = 151 + n * 14 + col * 2, 47 + row * 2
                d.rectangle((x, y, x + 1, y + 1), fill=("#fff3b5" if row < 3 else "#ffc16b"))
for x in range(122, 232, 4):
    d.point((x, 43), fill="#fff0b3")
    d.point((x, 64), fill="#fff0b3")
d.rectangle((164, 67, 188, 77), fill="#09161b")
d.line((176, 67, 176, 77), fill="#d9b66e")
d.line((0, 77, W, 77), fill="#60aaa1")
# Preserve the existing lowercase iarsee wordmark.
logo = Image.open(Path(__file__).with_name("wordmark.png")).convert("RGBA")
logo.thumbnail((155, 36), Image.Resampling.LANCZOS)
im = im.convert("RGBA")
im.alpha_composite(logo, ((W - logo.width) // 2, 3))
im.convert("RGB").save(Path(__file__).with_name("ritz.png"), optimize=True)
