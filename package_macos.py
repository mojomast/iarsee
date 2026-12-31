"""Assemble the native macOS iarsee.app bundle, DMG, ZIP, notices, and SHA-256 checksums."""
import argparse
from hashlib import sha256
from pathlib import Path
import json
import plistlib
import shutil
import subprocess
import sys
import tempfile

VERSION = "0.1.0-preview"
BUILD_VERSION = "0.1.0"
CODENAME = "Genesis"
BUNDLE_ID = "com.mojomast.iarsee"
BASE_NAME = f"iarsee-{VERSION}-{CODENAME}-macos"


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


def collect_crate_notices(manifest: Path) -> list:
    """Resolve dependency metadata and full license texts via `cargo metadata --locked`."""
    raw = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", str(manifest)],
        text=True,
    )
    meta = json.loads(raw)
    packages = []
    seen = set()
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
        packages.append((pkg["name"], pkg["version"], license_expr, license_files))
    return packages


def generate_notices(resources_dir: Path) -> None:
    """Generate third-party dependency notices with full license texts."""
    if shutil.which("cargo-about") and Path("notices.hbs").is_file() and Path("about.toml").is_file():
        for out_name, manifest in (
            ("NOTICES.txt", "Cargo.toml"),
            ("SDK-NOTICES.txt", "sdk/Cargo.toml"),
            ("BEACON-NOTICES.txt", "sdk/beacon/Cargo.toml"),
        ):
            subprocess.run(
                [
                    "cargo",
                    "about",
                    "generate",
                    "--frozen",
                    "--fail",
                    "-c",
                    "about.toml",
                    "-m",
                    manifest,
                    "-o",
                    str(resources_dir / out_name),
                    "notices.hbs",
                ],
                check=True,
            )
        return

    lines = [
        f"iarsee {VERSION} ({CODENAME}) for macOS — Third-Party Dependency Notices",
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

    # Deduplicate identical license texts while attributing every crate to its exact license text.
    all_crates = {}
    for manifest in (Path("Cargo.toml"), Path("sdk/Cargo.toml"), Path("sdk/beacon/Cargo.toml")):
        if not manifest.is_file():
            continue
        for name, ver, expr, files in collect_crate_notices(manifest):
            all_crates.setdefault((name, ver), (expr, files))

    lines.append("=" * 74)
    lines.append(f"Rust Crate Dependencies ({len(all_crates)} packages)")
    lines.append("=" * 74)
    for (name, ver), (expr, files) in sorted(all_crates.items(), key=lambda kv: (kv[0][0].lower(), kv[0][1])):
        lines.append(f"\n--- {name} {ver} ({expr}) ---")
        if files:
            for fname, text in files:
                lines.append(f"[{fname}]")
                lines.append(text)
        else:
            lines.append(f"Declared SPDX license: {expr} (no separate license file shipped in crate archive).")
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
            ]
        )
        .decode()
        .strip("\0")
        .split("\0")
    )
    for rel in tracked:
        if not rel:
            continue
        src = Path(rel)
        if not src.is_file() or src.is_symlink():
            continue
        dst = resources_dir / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)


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


def create_dmg(app_bundle: Path, dmg_path: Path, volname: str) -> None:
    if dmg_path.exists():
        dmg_path.unlink()
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp) / "dmg-stage"
        stage.mkdir()
        subprocess.run(["ditto", str(app_bundle), str(stage / "iarsee.app")], check=True)
        (stage / "Applications").symlink_to("/Applications")
        subprocess.run(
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
                str(dmg_path),
            ],
            check=True,
        )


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
    native_manifests = {
        "poll": Path("sdk/poll.toml"),
        "spark": Path("sdk/spark.toml"),
        "beacon": Path("sdk/beacon/plugin.toml"),
    }
    for app, manifest_src in native_manifests.items():
        plugin_dir = resources_dir / "plugins" / app
        plugin_dir.mkdir(parents=True, exist_ok=True)
        exe_dst = plugin_dir / app
        shutil.copy2(stage / app, exe_dst)
        exe_dst.chmod(0o755)
        manifest_text = manifest_src.read_text(encoding="utf-8").replace(
            f'component = "{app}.exe"', f'component = "{app}"'
        )
        (plugin_dir / "plugin.toml").write_text(manifest_text, encoding="utf-8")

    # Dependency notices
    generate_notices(resources_dir)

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
