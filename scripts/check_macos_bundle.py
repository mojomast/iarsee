"""Check an existing iarsee.app against this checkout on macOS (Python 3.11+).

    python3 -I -S -B scripts/check_macos_bundle.py dist/macos/iarsee.app --arch universal

Reads the bundle and invokes lipo only. Run codesign verification separately.
"""

import argparse
from pathlib import Path
import plistlib
import runpy
import subprocess
import sys
import tomllib
from xml.parsers.expat import ExpatError


ROOT = Path(__file__).resolve().parents[1]
# Load only checkout code, even in isolated mode and with an unrelated cwd.
desktop = runpy.run_path(str(ROOT / "check_desktop.py"))
package = runpy.run_path(str(ROOT / "package_macos.py"))
ARCHS = {
    "universal": ("arm64", "x86_64"),
    "arm64": ("arm64",),
    "x86_64": ("x86_64",),
}
RESOURCES = (
    "README.md", "GUIDE.md", "MACOS.md", "PORTING.md", "UNIX-WORKERS.md", "CHAT-WINDOWS.md",
    "assets/OFL.txt", "assets/iarsee.png", "plugins/README.md", "plugins/app.wit",
    "plugins/command.wit", "plugins/iarsee.wit", "demos/duet/plugin.toml",
    "demos/ready-board/README.md", "demos/ready-board/gravity.json",
    "demos/ready-board/ready.json", "demos/ready-board/switches.json", "demos/ready-board/pixel.json",
)


def check_plist(path, version):
    with path.open("rb") as stream:
        info = plistlib.load(stream)
    expected = {
        "CFBundleIdentifier": "com.mojomast.iarsee",
        "CFBundleName": "iarsee",
        "CFBundleDisplayName": "iarsee",
        "CFBundleIconFile": "iarsee",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version.partition("-")[0],
        "CFBundleVersion": version.partition("-")[0],
        "CFBundleGetInfoString": f"iarsee {version} ({package['CODENAME']})",
        "LSMinimumSystemVersion": "13.0",
    }
    for key, value in expected.items():
        if info.get(key) != value:
            raise ValueError(f"{path}: expected {key} = {value!r}, got {info.get(key)!r}")


def check_icon(path):
    """Check the ICNS container and image records produced by iconutil."""
    size = path.stat().st_size
    with path.open("rb") as stream:
        header = stream.read(8)
        if len(header) != 8 or header[:4] != b"icns" or int.from_bytes(header[4:], "big") != size:
            raise ValueError(f"{path}: invalid ICNS header or file length; regenerate with iconutil")
        image = False
        while stream.tell() < size:
            start = stream.tell()
            record = stream.read(8)
            length = int.from_bytes(record[4:], "big")
            if len(record) != 8 or length < 8 or start + length > size:
                raise ValueError(f"{path}: invalid ICNS record length at offset {start}")
            if record[:4] in (b"ic07", b"ic08", b"ic09", b"ic10") and length > 8:
                image = True
            stream.seek(start + length)
        if not image:
            raise ValueError(f"{path}: missing large ICNS image; regenerate with iconutil")


def check_archs(binary, arch):
    if sys.platform != "darwin":
        raise ValueError("Run on macOS with Xcode command line tools to check architectures with lipo")
    try:
        result = subprocess.run(
            ["lipo", "-archs", str(binary.absolute())],
            capture_output=True, text=True, timeout=30,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ValueError(f"{binary}: cannot run lipo -archs; check Xcode command line tools: {exc}") from exc
    if result.returncode:
        raise ValueError(f"{binary}: lipo -archs exited {result.returncode}: {result.stderr.strip()}")
    expected = ARCHS[arch]
    if sorted(result.stdout.split()) != sorted(expected):
        raise ValueError(
            f"{binary}: expected {' '.join(expected)}, got {result.stdout.strip()!r}; "
            f"rebuild and package with --arch {arch}"
        )


def check(bundle, arch):
    with (ROOT / "Cargo.toml").open("rb") as stream:
        version = tomllib.load(stream)["package"]["version"]
    if package["VERSION"] != version or package["BUILD_VERSION"] != version.partition("-")[0]:
        raise ValueError(f"package_macos.py VERSION or BUILD_VERSION disagrees with Cargo.toml {version}")
    contents = bundle / "Contents"
    resources = contents / "Resources"
    plist = contents / "Info.plist"
    # This rejects links before reading payload files, checks Mach-O magic and
    # execute bits, plist short version and executable, themes, Maple and plugins.
    try:
        errors = desktop["check"](bundle, "macos", version)
    except (ExpatError, OverflowError, IndexError, TypeError) as exc:
        raise ValueError(f"{plist}: invalid plist: {exc}") from exc
    if errors:
        raise ValueError("\n".join(errors))
    check_plist(plist, version)
    check_icon(resources / "iarsee.icns")
    package["check_sdk_resources"](resources)
    required = [resources / name for name in RESOURCES]
    required.extend(path for path in (resources / "plugins").glob("*/*")
                    if path.suffix in (".wat", ".wasm"))
    for path in required:
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing or empty bundle resource: {path}")
    notices = resources / "NOTICES.txt"
    with notices.open(encoding="utf-8") as stream:
        heading = stream.readline().strip()
    expected = f"iarsee {version} ({package['CODENAME']}) for macOS ({arch})"
    if not heading.startswith(expected):
        raise ValueError(f"{notices}: expected notices for {expected}")

    check_archs(contents / "MacOS" / "iarsee", arch)
    for name in ("poll", "spark", "beacon"):
        check_archs(resources / "plugins" / name / name, arch)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("bundle", type=Path, help="path to the staged iarsee.app")
    parser.add_argument("--arch", choices=ARCHS, default="universal",
                        help="expected architecture from package_macos.py (default: universal)")
    args = parser.parse_args(argv)
    try:
        check(args.bundle, args.arch)
    except (OSError, ValueError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    print(f"macOS bundle passed: {args.bundle} ({args.arch}; iarsee, poll, spark, beacon)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
