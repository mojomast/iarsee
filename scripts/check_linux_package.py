"""Check desktop integration and runtime files under a dpkg-deb -x destination.

Run alongside check_desktop.py on a stationary CI extraction. No installed
applications, icon themes, environment search paths or GUI services are used.
"""

import argparse
import configparser
from pathlib import Path
import stat
import struct
import sys
import tomllib
import xml.etree.ElementTree as ET


def unlinked_stat(path):
    info = path.lstat()
    if (stat.S_ISLNK(info.st_mode)
            or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError(f"Linked package path: {path}")
    return info


def inventory(root):
    # package.sh installs no links in the Debian tree. Check even unreferenced
    # entries, and never descend through a link or open a special file.
    for parent in reversed(root.parents):
        unlinked_stat(parent)
    if not stat.S_ISDIR(unlinked_stat(root).st_mode):
        raise ValueError(f"Expected a Debian extraction directory: {root}")
    files = {}
    pending = [root]
    while pending:
        for path in pending.pop().iterdir():
            info = unlinked_stat(path)
            if stat.S_ISDIR(info.st_mode):
                pending.append(path)
            elif stat.S_ISREG(info.st_mode):
                files[path.relative_to(root).as_posix()] = info
            else:
                raise ValueError(f"Special package entry: {path}")
    return files


def check_desktop(path):
    desktop = configparser.ConfigParser(interpolation=None, delimiters=("=",),
                                        comment_prefixes=("#",))
    desktop.optionxform = str
    desktop.read_string(path.read_text(encoding="utf-8"), source=str(path))
    if desktop.defaults() or "Desktop Entry" not in desktop:
        raise ValueError(f"Expected explicit [Desktop Entry] settings in {path}")
    entry = desktop["Desktop Entry"]
    expected = {"Type": "Application", "Name": "iarsee", "Exec": "iarsee",
                "Icon": "iarsee", "Terminal": "false", "StartupWMClass": "iarsee"}
    for key, value in expected.items():
        if entry.get(key) != value:
            raise ValueError(f"{path}: expected {key}={value}")
    for key, value in (("TryExec", "iarsee"), ("Hidden", "false"), ("NoDisplay", "false")):
        if entry.get(key, value) != value:
            raise ValueError(f"{path}: unexpected {key}")


def check(root):
    files = inventory(root)

    def require(name, *, executable=False):
        info = files.get(name)
        if not info or not info.st_size:
            raise ValueError(f"Missing or empty package file: {name}")
        path = root / name
        if executable:
            if stat.S_IMODE(info.st_mode) != 0o755:
                raise ValueError(f"Expected executable mode 0755: {name}")
            with path.open("rb") as stream:
                if stream.read(4) != b"\x7fELF":
                    raise ValueError(f"Expected an ELF executable: {name}")
        return path

    require("usr/bin/iarsee", executable=True)
    desktop = require("usr/share/applications/iarsee.desktop")
    check_desktop(desktop)
    metadata = require("usr/share/metainfo/io.github.mojomast.iarsee.appdata.xml")
    component = ET.parse(metadata).getroot()
    if (component.findtext("id") != "io.github.mojomast.iarsee"
            or component.findtext("launchable[@type='desktop-id']") != desktop.name):
        raise ValueError(f"AppStream must identify iarsee and launch {desktop.name}: {metadata}")
    latest = component.find("releases/release")
    if latest is None or latest.get("version") != "0.2.1-alpha.1" or latest.get("type") != "development":
        raise ValueError(f"Expected AppStream development release 0.2.1-alpha.1 first: {metadata}")

    icons = "usr/share/icons/hicolor"
    svg = require(f"{icons}/scalable/apps/iarsee.svg")
    if ET.parse(svg).getroot().tag != "{http://www.w3.org/2000/svg}svg":
        raise ValueError(f"Expected an SVG icon: {svg}")
    for size in (48, 64, 128, 256):
        png = require(f"{icons}/{size}x{size}/apps/iarsee.png")
        header = b"\x89PNG\r\n\x1a\n" + struct.pack(">I4sII", 13, b"IHDR", size, size)
        with png.open("rb") as stream:
            if stream.read(len(header)) != header:
                raise ValueError(f"Expected a {size}x{size} PNG icon: {png}")

    resources = "usr/share/iarsee"
    for name in ("assets/iarsee.png", "assets/OFL.txt", "docs/NOTICES.txt",
                 "catalog/maple/package.toml", "catalog/maple/plugin.toml", "catalog/maple/maple.wat",
                 "plugins/app.wit", "plugins/command.wit", "plugins/iarsee.wit"):
        require(f"{resources}/{name}")
    for theme in ("aurora", "ember", "graphite", "orbit", "paper", "vermont", "ritz",
                  "after-hours", "arcade", "candy", "electric-dreams", "green-machine",
                  "mainframe", "millennium", "personal-space", "treehouse", "workbench"):
        require(f"{resources}/themes/{theme}.json")
    for demo in ("gravity", "ready", "switches", "pixel"):
        require(f"{resources}/demos/ready-board/{demo}.json")
    native = ("poll", "spark", "beacon")
    for app in (*native, "message-counter", "pulse", "tally", "faq", "quiz", "studio", "traffic"):
        folder = f"{resources}/plugins/{app}"
        manifest = require(f"{folder}/plugin.toml")
        with manifest.open("rb") as stream:
            spec = tomllib.load(stream)
        target = app
        if app not in native:
            target = "counter.wat" if app == "message-counter" else f"{app}.wat"
        if spec.get("id") != app or spec.get("component") != target:
            raise ValueError(f"{manifest}: expected {app} to select {target}")
        require(f"{folder}/{target}", executable=app in native)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="extraction directory containing usr/")
    args = parser.parse_args(argv)
    try:
        check(args.root)
    except (OSError, ValueError, configparser.Error, ET.ParseError, LookupError) as exc:
        print(f"Linux package check failed: {exc}", file=sys.stderr)
        return 1
    print(f"Linux package check passed: {args.root}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
