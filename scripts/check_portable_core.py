"""Check the room crates and SDK offline for one preinstalled Rust target.

Example: python scripts/check_portable_core.py --target x86_64-unknown-linux-gnu
Requires cached dependencies. Checks compilation only; no guest code is run.
"""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
TARGETS = (
    "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
    "x86_64-apple-darwin", "aarch64-apple-darwin",
    "aarch64-linux-android", "armv7-linux-androideabi", "i686-linux-android",
    "x86_64-linux-android", "aarch64-apple-ios", "aarch64-apple-ios-sim",
    "x86_64-apple-ios",
)
CRATES = {
    "crates/room-core": "iarsee-room-core",
    "crates/room-apps": "iarsee-room-apps",
    "sdk": "iarsee-sdk",
}

# Review additions to the normal dependency graph, including transitive ones.
# Keep desktop/GPUI, vault, network and OpenMLS packages outside this boundary.
PORTABLE = {
    *CRATES.values(),
    "serde", "serde_core", "serde_derive", "serde_json", "itoa", "memchr", "zmij",
    "proc-macro2", "quote", "syn", "unicode-ident",
    "sha2", "digest", "block-buffer", "crypto-common", "generic-array", "typenum",
    "cfg-if", "cpufeatures", "libc",
}


def check_tree(package, output):
    # With --prefix none, {p} starts with the actual package name even for
    # renamed dependencies. Paths, proc-macro markers and (*) follow the version.
    names = [line.split()[0] for line in output.splitlines() if line.strip()]
    if not names or names[0] != package:
        raise ValueError(f"{package}: missing or unexpected cargo tree root")
    unexpected = sorted(set(names) - PORTABLE)
    if unexpected:
        raise ValueError(f"{package}: unapproved normal dependencies: {', '.join(unexpected)}")


def verify(target):
    for crate in CRATES:
        for name in ("Cargo.toml", "Cargo.lock"):
            path = ROOT / crate / name
            if not path.is_file():
                raise ValueError(f"Missing required file: {path}")

    parent = ROOT / "target"
    parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="portable-", dir=parent) as tmp:
        build = str(Path(tmp) / "build")
        env = dict(os.environ, TMP=tmp, TEMP=tmp, TMPDIR=tmp,
                   CARGO_TARGET_DIR=build, CARGO_BUILD_BUILD_DIR=build,
                   CARGO_NET_OFFLINE="true", RUSTUP_AUTO_INSTALL="0",
                   CARGO_BUILD_JOBS="1", CARGO_PROFILE_DEV_DEBUG="0",
                   CARGO_PROFILE_TEST_DEBUG="0")
        common = ["--locked", "--offline", "--color", "never"]

        # Audit all platforms before building anything. This also catches a
        # desktop-only or optional dependency when checking a mobile guest.
        for crate, package in CRATES.items():
            print(f"[{package}] normal dependencies (all platforms and features)", flush=True)
            tree = subprocess.run(
                ["cargo", "tree", *common, "--manifest-path", str(ROOT / crate / "Cargo.toml"),
                 "--target", "all", "--all-features", "--edges", "normal", "--prefix", "none",
                 "--format", "{p}"],
                cwd=ROOT, env=env, check=True, stdout=subprocess.PIPE, encoding="utf-8",
            )
            check_tree(package, tree.stdout)

        for crate, package in CRATES.items():
            print(f"[{package}] cargo check --target {target} --all-targets", flush=True)
            subprocess.run(
                ["cargo", "check", *common, "--manifest-path", str(ROOT / crate / "Cargo.toml"),
                 "--target", target, "--all-targets", "-j1"],
                cwd=ROOT, env=env, check=True,
            )


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", required=True, choices=TARGETS, metavar="TRIPLE",
                        help="Supported guests: " + ", ".join(TARGETS))
    args = parser.parse_args(argv)
    try:
        verify(args.target)
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(f"Portable check failed for {args.target}: {exc}", file=sys.stderr)
        return 1
    print(f"Portable core checks passed for {args.target}.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
