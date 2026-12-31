"""Draw the Vermont release card at pixel resolution. Requires Pillow."""
from pathlib import Path
from random import Random

from PIL import Image, ImageDraw

W, H = 352, 78
rng = Random(113)  # Keep the sky deterministic across rebuilds.
im = Image.new("RGB", (W, H))
draw = ImageDraw.Draw(im)

# An autumn dusk over layered Green Mountain silhouettes.
for y in range(H):
    t = y / (H - 1)
    color = tuple(round(a + (b - a) * t) for a, b in
                  zip((26, 35, 70), (240, 159, 119)))
    draw.line((0, y, W, y), fill=color)
for _ in range(55):
    x, y = rng.randrange(W), rng.randrange(32)
    draw.point((x, y), fill=rng.choice(("#f8d9bf", "#abc8d8", "#e8b0a1")))
draw.ellipse((286, 8, 308, 30), fill="#ffe4a9")
draw.polygon([(0, 51), (31, 38), (57, 47), (92, 30), (124, 46),
              (153, 35), (184, 48), (221, 29), (260, 46), (292, 37),
              (320, 47), (352, 34), (352, 78), (0, 78)], fill="#626b79")
draw.polygon([(0, 56), (38, 46), (70, 55), (110, 42), (148, 57),
              (185, 45), (225, 56), (265, 42), (306, 55), (352, 45),
              (352, 78), (0, 78)], fill="#394e56")
draw.polygon([(0, 66), (49, 56), (102, 62), (154, 54), (207, 63),
              (255, 52), (307, 61), (352, 53), (352, 78), (0, 78)],
             fill="#263f3b")
# Lake, shoreline and a tiny red covered bridge.
draw.polygon([(94, 68), (249, 63), (283, 78), (48, 78)], fill="#629391")
for x, y, length in [(83, 74, 19), (127, 70, 16), (182, 75, 28),
                     (227, 68, 14), (248, 76, 12)]:
    draw.line((x, y, x + length, y), fill="#a6c3a6")
draw.rectangle((128, 59, 180, 68), fill="#782f35")
draw.polygon([(124, 59), (132, 53), (177, 53), (185, 59)], fill="#d17858")
draw.line((127, 59, 183, 59), fill="#f0b17b")
draw.rectangle((136, 61, 147, 67), fill="#292e35")
draw.rectangle((160, 61, 171, 67), fill="#292e35")
draw.line((130, 68, 182, 68), fill="#efd09a")

# Foreground maples and pines frame the scene.
def maple(x, y, color):
    draw.rectangle((x - 1, y - 10, x + 1, y), fill="#302d2e")
    for dx, dy, r in [(-5, -14, 4), (0, -18, 5), (5, -14, 4), (0, -12, 5)]:
        draw.rectangle((x + dx - r, y + dy - r // 2,
                        x + dx + r, y + dy + r // 2), fill=color)
    draw.line((x - 6, y - 17, x - 2, y - 17), fill="#ffcf80")

def pine(x, y, h):
    draw.rectangle((x - 1, y - h, x + 1, y), fill="#202f2e")
    for i in range(3, h, 3):
        draw.polygon([(x, y - h + i - 4), (x - i // 3, y - h + i + 2),
                      (x + i // 3, y - h + i + 2)], fill="#1b3832")

for x, y, color in [(18, 76, "#bc573e"), (40, 78, "#df8a42"),
                    (311, 78, "#c75a38"), (339, 76, "#dc963f")]:
    maple(x, y, color)
for x, y, h in [(5, 78, 33), (65, 78, 21), (291, 78, 24), (350, 78, 31)]:
    pine(x, y, h)

# Original wordmark, preserved as an existing project asset.
logo = Image.open(Path(__file__).with_name("wordmark.png")).convert("RGBA")
logo.thumbnail((183, 43), Image.Resampling.LANCZOS)
im = im.convert("RGBA")
left = (W - logo.width) // 2
shadow = Image.new("RGBA", logo.size, "#182032")
im.paste(shadow, (left + 1, 5), logo.getchannel("A"))
im.alpha_composite(logo, (left, 4))
im.convert("RGB").save(Path(__file__).with_name("vermont.png"), optimize=True)
