"""Assemble the Windows preview from explicit build outputs and tracked resources."""
from hashlib import sha256
from pathlib import Path
import subprocess
from zipfile import ZipFile, ZIP_DEFLATED


NAME = "iarsee-0.1.0-preview-Genesis"


def files():
    yield "iarsee.exe", Path("target/release/iarsee.exe")
    for app in ("poll", "spark", "beacon"):
        if app == "beacon":
            exe = Path("target/beacon/release/beacon.exe")
            manifest = Path("sdk/beacon/plugin.toml")
        else:
            exe = Path(f"target/sdk/release/examples/{app}.exe")
            manifest = Path(f"sdk/{app}.toml")
        yield f"plugins/{app}/{app}.exe", exe
        yield f"plugins/{app}/plugin.toml", manifest
    for name in ("NOTICES.txt", "BEACON-NOTICES.txt", "SDK-NOTICES.txt"):
        yield name, Path("target") / name
    resources = subprocess.check_output([
        "git", "ls-files", "-z", "--", "*.md", "assets/OFL.txt", "assets/iarsee.png", "plugins",
        "themes", "sdk", "demos/duet", "docs/screenshots",
    ]).decode().strip("\0").split("\0")
    for name in resources:
        if name:
            yield name, Path(name)


def main():
    dest = Path(NAME + ".zip")
    sources = list(files())
    names = set()
    for name, src in sources:
        if not src.is_file() or src.is_symlink() or name.lower() in names:
            raise ValueError(f"Missing, linked or duplicate release file: {src}")
        if name.endswith(".exe"):
            data = src.read_bytes().lower().replace(b"\\", b"/")
            home = Path.home().as_posix().lower()
            if home.encode() in data or home.encode("utf-16le") in data:
                raise ValueError(f"Local build paths in {name}; run build_preview.py")
        names.add(name.lower())
    with ZipFile(dest, "w", compression=ZIP_DEFLATED, compresslevel=9) as archive:
        for name, src in sources:
            archive.write(src, f"{NAME}/{name}")
    checksum = sha256(dest.read_bytes()).hexdigest()
    Path(NAME + ".zip.sha256").write_text(f"{checksum}  {dest.name}\n", encoding="ascii")
    print(f"{dest}: {len(names)} files, SHA-256 {checksum}")


if __name__ == "__main__":
    main()
