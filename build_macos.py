"""Build release macOS binaries without embedding the developer's home directory.

Supports arm64, x86_64, or universal (Universal 2 via lipo).
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

TARGETS = {
    "arm64": ["aarch64-apple-darwin"],
    "x86_64": ["x86_64-apple-darwin"],
    "universal": ["aarch64-apple-darwin", "x86_64-apple-darwin"],
}


def build_one(manifest: str, output: str, target: str, *options: str) -> None:
    env = os.environ.copy()
    home = str(Path.home())
    env["CARGO_ENCODED_RUSTFLAGS"] = f"--remap-path-prefix={home}=/build"
    # Remap C/C++ __FILE__ paths (e.g. rusqlite, ring, aws-lc-sys).
    cflags = f"-ffile-prefix-map={home}=/build"
    env["CFLAGS"] = f"{env.get('CFLAGS', '')} {cflags}".strip()
    env["CXXFLAGS"] = f"{env.get('CXXFLAGS', '')} {cflags}".strip()
    cmd = [
        "cargo",
        "build",
        "--locked",
        "--release",
        "--target",
        target,
        "--manifest-path",
        manifest,
        "--target-dir",
        output,
        *options,
    ]
    print(f"Building {manifest} ({target})...", flush=True)
    subprocess.run(cmd, check=True, env=env)


def combine(paths: list, dest: Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    if len(paths) == 1:
        shutil.copy2(paths[0], dest)
    else:
        subprocess.run(
            ["lipo", "-create", *[str(p) for p in paths], "-output", str(dest)],
            check=True,
        )
    dest.chmod(0o755)


def check_no_home_paths(binary: Path) -> None:
    data = binary.read_bytes().lower()
    home = Path.home().as_posix().lower().encode()
    if home in data:
        raise RuntimeError(f"Local home path found in {binary}; verify remap flags")


def main() -> None:
    parser = argparse.ArgumentParser(description="Build macOS release binaries for iarsee.")
    parser.add_argument(
        "--arch",
        choices=sorted(TARGETS.keys()),
        default="universal",
        help="Target architecture (default: universal).",
    )
    args = parser.parse_args()
    targets = TARGETS[args.arch]

    for target in targets:
        build_one("Cargo.toml", "target", target)
        build_one("sdk/Cargo.toml", "target/sdk", target, "--examples")
        build_one("sdk/beacon/Cargo.toml", "target/beacon", target)

    stage = Path("target/macos-stage") / args.arch
    stage.mkdir(parents=True, exist_ok=True)

    outputs = {
        "iarsee": [Path("target") / t / "release/iarsee" for t in targets],
        "poll": [Path("target/sdk") / t / "release/examples/poll" for t in targets],
        "spark": [Path("target/sdk") / t / "release/examples/spark" for t in targets],
        "beacon": [Path("target/beacon") / t / "release/beacon" for t in targets],
    }
    for name, sources in outputs.items():
        dest = stage / name
        combine(sources, dest)
        check_no_home_paths(dest)
        info = subprocess.check_output(["file", str(dest)], text=True).strip()
        print(f"Staged {dest}: {info}")


if __name__ == "__main__":
    if sys.platform != "darwin":
        raise SystemExit("build_macos.py must be run on macOS.")
    main()
