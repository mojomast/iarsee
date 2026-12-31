"""Generate the Supernintendo Chalmers title card with Pillow."""
from math import cos, exp, pi, sin
from pathlib import Path
from random import Random

from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
W, H = 352, 78
random = Random(0xA120)
image = Image.new("RGB", (W, H))
pixel = image.load()
pen = ImageDraw.Draw(image)


def rgb(hex_value):
    return tuple(bytes.fromhex(hex_value.lstrip("#")))


def mix(a, b, fraction):
    amount = max(0, min(1, fraction))
    return tuple(round(left + (right - left) * amount) for left, right in zip(a, b))


def ramp(stops, y):
    for (top, a), (bottom, b) in zip(stops, stops[1:]):
        if y <= bottom:
            return mix(rgb(a), rgb(b), (y - top) / (bottom - top))
    return rgb(stops[-1][1])


# Indigo night, two phosphor trails, and a hot spot under the logo.
sky = [(0, "080a26"), (28, "14123a"), (50, "322261"),
       (65, "512669"), (72, "942f78"), (77, "252045")]
for y in range(H):
    for x in range(W):
        dither = ((x % 2) * 2 + (y % 2) * 3) / 4
        color = ramp(sky, y + dither - 10 * abs((x - W / 2) / (W / 2)))
        for trail, hue in [(42 - x * .07 + 4 * sin(x / 34), "374fc3"),
                           (16 + x * .12 + 5 * sin(x / 37), "65449b")]:
            strength = .35 + .11 * sin(x * .13) + .18 * dither
            color = mix(color, rgb(hue), exp(-((y - trail) / 4.3) ** 2) * strength)
        glow = exp(-((x - 179) / 76) ** 2 - ((y - 70) / 9) ** 2)
        color = mix(color, rgb("ff9561"), .71 * glow)
        pixel[x, y] = tuple(min(255, value // 4 * 4) for value in color)

for _ in range(222):
    x, y = random.randrange(W), random.randrange(69)
    grain = random.choice(("b3bdff", "7ddadf", "fbabcf", "ffffff"))
    pixel[x, y] = mix(pixel[x, y], rgb(grain), random.uniform(.25, .84))

for x, y, color in [(17, 16, "#f3bdff"), (39, 43, "#76ffff"), (65, 9, "#fff4ae"),
                    (285, 15, "#9fffe2"), (303, 57, "#ffd482"), (339, 45, "#fff4ae")]:
    pen.line((x - 2, y, x + 2, y), color)
    pen.line((x, y - 3, x, y + 3), color)
    pen.point((x, y), "#ffffff")

# The left moon: a miniature checkerboard sphere, in the spirit of the Boing Ball.
cx, cy, radius = 42, 31, 17
pen.ellipse((cx - 18, cy - 17, cx + 18, cy + 20), "#080b28")
for y in range(-radius, radius + 1):
    for x in range(-radius, radius + 1):
        z_squared = 1 - (x * x + y * y) / radius ** 2
        if z_squared < 0:
            continue
        z = z_squared ** .5
        index = (int((x + 12 * z + radius) / 6) + int((y - 3 * x / 8 + radius) / 6)) % 2
        face = rgb(("ffd4de", "fa386a")[index])
        shadow = rgb(("533c91", "701b68")[index])
        light = .35 + (z * .75 - x * .026 - y * .018) * .91
        color = mix(shadow, face, round(light * 7) / 7)
        pixel[cx + x, cy + y] = color
pen.line((15, 57, 30, 52), "#9b68df")
pen.line((13, 59, 20, 57), "#6d52b4")
pen.line((48, 11, 60, 7), "#cc7bce")

# Ice giant: a hand-banded disc with a three-pixel stepped Saturn ring.
cx, cy, radius = 315, 30, 13
for near in [False, True]:
    if near:
        colors = [(-18, "d6ffdc"), (-5, "7dfce5"), (2, "3eb2d0"),
                  (6, "7860d5"), (15, "342b69"), (23, "53276d")]
        for y in range(-radius, radius + 1):
            for x in range(-radius, radius + 1):
                if x * x + y * y > radius ** 2:
                    continue
                band = y + x * .36
                color = ramp(colors, band)
                if int(band) % 5 == 2:
                    color = mix(color, rgb("3845a2"), .34)
                color = mix(color, rgb("342d66"), max(0, ((x + 6) ** 2 + (y + 5) ** 2 - 148) / 540))
                pixel[cx + x, cy + y] = color
    for r, color in [(29, "#7354ba"), (26, "#aa83ec"), (23, "#ffbaf4")]:
        for i in range(140):
            angle = pi * (i / 139 + (0 if near else 1))
            x = cos(angle) * r
            y = sin(angle) * r / 5 - x * .32
            pen.point((cx + round(x), cy + round(y)), color)

# The horizon is a wireframe runway. Its dense far lines are one pixel each.
pen.line((0, 68, W - 1, 68), "#e064ae")
pen.line((30, 69, W - 31, 69), "#ffb8bd")
for y in range(70, H):
    pen.line((0, y, W - 1, y), ramp([(70, "35235c"), (77, "111538")], y))
for x in range(-112, 465, 18):
    pen.line((176 + (x - 176) // 3, 70, x, 77), "#7150a6")
for y, color in [(71, "#b15bb3"), (73, "#794eac"), (76, "#543b83")]:
    pen.line((0, y, W - 1, y), color)

# Repixel the official shapes with a stepped prism outline and dark extrusion;
# the yellow e's eyes and grin are the original hand-drawn character.
source = Image.open(HERE / "wordmark.png").convert("RGBA")
source.thumbnail((220, 62), Image.Resampling.LANCZOS)
silhouette = source.getchannel("A").point(lambda value: 255 if value >= 120 else 0)
tile = Image.new("L", (source.width + 8, source.height + 8))
tile.paste(silhouette, (4, 4))
left, top = (W - tile.width) // 2, 1
outer = tile.filter(ImageFilter.MaxFilter(7))
inner = tile.filter(ImageFilter.MaxFilter(3))
image.paste("#100925", (left, top + 4), outer)
image.paste("#140d34", (left, top), outer)
plating = Image.new("RGB", tile.size)
brush = ImageDraw.Draw(plating)
for y in range(tile.height):
    color = ramp([(0, "dcf4ff"), (17, "8ea8ff"), (26, "decaff"),
                  (43, "514b96"), (54, "f08fad"), (64, "ffbb81")], y)
    brush.line((0, y, tile.width, y), color)
image.paste(plating, (left, top), inner)
image.paste(source, (left + 4, top + 4), silhouette)

# Clipped terminal corners and the bright pixels of the letter bevel.
for x, dx in [(3, 1), (W - 4, -1)]:
    for y, dy in [(3, 1), (H - 4, -1)]:
        pen.line((x, y, x + dx * 12, y), "#85dae8")
        pen.line((x, y, x, y + dy * 7), "#85dae8")
        pen.point((x + dx * 2, y + dy * 2), "#5c5cad")
for x, y in [(71, 12), (143, 30), (206, 31), (274, 46)]:
    pen.line((x - 2, y, x + 2, y), "#fff8e9")
    pen.line((x, y - 2, x, y + 2), "#f7e2ff")
    pen.point((x, y), "#ffffff")

image.save(HERE / "chalmers.png", optimize=True)
