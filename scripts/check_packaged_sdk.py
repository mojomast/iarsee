"""Test the standalone SDK from a trusted CI product using a populated Cargo cache.

This executes Rust code from the package. It is not a sandbox for untrusted input.
"""

import argparse
import os
from pathlib import Path, PurePosixPath
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile


# Keep this independent of the checkout: a missing integration test or example
# can otherwise silently disappear from Cargo's automatic target discovery.
FILES = {
    "Cargo.toml", "Cargo.lock", "README.md", "QUICKSTART.md", "poll.toml", "spark.toml",
    "src/lib.rs", "src/shared.rs", "src/shared/poll.rs", "src/shared/checklist.rs",
    "src/shared/pixel_board.rs", "src/shared/sequencer.rs",
    "src/host.rs", "src/host/tests.rs",
    "src/lifecycle.rs", "src/transfer.rs", "examples/shared_boards.rs",
    "examples/shared_decisions.rs", "examples/lifecycle_review.rs",
    "examples/permission_journey.rs", "examples/shared_notes.rs",
    "examples/poll.rs", "examples/spark.rs", "examples/shared_poll.rs",
    "examples/shared_sequencer.rs", "examples/shared_dashboard.rs",
    "tests/shared.rs", "tests/checkpoints.rs",
    "spark/LICENSE.md", "spark/README.md",
    "beacon/Cargo.toml", "beacon/Cargo.lock", "beacon/README.md", "beacon/LICENSE",
    "beacon/THIRD_PARTY_NOTICES.md", "beacon/DEPENDENCY_LICENSES.txt",
    "beacon/plugin.toml", "beacon/src/main.rs", "beacon/src/relay.rs", "beacon/src/wire.rs",
}
DIRECTORIES = {str(parent) for name in FILES for parent in PurePosixPath(name).parents}


def checked_mode(path):
    info = path.lstat()
    if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError(f"Linked path in SDK input: {path}")
    return info.st_mode


def directory_files(root):
    files = {}
    pending = [root]
    while pending:
        for path in pending.pop().iterdir():
            name = path.relative_to(root).as_posix()
            mode = checked_mode(path)
            if stat.S_ISDIR(mode):
                if path.name == "target":
                    continue
                if name not in DIRECTORIES:
                    raise ValueError(f"Unexpected SDK directory: {name}")
                pending.append(path)
            elif stat.S_ISREG(mode) and name in FILES:
                files[name] = path
            else:
                raise ValueError(f"Unexpected SDK file: {name}")
    return files


def zip_files(archive):
    files = {}
    seen = set()
    root = None
    for entry in archive.infolist():
        # ZipInfo.filename can normalize backslashes or truncate at a NUL.
        name = entry.orig_filename
        parts = name.removesuffix("/").split("/")
        if (name != entry.filename or "\\" in name or ":" in name
                or any(not part or part.endswith((".", " ")) for part in parts)):
            raise ValueError(f"Invalid package path: {name!r}")
        if root is None:
            root = parts[0]
        if parts[0] != root:
            raise ValueError("Expected a single top-level Windows package directory")
        if len(parts) > 1 and parts[1].casefold() != "sdk":
            continue
        if len(parts) > 1 and parts[1] != "sdk":
            raise ValueError(f"Incorrect SDK path spelling: {name}")
        key = name.removesuffix("/").casefold()
        if key in seen:
            raise ValueError(f"Duplicate SDK path: {name}")
        seen.add(key)
        kind = stat.S_IFMT(entry.external_attr >> 16)
        expected = stat.S_IFDIR if entry.is_dir() else stat.S_IFREG
        if kind not in (0, expected) or entry.external_attr & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise ValueError(f"Linked or special package entry: {name}")
        relative = "/".join(parts[2:])
        if entry.is_dir() and (not relative or relative in DIRECTORIES):
            continue
        if entry.is_dir() or relative not in FILES:
            raise ValueError(f"Unexpected SDK path: {name}")
        files[relative] = entry
    return files


def copy_sdk(files, open_file, destination):
    missing = FILES - files.keys()
    if missing:
        raise ValueError("Missing SDK files: " + ", ".join(sorted(missing)))
    # Only our fixed relative names ever become filesystem destinations.
    for name in sorted(FILES):
        path = destination / name
        path.parent.mkdir(parents=True, exist_ok=True)
        with open_file(files[name]) as source, path.open("xb") as output:
            shutil.copyfileobj(source, output)
            if not output.tell():
                raise ValueError(f"Empty SDK file: {name}")


