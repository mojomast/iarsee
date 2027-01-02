"""Verify a stationary local portable.py ZIP against an independent reviewed SHA-256.

Print JSON without extracting or launching anything. The reviewed digest covers
all bytes, including optional resources. Structural checks cover required files;
they do not establish provenance, code safety or runtime behavior.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import stat
import sys
import zipfile
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_packaged_sdk as sdk


NATIVE = ("poll", "spark", "beacon")
WORKERS = ("message-counter", "pulse", "tally", "quiz", "traffic", "studio", "faq")
REQUIRED = {
    "iarsee.exe", "NOTICES.txt", "BEACON-NOTICES.txt", "SDK-NOTICES.txt",
    "README.md", "GUIDE.md", "assets/OFL.txt", "assets/iarsee.png",
    "plugins/app.wit", "plugins/command.wit", "plugins/iarsee.wit",
    "demos/duet/plugin.toml", "demos/ready-board/README.md",
    *(f"plugins/{app}/plugin.toml" for app in NATIVE + WORKERS),
    *(f"plugins/{app}/{app}.exe" for app in NATIVE),
    *(f"plugins/{app}/{app.removeprefix('message-')}.wat" for app in WORKERS),
    *(f"catalog/maple/{leaf}" for leaf in ("maple.wat", "plugin.toml", "package.toml")),
    *(f"demos/ready-board/{demo}.json" for demo in ("gravity", "ready", "switches", "pixel")),
    *(f"themes/{theme}.json" for theme in
      ("aurora", "ember", "graphite", "orbit", "paper", "vermont", "ritz",
       "after-hours", "arcade", "candy", "electric-dreams", "green-machine",
       "mainframe", "millennium", "personal-space", "treehouse", "workbench")),
    *(f"sdk/{name}" for name in sdk.FILES),
}
RESERVED = {"CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"} | {
    f"{prefix}{digit}" for prefix in ("COM", "LPT") for digit in "0123456789¹²³"}


def inventory(archive, root):
    entries = archive.infolist()
    if len(entries) > 10000 or sum(e.file_size for e in entries) > 2 * 1024**3:
        raise ValueError("ZIP exceeds portable size limits")
    files = {}
    paths = {}
    for entry in entries:
        name = entry.orig_filename
        parts = name.split("/")
        # portable.py emits regular files only. Track implicit directories too.
        if (len(parts) < 2 or parts[0] != root or name != entry.filename
                or re.search(r'[\\:<>"|?*\x00-\x1f]', name)
                or any(not p or p.endswith((" ", ".")) or
                       p.split(".")[0].rstrip().upper() in RESERVED for p in parts)):
            raise ValueError(f"Invalid Windows path: {name!r}")
        if (stat.S_IFMT(entry.external_attr >> 16) not in (0, stat.S_IFREG)
                or entry.external_attr & (stat.FILE_ATTRIBUTE_REPARSE_POINT |
                                          stat.FILE_ATTRIBUTE_DIRECTORY)
                or entry.flag_bits & 1 or not entry.file_size
                or entry.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)):
            raise ValueError(f"Empty or unsupported ZIP entry: {name}")
        for i in range(2, len(parts) + 1):
            path = "/".join(parts[1:i])
            key = path.casefold()
            directory = i < len(parts)
            if key in paths and (not directory or paths[key] != (path, True)):
                raise ValueError(f"Windows path collision: {name}")
            paths[key] = (path, directory)
        relative = "/".join(parts[1:])
        if (parts[-1].casefold() == "iarsee.exe" and relative != "iarsee.exe"
                or relative.casefold().startswith("plugins/maple/")):
            raise ValueError(f"Unexpected portable entry: {name}")
        files[relative] = entry
    sdk.zip_files(archive)
    missing = REQUIRED - files.keys()
    if missing:
        raise ValueError("Missing package files: " + ", ".join(sorted(missing)))
    return files


def digest(stream):
    checksum = sha256()
    size = 0
    while chunk := stream.read(1024 * 1024):
        checksum.update(chunk)
        size += len(chunk)
    return checksum.hexdigest(), size


def check(archive, reviewed, sidecar=None):
    if not re.fullmatch("[0-9a-fA-F]{64}", reviewed):
        raise ValueError("Expected a 64-digit reviewed SHA-256 hex digest")
    if archive.suffix.lower() != ".zip":
        raise ValueError("Expected a Windows ZIP")
    sidecar = sidecar or archive.with_name(archive.name + ".sha256")
    for path in (archive, sidecar):
        if not stat.S_ISREG(sdk.checked_mode(path)):
            raise ValueError(f"Expected a regular file: {path}")
    with sidecar.open("rb") as stream:
        text = stream.read(4097).decode("ascii")
    line = text.removesuffix("\r\n") if text.endswith("\r\n") else text.removesuffix("\n")
    if line[:64].lower() != reviewed.lower() or line[64:] != "  " + archive.name:
        raise ValueError("Sidecar must match reviewed SHA-256 and ZIP filename")
    with archive.open("rb") as stream:
        checksum, size = digest(stream)
        if checksum != reviewed.lower():
            raise ValueError("ZIP differs from reviewed SHA-256")
        with zipfile.ZipFile(stream) as package:
            files = inventory(package, archive.stem)
            total = 0
            for name, entry in files.items():
                # Reading through EOF verifies the ZIP CRC even for optional files.
                with package.open(entry) as member:
                    value, count = digest(member)
                if count != entry.file_size:
                    raise ValueError(f"Truncated entry: {name}")
                total += count
                if name == "iarsee.exe":
                    executable = value
    return {
        "ok": True, "archive": archive.name, "archive_sha256": checksum,
        "archive_bytes": size, "uncompressed_bytes": total, "file_count": len(files),
        "sdk_file_count": len(sdk.FILES),
        "executable_count": sum(name.lower().endswith(".exe") for name in files),
        "executable_bytes": files["iarsee.exe"].file_size, "executable_sha256": executable,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--reviewed-sha256", required=True, help="Independent SHA-256 of the ZIP")
    parser.add_argument("--sidecar", type=Path, help="Defaults to <archive>.sha256")
    args = parser.parse_args()
    try:
        result = check(args.archive, args.reviewed_sha256, args.sidecar)
    except (OSError, ValueError, EOFError, RuntimeError, zipfile.BadZipFile, zlib.error) as error:
        print(json.dumps({"ok": False, "error": str(error)}))
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
