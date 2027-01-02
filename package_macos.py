"""Assemble the native macOS iarsee.app bundle, DMG, ZIP, notices, and SHA-256 checksums."""
import argparse
from hashlib import sha256
from pathlib import Path
import json
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib

VERSION = "0.2.1-alpha.1"
BUILD_VERSION = "0.2.1"
CODENAME = "Renaissance"
CODENAME_SLUG = "Renaissance"
BUNDLE_ID = "com.mojomast.iarsee"
BASE_NAME = f"iarsee-{VERSION}-{CODENAME_SLUG}-macos"


def generate_icns(source_png: Path, output_icns: Path) -> None:
    """Create a macOS .icns from assets/iarsee.png using built-in sips and iconutil."""
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        # Pad the 1136x964 logo into a 1280x1280 transparent square (~11% Dock margin).
        padded = tmp_path / "padded.png"
        subprocess.run(
            ["sips", "-p", "1280", "1280", str(source_png), "--out", str(padded)],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        iconset = tmp_path / "iarsee.iconset"
        iconset.mkdir()
        sizes = [
            (16, "icon_16x16.png"),
            (32, "icon_16x16@2x.png"),
            (32, "icon_32x32.png"),
            (64, "icon_32x32@2x.png"),
            (128, "icon_128x128.png"),
            (256, "icon_128x128@2x.png"),
            (256, "icon_256x256.png"),
            (512, "icon_256x256@2x.png"),
            (512, "icon_512x512.png"),
            (1024, "icon_512x512@2x.png"),
        ]
        for px, filename in sizes:
            subprocess.run(
                [
                    "sips",
                    "-z",
                    str(px),
                    str(px),
                    str(padded),
                    "--out",
                    str(iconset / filename),
                ],
                check=True,
                stdout=subprocess.DEVNULL,
            )
        output_icns.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["iconutil", "-c", "icns", str(iconset), "-o", str(output_icns)],
            check=True,
        )


ARCH_TARGETS = {
    "arm64": ["aarch64-apple-darwin"],
    "x86_64": ["x86_64-apple-darwin"],
    "universal": ["aarch64-apple-darwin", "x86_64-apple-darwin"],
}


def collect_crate_notices(manifest: Path, targets: list) -> list:
    """Resolve dependency metadata and available license texts offline for each target."""
    packages = []
    seen = set()
    for target in targets:
        raw = subprocess.check_output(
            [
                "cargo",
                "metadata",
                "--locked",
                "--offline",
                "--format-version",
                "1",
                "--filter-platform",
                target,
                "--manifest-path",
                str(manifest),
            ],
            encoding="utf-8",
        )
        meta = json.loads(raw)
        for pkg in sorted(meta.get("packages", []), key=lambda p: (p["name"].lower(), p["version"])):
            # Skip workspace/path crates owned by iarsee itself (included in repo docs).
            if pkg.get("source") is None:
                continue
            key = (pkg["name"], pkg["version"])
            if key in seen:
                continue
            seen.add(key)
            crate_dir = Path(pkg["manifest_path"]).parent
            license_expr = pkg.get("license") or "See bundled license file"
            license_files = []
            if crate_dir.is_dir():
                for child in sorted(crate_dir.iterdir()):
                    if not child.is_file():
                        continue
                    upper = child.name.upper()
                    if any(
                        upper.startswith(prefix)
                        for prefix in ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")
                    ):
                        try:
                            text = child.read_text(encoding="utf-8", errors="replace").strip()
                        except OSError:
                            continue
                        if text:
                            license_files.append((child.name, text))
            authors = pkg.get("authors") or []
            repository = pkg.get("repository") or ""
            packages.append((pkg["name"], pkg["version"], license_expr, authors, repository, license_files))
    return packages


def extract_spdx_ids(expr: str) -> list:
    """Split an SPDX expression (e.g. 'MIT OR Apache-2.0', 'MIT/Apache-2.0') into license IDs."""
    parts = re.split(r"\s+(?:OR|AND)\s+|/", expr.replace("(", "").replace(")", ""))
    return [p.strip() for p in parts if p.strip()]


