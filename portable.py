"""Assemble the Windows preview from explicit build outputs and tracked resources."""
import argparse
from hashlib import sha256
from pathlib import Path
import subprocess
from zipfile import ZipFile, ZIP_DEFLATED


NAME = "iarsee-0.2.1-alpha.1-Renaissance-Windows-x64"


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
        "themes", "sdk", "demos/duet", "docs/screenshots", "catalog",
    ]).decode().strip("\0").split("\0")
    # Required even when assembling a development ZIP before the first commit.
    for leaf in ("README.md", "gravity.json", "ready.json", "switches.json", "pixel.json"):
        name = f"demos/ready-board/{leaf}"
        if name not in resources:
            resources.append(name)
    for app in ("quiz", "traffic", "studio", "faq"):
        for leaf in ("plugin.toml", f"{app}.wat"):
            name = f"plugins/{app}/{leaf}"
            if name not in resources:
                resources.append(name)
    for name in resources:
        if name:
            yield name, Path(name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--development", action="store_true", help="Build a separate test archive")
    development = parser.parse_args().development
    folder = "iarsee-windows-dev" if development else NAME
    dest = (Path("target") if development else Path()) / (folder + ".zip")
    sources = list(files())
    # Detect Windows path collisions case-insensitively. Keep exact archive
    # spellings for the SDK manifests and other required portable resources.
    windows_names = set()
    for name, src in sources:
        if not src.is_file() or src.is_symlink() or name.lower() in windows_names:
            raise ValueError(f"Missing, linked or duplicate release file: {src}")
        if name.endswith(".exe"):
            data = src.read_bytes().lower().replace(b"\\", b"/")
            home = Path.home().as_posix().lower()
            if home.encode() in data or home.encode("utf-16le") in data:
                raise ValueError(f"Local build paths in {name}; run build_preview.py")
        windows_names.add(name.lower())
    required = {
        *(f"sdk/{leaf}" for leaf in (
            "Cargo.toml", "Cargo.lock", "README.md", "QUICKSTART.md", "src/lib.rs", "src/shared.rs",
            "src/host.rs", "src/host/tests.rs",
            "src/lifecycle.rs", "src/transfer.rs", "examples/shared_boards.rs",
            "examples/shared_decisions.rs", "examples/lifecycle_review.rs",
            "examples/permission_journey.rs", "examples/shared_notes.rs",
            "src/shared/poll.rs", "src/shared/pixel_board.rs", "src/shared/checklist.rs",
            "src/shared/sequencer.rs", "examples/shared_poll.rs", "examples/shared_sequencer.rs",
            "examples/shared_dashboard.rs", "tests/shared.rs", "tests/checkpoints.rs")),
        *(f"themes/{theme}.json" for theme in
          ("after-hours", "arcade", "aurora", "candy", "electric-dreams", "ember",
           "graphite", "green-machine", "mainframe", "millennium", "orbit", "paper",
           "personal-space", "ritz", "treehouse", "vermont", "workbench")),
        *(f"plugins/{app}/plugin.toml" for app in
          ("message-counter", "pulse", "tally", "quiz", "traffic", "studio", "faq",
           "poll", "spark", "beacon")),
        *(f"catalog/maple/{leaf}" for leaf in ("plugin.toml", "package.toml", "maple.wat")),
    }
    missing = required - {name for name, _ in sources}
    if missing:
        raise ValueError(f"Missing release resources: {sorted(missing)}")
    if any(name.startswith("plugins/maple/") for name in windows_names):
        raise ValueError("Maple must remain an optional catalog package")
    with ZipFile(dest, "w", compression=ZIP_DEFLATED, compresslevel=9) as archive:
        for name, src in sources:
            archive.write(src, f"{folder}/{name}")
    checksum = sha256(dest.read_bytes()).hexdigest()
    dest.with_suffix(".zip.sha256").write_text(f"{checksum}  {dest.name}\n", encoding="ascii")
    print(f"{dest}: {len(sources)} files, SHA-256 {checksum}")


if __name__ == "__main__":
    main()
