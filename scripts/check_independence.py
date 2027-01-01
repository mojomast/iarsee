"""Run serial checks for the standalone Independence crates from any directory."""
import argparse
import os
from pathlib import Path
import shlex
import subprocess
import sys


ROOT = Path(__file__).resolve().parent.parent
REQUIRED = (
    "crates/direct",
    "crates/native",
    "crates/private-store",
    "crates/room-apps",
    "crates/room-core",
    "crates/studio",
    "crates/workspaces",
    "experiments/mls",
)
OPTIONAL = "crates/delivery"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target" / "independence-check",
                        help="shared Cargo target directory (relative paths are relative to repository root)")
    parser.add_argument("--offline", action="store_true",
                        help="require Cargo to operate offline; dependencies must already be cached")
    args = parser.parse_args()

    crates = [ROOT / name for name in REQUIRED]
    optional = ROOT / OPTIONAL
    if optional.exists():
        crates.append(optional)
    missing = [str(path.relative_to(ROOT)) for crate in crates
               for path in (crate / "Cargo.toml", crate / "Cargo.lock") if not path.is_file()]
    if missing:
        print("Missing required manifest or lockfile:\n  " + "\n  ".join(missing), file=sys.stderr)
        return 1

    target = args.target_dir
    if not target.is_absolute():
        target = ROOT / target
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target.resolve())
    env["CARGO_BUILD_JOBS"] = "1"
    env["CARGO_PROFILE_DEV_DEBUG"] = "0"
    env["CARGO_PROFILE_TEST_DEBUG"] = "0"
    if args.offline:
        env["CARGO_NET_OFFLINE"] = "true"
    print(f"Repository: {ROOT}\nTarget directory: {env['CARGO_TARGET_DIR']}\n"
          f"Offline: {args.offline or env.get('CARGO_NET_OFFLINE', '').lower() in ('true', '1')}",
          flush=True)
    if not optional.exists():
        print(f"Optional {OPTIONAL} absent; skipping.", flush=True)

    for crate in crates:
        manifest = crate / "Cargo.toml"
        commands = (
            ["cargo", "fmt", "--manifest-path", str(manifest), "--", "--check"],
            ["cargo", "clippy", "--manifest-path", str(manifest), "--locked",
             "--all-targets", "-j1", "--", "-D", "warnings"],
            ["cargo", "test", "--manifest-path", str(manifest), "--locked", "--all-targets", "-j1"],
        )
        for command in commands:
            print(f"\n[{crate.relative_to(ROOT)}] {shlex.join(command)}", flush=True)
            try:
                subprocess.run(command, cwd=ROOT, env=env, check=True)
            except FileNotFoundError:
                print("Cargo was not found on PATH.", file=sys.stderr)
                return 1
            except subprocess.CalledProcessError as exc:
                print(f"Check failed with exit code {exc.returncode}; stopping.", file=sys.stderr)
                return exc.returncode if 0 < exc.returncode < 256 else 1
    print("\nAll Independence crate checks passed.", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