def strip_copyright_header(text: str) -> str:
    """Replace crate-specific Copyright lines with a generic SPDX placeholder."""
    out = []
    skipping_header = True
    stripped_copyright = False
    for line in text.splitlines():
        stripped = line.strip()
        if skipping_header and (
            stripped.lower().startswith("copyright")
            or stripped.lower().startswith("the mit license")
            or stripped == ""
        ):
            if stripped.lower().startswith("copyright"):
                stripped_copyright = True
            continue
        skipping_header = False
        out.append(line)
    body = "\n".join(out).strip() or text.strip()
    if stripped_copyright:
        return f"Copyright (c) <copyright holders listed per crate above>\n\n{body}"
    return body


def build_spdx_texts(all_crates: dict) -> dict:
    """Collect generic full license texts from crates that ship matching LICENSE files."""
    spdx_texts = {}
    filename_map = {
        "APACHE": "Apache-2.0",
        "MIT": "MIT",
        "ZLIB": "Zlib",
        "BSD": "BSD-3-Clause",
        "ISC": "ISC",
        "UNLICENSE": "Unlicense",
        "MPL": "MPL-2.0",
        "UNICODE": "Unicode-3.0",
    }
    for (_, _), (expr, _, _, files) in all_crates.items():
        ids = extract_spdx_ids(expr)
        for fname, text in files:
            upper = fname.upper()
            matched = False
            for token, spdx_id in filename_map.items():
                if token in upper and spdx_id in ids:
                    spdx_texts.setdefault(spdx_id, strip_copyright_header(text))
                    matched = True
            if not matched and len(ids) == 1 and upper.startswith(("LICENSE", "LICENCE", "COPYING")):
                spdx_texts.setdefault(ids[0], strip_copyright_header(text))
    return spdx_texts


def generate_notices(resources_dir: Path, platform: str, targets: list[str]) -> None:
    """Include crate license files and attribution in both Unix packages."""
    lines = [
        f"iarsee {VERSION} ({CODENAME}) for {platform} — Third-Party Dependency Notices",
        "=" * 74,
        "",
        "Fonts:",
        "  - Geist by Vercel (SIL Open Font License 1.1 — full text below & in assets/OFL.txt)",
        "  - iarsee Pixel & iarsee Display (original iarsee project fonts)",
        "",
    ]
    for extra_label, extra_path in (
        ("Geist Font (SIL OFL 1.1)", Path("assets/OFL.txt")),
        ("Spark example", Path("sdk/spark/LICENSE.md")),
        ("Beacon / Tailcat third-party notices", Path("sdk/beacon/THIRD_PARTY_NOTICES.md")),
    ):
        if extra_path.is_file():
            lines.append("-" * 74)
            lines.append(f"{extra_label} ({extra_path}):")
            lines.append("-" * 74)
            lines.append(extra_path.read_text(encoding="utf-8", errors="replace").strip())
            lines.append("")

    all_crates = {}
    for manifest in (Path("Cargo.toml"), Path("sdk/Cargo.toml"), Path("sdk/beacon/Cargo.toml")):
        for name, ver, expr, authors, repo, files in collect_crate_notices(manifest, targets):
            all_crates.setdefault((name, ver), (expr, authors, repo, files))

    spdx_texts = build_spdx_texts(all_crates)
    referenced_spdx = set()

    lines.append("=" * 74)
    lines.append(f"Rust Crate Dependencies ({len(all_crates)} packages for {', '.join(targets)})")
    lines.append("=" * 74)
    for (name, ver), (expr, authors, repo, files) in sorted(
        all_crates.items(), key=lambda kv: (kv[0][0].lower(), kv[0][1])
    ):
        lines.append(f"\n--- {name} {ver} ({expr}) ---")
        if files:
            for fname, text in files:
                lines.append(f"[{fname}]")
                lines.append(text)
        else:
            if authors:
                lines.append(f"Authors: {', '.join(authors)}")
            if repo:
                lines.append(f"Repository: {repo}")
            ids = extract_spdx_ids(expr)
            linked = [sid for sid in ids if sid in spdx_texts]
            if linked:
                referenced_spdx.update(linked)
                refs = ", ".join(linked)
                lines.append(
                    f"Declared SPDX license: {expr}. Generic license text included below under "
                    f'"Standard SPDX License Texts" ({refs}).'
                )
            else:
                lines.append(f"Declared SPDX license: {expr}.")

    if referenced_spdx:
        lines.append("")
        lines.append("=" * 74)
        lines.append("Standard SPDX License Texts")
        lines.append("=" * 74)
        for spdx_id in sorted(referenced_spdx):
            lines.append(f"\n=== {spdx_id} ===")
            lines.append(spdx_texts[spdx_id])

    lines.append("")
    (resources_dir / "NOTICES.txt").write_text("\n".join(lines), encoding="utf-8")