def stage(product, destination):
    for parent in reversed(product.parents):
        checked_mode(parent)
    mode = checked_mode(product)
    if stat.S_ISDIR(mode):
        copy_sdk(directory_files(product), lambda path: path.open("rb"), destination)
    elif stat.S_ISREG(mode) and product.suffix.lower() == ".zip":
        with zipfile.ZipFile(product) as archive:
            copy_sdk(zip_files(archive), archive.open, destination)
    else:
        raise ValueError("Expected a Windows ZIP or an extracted SDK directory")


def cargo(cwd, env, verb, *args, capture=False):
    command = ["cargo", verb, "--offline", *args]
    print(shlex.join(command), flush=True)
    result = subprocess.run(command, cwd=cwd, env=env, stdout=subprocess.PIPE if capture else None,
                            encoding="utf-8", errors="replace")
    if capture:
        print(result.stdout, end="", flush=True)
    result.check_returncode()
    return result.stdout


def customize(source, replacements):
    text = source.read_text(encoding="utf-8")
    for old, new in replacements.items():
        if text.count(old) != 1:
            raise ValueError(f"Expected exactly one {old!r} in {source} for the SDK starter")
        text = text.replace(old, new)
    return text


def check_starter(sdk, env):
    # Follow README's "Start an app" using only the cold copy of the product.
    starter = sdk.parent / "meeting-demo"
    cargo(sdk.parent, env, "new", "--vcs", "none", starter.name)
    manifest = starter / "Cargo.toml"
    with manifest.open("a", encoding="utf-8") as output:
        output.write('\niarsee-sdk = { path = "../sdk" }\n')
    main = customize(sdk / "examples/shared_poll.rs", {
        "use iarsee_sdk::shared::poll::{Choice, Poll};": "mod poll;\nuse poll::{Choice, Poll};",
    })
    model = customize(sdk / "src/shared/poll.rs", {
        "use super::{Error, Participant, SharedApp};":
            "use iarsee_sdk::shared::{Error, Participant, SharedApp};",
        '"meeting-poll-v1"': '"my-meeting-demo/1"',
    })
    (starter / "src/main.rs").write_text(main, encoding="utf-8")
    (starter / "src/poll.rs").write_text(model, encoding="utf-8")

    # A path dependency's lockfile does not lock the consuming application.
    cargo(starter, env, "generate-lockfile")
    if not (starter / "Cargo.lock").is_file():
        raise ValueError("Missing starter Cargo.lock")
    options = ["--locked", "-j1", "--manifest-path", str(manifest)]
    # An exact filter matching zero tests also exits successfully. Require the
    # output printed after the model's last assertion inside the test itself.
    final = "Fresh withdrawal accepted at revision 5: morning 1, afternoon 1"
    tested = cargo(starter, env, "test", *options, "--", "--exact", "replay_and_regrant",
                   "--nocapture", capture=True)
    if final not in tested.splitlines():
        raise ValueError("Starter replay_and_regrant did not reach the final tally")
    lines = cargo(starter, env, "run", *options, capture=True).splitlines()
    if lines[-3:] != [
        "Alice, Bob and Charlie converged: morning 1, afternoon 2",
        "Charlie's old withdrawal was rejected during revocation and after regrant",
        final,
    ]:
        raise ValueError("Unexpected customized starter output")


def check(sdk, target):
    env = dict(os.environ, CARGO_NET_OFFLINE="true", CARGO_TARGET_DIR=str(target),
               RUSTUP_AUTO_INSTALL="0")
    options = ["--locked", "-j1", "--manifest-path", str(sdk / "Cargo.toml")]
    cargo(sdk, env, "test", *options, "--all-targets")
    for example in ("shared_poll", "shared_sequencer", "shared_dashboard", "shared_boards",
                    "shared_decisions", "lifecycle_review", "permission_journey", "shared_notes"):
        cargo(sdk, env, "run", *options, "--example", example)
    check_starter(sdk, dict(env, CARGO_TARGET_DIR=str(target / "starter")))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path, metavar="PATH",
                        help="Windows .zip, usr/share/iarsee/sdk or .app/Contents/Resources/sdk")
    parser.add_argument("--target-dir", type=Path, help="reuse Cargo artifacts outside the SDK")
    args = parser.parse_args()
    try:
        product = args.path.absolute()
        with tempfile.TemporaryDirectory(prefix="iarsee-sdk-") as temp:
            sdk = Path(temp) / "sdk"
            stage(product, sdk)
            target = args.target_dir.resolve() if args.target_dir else Path(temp) / "target"
            if target.is_relative_to(sdk.resolve()) or target.is_relative_to(product.resolve()):
                raise ValueError("Choose a target directory outside the SDK")
            check(sdk, target)
    except (OSError, ValueError, zipfile.BadZipFile, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"Packaged SDK check failed: {error}", file=sys.stderr)
        return 1
    print("Packaged SDK checks passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
