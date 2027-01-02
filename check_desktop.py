"""Read-only preflight for an unpacked Linux prefix or macOS .app (Python 3.11+)."""
import argparse
import json
import os
from pathlib import Path
import plistlib
import sys
import tomllib
import xml.etree.ElementTree as ET


RENAISSANCE = "0.2.1-alpha.1"
LEGACY_THEMES = ("aurora", "ember", "graphite", "orbit", "paper", "vermont", "ritz")
THEMES = LEGACY_THEMES + (
    "after-hours", "arcade", "candy", "electric-dreams", "green-machine",
    "mainframe", "millennium", "personal-space", "treehouse", "workbench",
)
PLUGINS = ("message-counter", "pulse", "tally", "quiz", "traffic", "studio", "faq",
           "poll", "spark", "beacon")
MACHO = {bytes.fromhex(value) for value in
         ("feedface", "cefaedfe", "feedfacf", "cffaedfe", "cafebabe", "bebafeca",
          "cafebabf", "bfbafeca")}


def check(root, platform, version):
    errors = []

    def fail(message):
        errors.append(str(message))

    def regular(path):
        if not path.is_file() or path.is_symlink():
            fail(f"missing or linked file: {path}")
            return False
        return True

    def executable(path):
        if not regular(path):
            return
        with path.open("rb") as stream:
            magic = stream.read(4)
        valid_magic = magic == b"\x7fELF" if platform == "linux" else magic in MACHO
        if not valid_magic:
            fail(f"wrong executable format: {path}")
        if os.name != "nt" and not path.stat().st_mode & 0o111:
            fail(f"no executable permission bits: {path}")

    if not root.is_dir() or root.is_symlink():
        return [f"not a real staged directory: {root}"]
    # Reject links before following any paths; release payloads must be self-contained.
    for directory, dirs, files in os.walk(root, followlinks=False):
        for name in dirs + files:
            path = Path(directory) / name
            lower = name.lower()
            if path.is_symlink():
                fail(f"linked payload entry: {path}")
            if (lower in {".packages", "data", "iarsee.sqlite3", "credentials",
                          "credentials.json", "settings.json"}
                    or lower.endswith((".sqlite", ".sqlite3", ".sqlite3-wal", ".sqlite3-shm",
                                       ".db", ".db-wal", ".db-shm"))):
                fail(f"possible user data: {path}")
    if errors:
        return errors

    if platform == "linux":
        resources = root / "share" / "iarsee"
        executable(root / "bin" / "iarsee")
        metadata = root / "share" / "metainfo" / "io.github.mojomast.iarsee.appdata.xml"
        if regular(metadata):
            try:
                releases = ET.parse(metadata).getroot().findall("./releases/release")
                if not releases or releases[0].get("version") != version:
                    fail(f"latest AppStream release must be {version}: {metadata}")
            except (ET.ParseError, OSError) as exc:
                fail(f"invalid AppStream metadata {metadata}: {exc}")
        regular(root / "share" / "applications" / "iarsee.desktop")
        regular(resources / "docs" / "NOTICES.txt")
    else:
        resources = root / "Contents" / "Resources"
        plist = root / "Contents" / "Info.plist"
        if regular(plist):
            try:
                with plist.open("rb") as stream:
                    info = plistlib.load(stream)
                if not isinstance(info, dict):
                    raise ValueError("plist root must be a dictionary")
                numeric = version.partition("-")[0]
                for key in ("CFBundleShortVersionString", "CFBundleVersion"):
                    if info.get(key) != numeric:
                        fail(f"{key} must be {numeric}: {plist}")
                if version == RENAISSANCE:
                    expected = f"iarsee {version} (Renaissance)"
                    if info.get("CFBundleGetInfoString") != expected:
                        fail(f"CFBundleGetInfoString must be {expected}: {plist}")
                if info.get("CFBundleExecutable") != "iarsee":
                    fail(f"CFBundleExecutable must select iarsee: {plist}")
            except (ValueError, OSError, plistlib.InvalidFileException) as exc:
                fail(f"invalid plist {plist}: {exc}")
        executable(root / "Contents" / "MacOS" / "iarsee")
        regular(resources / "iarsee.icns")
        regular(resources / "NOTICES.txt")

    themes = THEMES if version == RENAISSANCE else LEGACY_THEMES
    if version == "0.1.3":
        themes = LEGACY_THEMES[:-1]
    for theme in themes:
        path = resources / "themes" / f"{theme}.json"
        if regular(path):
            try:
                with path.open(encoding="utf-8") as stream:
                    json.load(stream)
            except (ValueError, OSError) as exc:
                fail(f"invalid theme {path}: {exc}")

    maple = resources / "catalog" / "maple"
    for leaf in ("plugin.toml", "maple.wat", "package.toml"):
        staged = maple / leaf
        source = Path(__file__).resolve().parent / "catalog" / "maple" / leaf
        if regular(staged) and regular(source) and staged.read_bytes() != source.read_bytes():
            fail(f"catalog file differs from signed source: {staged}")
    if (resources / "plugins" / "maple").exists():
        fail("Maple must be offered separately in the catalog")
    for plugin in PLUGINS:
        folder = resources / "plugins" / plugin
        manifest = folder / "plugin.toml"
        if not regular(manifest):
            continue
        try:
            with manifest.open("rb") as stream:
                spec = tomllib.load(stream)
            component = spec.get("component")
            if (spec.get("id") != plugin or type(spec.get("version")) is not int
                    or spec["version"] not in (1, 2, 3)):
                fail(f"unexpected id or API version: {manifest}")
            if (not isinstance(component, str) or not component or component in (".", "..")
                    or "/" in component or "\\" in component or ":" in component):
                fail(f"invalid component filename: {manifest}")
                continue
            if plugin in ("poll", "spark", "beacon"):
                if component != plugin:
                    fail(f"native component must select {plugin}, not {component}: {manifest}")
                else:
                    executable(folder / component)
            elif not component.endswith((".wat", ".wasm")):
                fail(f"Wasm component expected: {manifest}")
            else:
                regular(folder / component)
        except (OSError, tomllib.TOMLDecodeError) as exc:
            fail(f"invalid manifest {manifest}: {exc}")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("linux", "macos"))
    parser.add_argument("root", type=Path, help="Linux prefix containing bin/ and share/, or .app")
    parser.add_argument("--version", default=RENAISSANCE, help="expected release version (default: %(default)s)")
    args = parser.parse_args()
    try:
        errors = check(args.root, args.platform, args.version)
    except OSError as exc:
        errors = [str(exc)]
    for error in errors:
        print(f"ERROR: {error}", file=sys.stderr)
    if errors:
        return 1
    print(f"Preflight passed: {args.platform} {args.version}: {args.root}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