def write_info_plist(dest: Path) -> None:
    plist = {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": "iarsee",
        "CFBundleExecutable": "iarsee",
        "CFBundleIconFile": "iarsee",
        "CFBundleIdentifier": BUNDLE_ID,
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": "iarsee",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": BUILD_VERSION,
        "CFBundleVersion": BUILD_VERSION,
        "CFBundleGetInfoString": f"iarsee {VERSION} ({CODENAME})",
        "LSApplicationCategoryType": "public.app-category.social-networking",
        "LSMinimumSystemVersion": "13.0",
        "NSHighResolutionCapable": True,
        "NSSupportsAutomaticGraphicsSwitching": True,
    }
    with dest.open("wb") as handle:
        plistlib.dump(plist, handle)


def copy_tracked_resources(resources_dir: Path) -> None:
    tracked = (
        subprocess.check_output(
            [
                "git",
                "ls-files",
                "-z",
                "--",
                "*.md",
                "assets/OFL.txt",
                "assets/iarsee.png",
                "plugins",
                "themes",
                "sdk",
                "demos/duet",
                "docs/screenshots",
                "catalog",
            ]
        )
        .decode()
        .strip("\0")
        .split("\0")
    )
    # Required release inputs may not yet be tracked in a development checkout.
    required = (
        *(f"demos/ready-board/{name}" for name in
          ("README.md", "gravity.json", "ready.json", "switches.json", "pixel.json")),
        *(f"themes/{theme}.json" for theme in
          ("after-hours", "arcade", "aurora", "candy", "electric-dreams", "ember",
           "graphite", "green-machine", "mainframe", "millennium", "orbit", "paper",
           "personal-space", "ritz", "treehouse", "vermont", "workbench")),
        "catalog/maple/package.toml", "catalog/maple/plugin.toml", "catalog/maple/maple.wat",
        "MACOS.md", "PORTING.md", "UNIX-WORKERS.md", "CHAT-WINDOWS.md",
    )
    for rel in dict.fromkeys([*tracked, *required]):
        if not rel:
            continue
        src = Path(rel)
        if not src.is_file() or src.is_symlink():
            raise ValueError(f"Missing or linked release resource: {src}")
        dst = resources_dir / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)


NATIVE_MANIFESTS = {
    "poll": Path("sdk/poll.toml"),
    "spark": Path("sdk/spark.toml"),
    "beacon": Path("sdk/beacon/plugin.toml"),
}


