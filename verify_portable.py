"""Check a locally built Windows ZIP and run its Wasm and package entry points offline."""
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile
import json
import shutil
import struct
import subprocess
import sys
import tomllib

from portable import files

if not __debug__:
    raise RuntimeError("Verification requires assertions. Disable Python optimization.")

EXPECTED_WORKERS = {"faq", "maple", "message-counter", "pulse", "quiz", "studio", "tally", "traffic"}


def frame(data):
    return struct.pack("<I", len(data)) + data


def wasm(exe, root):
    remaining = EXPECTED_WORKERS.copy()
    for path in (root / "plugins").glob("*/plugin.toml"):
        spec = tomllib.loads(path.read_text(encoding="utf-8"))
        component = path.parent / spec["component"]
        if spec["id"] in ("poll", "spark", "beacon") and component.name in (
                spec["id"], spec["id"] + ".exe"):
            continue
        assert spec["id"] in remaining and spec["id"] == path.parent.name, path
        remaining.remove(spec["id"])
        version = spec["version"]
        event = {1: ["#lab", "Ada", "Hello", False], 2: "A", 3: {"type": "open"}}[version]
        data = bytes([version]) + frame(component.read_bytes()) + frame(json.dumps(event).encode())
        reply = subprocess.run([exe, "--iarsee-wasm-worker"], input=data, cwd=root,
                               capture_output=True, check=True, timeout=15).stdout
        for _ in range(2):
            size, = struct.unpack_from("<I", reply)
            assert 0 < size <= 32768
            view = json.loads(reply[4:4+size])["Ok"]
            reply = reply[4+size:]
        assert not reply and (version == 1 or view["lines"]), spec
        print("Worker:", spec["id"])
    assert not remaining, f"Missing Wasm workers: {sorted(remaining)}"


def packages(exe, root):
    def cli(*args, success=True):
        result = subprocess.run([exe, "--plugin-package", *args], cwd=root,
                                capture_output=True, text=True, timeout=10)
        assert result.returncode == (0 if success else 1), result.stderr
        return result.stdout.strip()

    key = root / "fixture.der"
    public = cli("keygen", key)
    assert len(public) == 44
    maple = root / "catalog/maple"
    pinned = "caaSP0FeG17HSX11i8xH9wofHz6x5bdZzBlYIgTEX08="
    assert not (root / "plugins/maple").exists()
    cli("install", maple, public, success=False)
    cli("install", maple, pinned)
    for leaf in ("plugin.toml", "maple.wat", "package.toml"):
        assert (root / "plugins/maple" / leaf).read_bytes() == (maple / leaf).read_bytes()
    print("Maple: wrong key rejected, signed demo installed")
    wasm(exe, root)
    source = root / "fixture"
    shutil.copytree(root / "plugins/studio", source)
    manifest = source / "plugin.toml"
    manifest.write_text(manifest.read_text().replace('id = "studio"', 'id = "fixture"'))
    cli("sign", source, key)
    cli("install", source, public)
    installed = root / "plugins/fixture/studio.wat"
    original = installed.read_bytes()
    edited = source / "studio.wat"
    edited.write_bytes(original + b"\n;; updated\n")
    cli("install", source, public, success=False)
    assert installed.read_bytes() == original
    (source / "package.toml").unlink()
    cli("sign", source, key)
    cli("install", source, public)
    assert installed.read_bytes() == edited.read_bytes()
    print("Signed install, rejected unsigned change, verified update")


def main(archive):
    digest = sha256(archive.read_bytes()).hexdigest()
    assert archive.with_suffix(".zip.sha256").read_text().split() == [digest, archive.name]
    expected = {f"{archive.stem}/{name}": path for name, path in files()}
    with TemporaryDirectory(dir=Path("target").resolve()) as tmp:
        with ZipFile(archive) as z:
            assert len(z.namelist()) == len(expected) and set(z.namelist()) == set(expected)
            for name, path in expected.items():
                assert z.read(name) == path.read_bytes(), name
            z.extractall(tmp)
        root = Path(tmp) / archive.stem
        exe = root / "iarsee.exe"
        packages(exe, root)
    print(archive.name, len(expected), "files,", archive.stat().st_size, "bytes,", digest)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
