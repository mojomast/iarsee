"""Run with python -I -S -B scripts/test_renaissance_themes.py -v."""

import json
from pathlib import Path
import re
import unittest


THEMES = Path(__file__).resolve().parents[1] / "themes"
PACKS = {
    "after-hours.json": "After Hours",
    "arcade.json": "Arcade",
    "candy.json": "Candy",
    "electric-dreams.json": "Electric Dreams",
    "green-machine.json": "Green Machine",
    "mainframe.json": "Mainframe",
    "millennium.json": "Millennium",
    "personal-space.json": "Personal Space",
    "treehouse.json": "Treehouse",
    "workbench.json": "Workbench",
}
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


def palette_pairs(p):
    for base in BACKGROUNDS:
        bg = resolve(p, p[base])
        for key in FOREGROUNDS:
            yield f"{key}/{base}", (resolve(p, p[key]), bg, 7 if key == "text" else 4.5)
        yield f"border/{base}", (resolve(p, p["border"]), bg, 3)
        for i, nick in enumerate(p["nicks"]):
            yield f"nick[{i}]/{base}", (resolve(p, nick), bg)


def display_pairs(p):
    c = {key: resolve(p, p[key]) for key in COLORS}
    accent, secondary = c["accent"], c["secondary"]
    # channel.rs primary controls; shell.rs mentions and sidebar rows.
    yield "primary / mention", (c["bg"], accent)
    yield "primary hover", (c["bg"], secondary)
    yield "secondary panel and channel hover", (c["text"], c["surface"])
    selected = tint(accent, c["surface"], 26)
    yield "selected channel", (accent, selected)
    for state, base in (("surface", c["surface"]), ("raised", c["raised"]), ("selected", selected)):
        yield f"unread badge/{state}", (secondary, tint(secondary, base, 24))
    # timeline.rs and chat_window.rs highlight messages with dim(accent, 20).
    highlight = tint(accent, c["bg"], 20)
    for key in FOREGROUNDS:
        yield f"{key}/highlight", (c[key], highlight)
    for i, nick in enumerate(p["nicks"]):
        yield f"nick[{i}]/highlight", (resolve(p, nick), highlight)


class RenaissanceThemes(unittest.TestCase):
    def test_files_and_names(self):
        files = {p.name: p for p in THEMES.iterdir() if p.is_file() and p.suffix.lower() == ".json"}
        self.assertEqual(len(PACKS), 10)
        self.assertEqual(set(PACKS) - files.keys(), set())
        names = [load(path)["name"].casefold() for path in files.values()]
        self.assertEqual(len(names), len(set(names)), "duplicate theme name")
        for filename, name in PACKS.items():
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
        ratio = contrast(foreground, background)
        self.assertGreaterEqual(ratio, minimum, f"{label}: {ratio:.4f}:1 requires {minimum}:1")

    def check_themes(self, pairs):
        for filename in PACKS:
            with self.subTest(filename=filename):
                for label, pair in pairs(load(THEMES / filename)):
                    with self.subTest(pair=label):
                        self.check_pair(label, *pair)

    def test_palette_contrast(self):
        self.check_themes(palette_pairs)

    def test_display_contrast(self):
        self.check_themes(display_pairs)

    def test_reject_low_contrast_mutations(self):
        for filename in PACKS:
            p = load(THEMES / filename)
            bad_nicks = ["$bg", *p["nicks"][1:]]
            for pairs, label, changes in (
                (palette_pairs, "text/bg", {"text": "$bg"}),
                (palette_pairs, "nick[0]/bg", {"nicks": bad_nicks}),
                (display_pairs, "text/highlight", {"text": "$bg"}),
                (display_pairs, "nick[0]/highlight", {"nicks": bad_nicks}),
                (display_pairs, "primary / mention", {"accent": "$bg"}),
                (display_pairs, "primary hover", {"secondary": "$bg"}),
                (display_pairs, "secondary panel and channel hover", {"text": "$surface"}),
                (display_pairs, "unread badge/surface", {"secondary": "$surface"}),
                (display_pairs, "unread badge/raised", {"secondary": "$raised"}),
                (display_pairs, "unread badge/selected", {"secondary": "$surface"}),
            ):
                with self.subTest(filename=filename, pair=label):
                    # Resolve before asserting so invalid tokens or missing pairs fail the test.
                    pair = dict(pairs({**p, **changes}))[label]
                    with self.assertRaisesRegex(AssertionError, re.escape(label) + ":"):
                        self.check_pair(label, *pair)


if __name__ == "__main__":
    unittest.main()