def check_sdk_resources(resources_dir: Path) -> None:
    """Check the staged standalone SDK before packaging on Linux or macOS."""
    required = (
        "Cargo.toml", "Cargo.lock", "README.md", "QUICKSTART.md",
        "src/lib.rs", "src/shared.rs", "src/shared/poll.rs", "src/shared/sequencer.rs",
        "src/shared/checklist.rs", "src/shared/pixel_board.rs",
        "src/host.rs", "src/host/tests.rs",
        "src/lifecycle.rs", "src/transfer.rs", "examples/shared_boards.rs",
        "examples/shared_decisions.rs", "examples/lifecycle_review.rs",
        "examples/permission_journey.rs", "examples/shared_notes.rs",
        "examples/poll.rs", "examples/spark.rs", "examples/shared_poll.rs",
        "examples/shared_sequencer.rs", "examples/shared_dashboard.rs",
        "tests/shared.rs", "tests/checkpoints.rs",
        "spark/README.md", "spark/LICENSE.md",
        "beacon/Cargo.toml", "beacon/Cargo.lock", "beacon/README.md", "beacon/LICENSE",
        "beacon/THIRD_PARTY_NOTICES.md", "beacon/DEPENDENCY_LICENSES.txt",
        "beacon/src/main.rs", "beacon/src/relay.rs", "beacon/src/wire.rs",
    )
    for name in required:
        path = resources_dir / "sdk" / name
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing, empty or linked SDK resource: {path}")
    for app, manifest in NATIVE_MANIFESTS.items():
        sdk = resources_dir / manifest
        installed = resources_dir / "plugins" / app / "plugin.toml"
        if sdk.is_symlink() or not sdk.is_file() or sdk.read_bytes() != installed.read_bytes():
            raise ValueError(f"SDK manifest missing or differs from installed plugin: {sdk}")
        spec = tomllib.loads(sdk.read_text(encoding="utf-8"))
        if spec.get("id") != app or spec.get("component") != app:
            raise ValueError(f"Unexpected Unix SDK component in {sdk}")


def sign_bundle(app_bundle: Path, identity: str, entitlements: Path) -> None:
    # Sign inner native plugin executables first.
    plugins_dir = app_bundle / "Contents/Resources/plugins"
    for app in ("poll", "spark", "beacon"):
        exe = plugins_dir / app / app
        if exe.is_file():
            cmd = ["codesign", "--force", "--sign", identity]
            if identity != "-":
                cmd += ["--options", "runtime", "--timestamp"]
            cmd.append(str(exe))
            subprocess.run(cmd, check=True)

    cmd = ["codesign", "--force", "--sign", identity, "--entitlements", str(entitlements)]
    if identity != "-":
        cmd += ["--options", "runtime", "--timestamp"]
    cmd.append(str(app_bundle))
    subprocess.run(cmd, check=True)

    subprocess.run(
        ["codesign", "--verify", "--deep", "--strict", "--verbose=2", str(app_bundle)],
        check=True,
    )


def build_image(command: list[str]) -> None:
    """Retry only the transient source-volume contention seen on hosted macOS."""
    for delay in (2, 5, None):
        result = subprocess.run(command, stderr=subprocess.PIPE, text=True)
        if result.stderr:
            sys.stderr.write(result.stderr)
        if result.returncode == 0:
            return
        if delay is None or "hdiutil: create failed - Resource busy" not in result.stderr.splitlines():
            result.check_returncode()
        time.sleep(delay)


def create_dmg(app_bundle: Path, dmg_path: Path, volname: str) -> None:
    with tempfile.TemporaryDirectory(dir=dmg_path.parent) as tmp:
        candidate = Path(tmp) / dmg_path.name
        stage = Path(tmp) / "dmg-stage"
        stage.mkdir()
        subprocess.run(["ditto", str(app_bundle), str(stage / "iarsee.app")], check=True)
        (stage / "Applications").symlink_to("/Applications")
        build_image(
            [
                "hdiutil",
                "create",
                "-volname",
                volname,
                "-srcfolder",
                str(stage),
                "-ov",
                "-format",
                "UDZO",
                "-imagekey",
                "zlib-level=9",
                str(candidate),
            ]
        )
        candidate.replace(dmg_path)


def create_zip(app_bundle: Path, zip_path: Path) -> None:
    if zip_path.exists():
        zip_path.unlink()
    subprocess.run(
        ["ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", str(app_bundle), str(zip_path)],
        check=True,
    )


