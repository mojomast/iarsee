"""Run with python -I -S -B scripts/test_renaissance_themes.py -v."""

import json
from pathlib import Path
import re
import unittest
import warnings


THEMES = Path(__file__).resolve().parents[1] / "themes"
# Filename, display name, current minimum text/border hover ratio (rounded down).
PACKS = {
    "after-hours.json": ("After Hours", 3.71),
    "arcade.json": ("Arcade", 3.81),
    "candy.json": ("Candy", 3.30),
    "electric-dreams.json": ("Electric Dreams", 3.70),
    "green-machine.json": ("Green Machine", 3.68),
    "mainframe.json": ("Mainframe", 3.34),
    "millennium.json": ("Millennium", 3.66),
    "personal-space.json": ("Personal Space", 3.25),
    "treehouse.json": ("Treehouse", 2.99),
    "workbench.json": ("Workbench", 2.34),
}
BADGE_HOVER_FLOORS = {"Candy": 4.47, "Millennium": 4.44, "Personal Space": 4.38}
BACKGROUNDS = ("bg", "surface", "raised")
FOREGROUNDS = ("text", "muted", "accent", "secondary", "danger", "warning")
COLORS = BACKGROUNDS + FOREGROUNDS + ("border",)


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON key")
    return result


def load(path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)


def resolve(pack, value):
    """These standalone packs use field references, without inheritance or custom tokens."""
    seen = set()
    while isinstance(value, str) and value.startswith("$"):
        field = value[1:]
        if field not in COLORS or field in seen:
            raise ValueError(f"unknown or cyclic color reference: {value}")
        seen.add(field)
        value = pack[field]
    if not isinstance(value, str) or not re.fullmatch(r"#[0-9a-fA-F]{6}", value):
        raise ValueError(f"invalid color: {value!r}")
    return bytes.fromhex(value[1:])


def tint(color, base, alpha):
    return tuple((a * alpha + b * (255 - alpha)) / 255 for a, b in zip(color, base))


def luminance(rgb):
    def linear(channel):
        x = channel / 255
        return x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4

    r, g, b = map(linear, rgb)
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def contrast(a, b):
    low, high = sorted((luminance(a), luminance(b)))
    return (high + 0.05) / (low + 0.05)


class RenaissanceThemes(unittest.TestCase):
    def test_files_and_names(self):
        files = {p.name: p for p in THEMES.iterdir() if p.is_file() and p.suffix.lower() == ".json"}
        self.assertEqual(len(PACKS), 10)
        self.assertEqual(set(PACKS) - files.keys(), set())
        names = [load(path)["name"].casefold() for path in files.values()]
        self.assertEqual(len(names), len(set(names)), "duplicate theme name")
        for filename, (name, _) in PACKS.items():
            with self.subTest(filename=filename):
                self.assertEqual(load(files[filename])["name"], name)

    def test_standalone_schema(self):
        for filename in PACKS:
            with self.subTest(filename=filename):
                p = load(THEMES / filename)
                fields = {*COLORS, "version", "name", "artwork", "font_size", "radius", "motion_ms", "nicks"}
                if filename == "treehouse.json":
                    fields.add("vermont_season")
                    self.assertEqual(p["vermont_season"], "summer")
                self.assertEqual(set(p), fields)
                art = {"treehouse.json": "vermont", "after-hours.json": "ritz"}
                self.assertEqual(p["artwork"], art.get(filename, "classic"))
                self.assertIs(type(p["version"]), int)
                self.assertEqual(p["version"], 1)
                for key, low, high in (("font_size", 8, 48), ("radius", 0, 32), ("motion_ms", 0, 10000)):
                    self.assertIn(type(p[key]), (int, float), key)
                    self.assertTrue(low <= p[key] <= high, key)
                self.assertIs(type(p["motion_ms"]), int)
                self.assertIsInstance(p["nicks"], list)
                self.assertTrue(1 <= len(p["nicks"]) <= 256)
                for field in COLORS:
                    resolve(p, p[field])
                for nick in p["nicks"]:
                    resolve(p, nick)

    def check_pair(self, label, foreground, background, minimum=4.5):
        with self.subTest(pair=label):
            ratio = contrast(foreground, background)
            self.assertGreaterEqual(ratio, minimum, f"{label}: {ratio:.4f}:1 requires {minimum}:1")

    def test_palette_contrast(self):
        for filename in PACKS:
            with self.subTest(filename=filename):
                p = load(THEMES / filename)
                for base in BACKGROUNDS:
                    bg = resolve(p, p[base])
                    for key in FOREGROUNDS:
                        self.check_pair(f"{key}/{base}", resolve(p, p[key]), bg, 7 if key == "text" else 4.5)
                    self.check_pair(f"border/{base}", resolve(p, p["border"]), bg, 3)
                    for i, nick in enumerate(p["nicks"]):
                        self.check_pair(f"nick[{i}]/{base}", resolve(p, nick), bg)

    def test_display_contrast(self):
        for filename, (name, button_floor) in PACKS.items():
            with self.subTest(filename=filename):
                p = load(THEMES / filename)
                c = {key: resolve(p, p[key]) for key in COLORS}
                accent, secondary = c["accent"], c["secondary"]
                # channel.rs primary controls; shell.rs mentions and sidebar rows.
                self.check_pair("primary / mention", c["bg"], accent)
                self.check_pair("primary hover", c["bg"], secondary)
                self.check_pair("selected channel", accent, tint(accent, c["surface"], 26))
                self.check_pair("unread badge", secondary, tint(secondary, c["surface"], 38))
                # timeline.rs and chat_window.rs highlight messages with dim(accent, 20).
                highlight = tint(accent, c["bg"], 20)
                for key in FOREGROUNDS:
                    self.check_pair(f"{key}/highlight", c[key], highlight)
                for i, nick in enumerate(p["nicks"]):
                    self.check_pair(f"nick[{i}]/highlight", resolve(p, nick), highlight)

                # Existing UI hover exceptions: report AA gaps and reject further loss.
                # channel.rs uses border as a fill; ui.rs tap() switches to raised.
                for label, fg, bg, floor in (
                    ("secondary button hover", c["text"], c["border"], button_floor),
                    ("unread hover", secondary, tint(secondary, c["raised"], 38),
                     BADGE_HOVER_FLOORS.get(name, 4.5)),
                ):
                    ratio = contrast(fg, bg)
                    if ratio < 4.5:
                        warnings.warn(f"{name} {label}: {ratio:.3f}:1 below 4.5:1", UserWarning)
                    self.check_pair(label, fg, bg, floor)


if __name__ == "__main__":
    unittest.main()