def sha256_file(path: Path) -> str:
    h = sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description="Package iarsee.app, DMG, ZIP, and checksums.")
    parser.add_argument(
        "--arch",
        choices=["arm64", "x86_64", "universal"],
        default="universal",
        help="Architecture label matching build_macos.py (default: universal).",
    )
    parser.add_argument(
        "--sign-identity",
        default="-",
        help="codesign identity (default: '-' for ad-hoc development preview).",
    )
    parser.add_argument(
        "--out-dir",
        default="dist/macos",
        help="Output directory for .app, .dmg, .zip, and checksums.",
    )
    args = parser.parse_args()

    stage = Path("target/macos-stage") / args.arch
    for name in ("iarsee", "poll", "spark", "beacon"):
        if not (stage / name).is_file():
            raise SystemExit(
                f"Missing staged binary {stage / name}; run `python3 build_macos.py --arch {args.arch}` first."
            )

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    app_bundle = out_dir / "iarsee.app"
    if app_bundle.exists():
        shutil.rmtree(app_bundle)

    macos_dir = app_bundle / "Contents/MacOS"
    resources_dir = app_bundle / "Contents/Resources"
    macos_dir.mkdir(parents=True)
    resources_dir.mkdir(parents=True)

    # Main executable
    shutil.copy2(stage / "iarsee", macos_dir / "iarsee")
    (macos_dir / "iarsee").chmod(0o755)

    # Info.plist & icon
    write_info_plist(app_bundle / "Contents/Info.plist")
    generate_icns(Path("assets/iarsee.png"), resources_dir / "iarsee.icns")

    # Tracked resources (themes, Wasm plugins, docs, SDK, demos, screenshots)
    copy_tracked_resources(resources_dir)

    # Native macOS plugin binaries + macOS-adjusted plugin.toml
    for app, manifest_src in NATIVE_MANIFESTS.items():
        plugin_dir = resources_dir / "plugins" / app
        plugin_dir.mkdir(parents=True, exist_ok=True)
        exe_dst = plugin_dir / app
        shutil.copy2(stage / app, exe_dst)
        exe_dst.chmod(0o755)
        manifest_text = manifest_src.read_text(encoding="utf-8")
        old = f'component = "{app}.exe"'
        if tomllib.loads(manifest_text).get("component") != f"{app}.exe" or manifest_text.count(old) != 1:
            raise ValueError(f"Unexpected native component in {manifest_src}")
        manifest_text = manifest_text.replace(old, f'component = "{app}"')
        (plugin_dir / "plugin.toml").write_text(manifest_text, encoding="utf-8")
        (resources_dir / manifest_src).write_text(manifest_text, encoding="utf-8")

    check_sdk_resources(resources_dir)

    # Dependency notices
    generate_notices(resources_dir, f"macOS ({args.arch})", ARCH_TARGETS[args.arch])

    # Structural preflight is not a substitute for native execution and signing checks.
    from check_desktop import check
    errors = check(app_bundle, "macos", VERSION)
    if errors:
        raise ValueError("Bundle preflight failed:\n" + "\n".join(errors))

    # Sign bundle (ad-hoc or Developer ID)
    sign_bundle(app_bundle, args.sign_identity, Path("macos/entitlements.plist"))

    # DMG & ZIP artifacts
    artifact_prefix = f"{BASE_NAME}-{args.arch}"
    dmg_path = out_dir / f"{artifact_prefix}.dmg"
    zip_path = out_dir / f"{artifact_prefix}.zip"
    create_dmg(app_bundle, dmg_path, f"iarsee {VERSION}")
    create_zip(app_bundle, zip_path)

    # SHA-256 checksums
    sums = []
    for artifact in (dmg_path, zip_path):
        digest = sha256_file(artifact)
        line = f"{digest}  {artifact.name}\n"
        (out_dir / f"{artifact.name}.sha256").write_text(line, encoding="ascii")
        sums.append(line)
        print(f"{artifact}: {artifact.stat().st_size:,} bytes, SHA-256 {digest}")
    (out_dir / f"{artifact_prefix}-SHA256SUMS.txt").write_text("".join(sums), encoding="ascii")
    print(f"Packaged {app_bundle} ({args.arch}, sign={args.sign_identity})")


if __name__ == "__main__":
    if sys.platform != "darwin":
        raise SystemExit("package_macos.py must be run on macOS.")
    main()
