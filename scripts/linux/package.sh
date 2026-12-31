#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

VERSION="0.1.2"
CODENAME="Supernintendo-Chalmers"
DEB_VERSION="0.1.2-1"
ARCH="$(uname -m)"
RELEASE_BASE="iarsee-${VERSION}-${CODENAME}-linux-${ARCH}"
if [[ "$ARCH" == "x86_64" ]]; then
  DEB_ARCH="amd64"
elif [[ "$ARCH" == "aarch64" ]]; then
  DEB_ARCH="arm64"
else
  DEB_ARCH="$ARCH"
fi

DIST="$ROOT/dist/linux"
STAGE="$DIST/stage"
rm -rf "$STAGE"
mkdir -p "$DIST" "$STAGE"

# Always rebuild release binaries unless SKIP_BUILD=1 is explicitly requested
if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
  "$ROOT/scripts/linux/build.sh"
fi

# Generate dependency notice list from locked Cargo metadata
NOTICES="$STAGE/NOTICES.txt"
python3 - "$ROOT" "$NOTICES" <<'PY'
import json, subprocess, sys
from pathlib import Path

root = Path(sys.argv[1])
out = Path(sys.argv[2])
lines = [
    "iarsee — Third-Party Dependency Notices (Linux)",
    "================================================",
    "",
    "Fonts:",
    "- Geist (SIL Open Font License 1.1; see assets/OFL.txt)",
    "- iarsee Pixel & iarsee Display (project fonts)",
    "",
]
for label, manifest in [
    ("iarsee (main binary)", root / "Cargo.toml"),
    ("iarsee-sdk (poll, spark)", root / "sdk" / "Cargo.toml"),
    ("beacon", root / "sdk" / "beacon" / "Cargo.toml"),
]:
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", str(manifest)],
            text=True,
        )
    )
    pkgs = sorted(
        {(p["name"], p["version"], p.get("license") or "SEE CRATE", p.get("repository") or "") for p in meta["packages"]}
    )
    lines.append(f"## {label} ({len(pkgs)} packages)")
    for name, ver, lic, repo in pkgs:
        suffix = f"  {repo}" if repo else ""
        lines.append(f"- {name} {ver} ({lic}){suffix}")
    lines.append("")
out.write_text("\n".join(lines), encoding="utf-8")
PY

# Helper to populate a prefix directory (<prefix>/bin, <prefix>/share/...)
populate_prefix() {
  local prefix="$1"
  mkdir -p \
    "$prefix/bin" \
    "$prefix/share/iarsee/themes" \
    "$prefix/share/iarsee/plugins" \
    "$prefix/share/iarsee/sdk" \
    "$prefix/share/iarsee/docs" \
    "$prefix/share/applications" \
    "$prefix/share/metainfo" \
    "$prefix/share/icons/hicolor/256x256/apps" \
    "$prefix/share/icons/hicolor/128x128/apps" \
    "$prefix/share/icons/hicolor/64x64/apps" \
    "$prefix/share/icons/hicolor/48x48/apps" \
    "$prefix/share/icons/hicolor/scalable/apps"

  install -m 0755 target/release/iarsee "$prefix/bin/iarsee"

  # Themes
  cp themes/*.json "$prefix/share/iarsee/themes/"

  # Wasm plugins and WIT files (all 7 Wasm plugins)
  cp plugins/README.md plugins/*.wit "$prefix/share/iarsee/plugins/"
  for p in message-counter pulse tally faq quiz studio traffic; do
    cp -r "plugins/$p" "$prefix/share/iarsee/plugins/$p"
  done

  # Native Linux ELF plugins (disabled by default; require explicit --native-app)
  for app in poll spark; do
    mkdir -p "$prefix/share/iarsee/plugins/$app"
    install -m 0755 "sdk/target/release/examples/$app" "$prefix/share/iarsee/plugins/$app/$app"
    install -m 0644 "sdk/$app.toml" "$prefix/share/iarsee/plugins/$app/plugin.toml"
  done
  mkdir -p "$prefix/share/iarsee/plugins/beacon"
  install -m 0755 sdk/beacon/target/release/beacon "$prefix/share/iarsee/plugins/beacon/beacon"
  install -m 0644 sdk/beacon/plugin.toml "$prefix/share/iarsee/plugins/beacon/plugin.toml"

  # SDK source & examples
  cp -r sdk/src sdk/examples sdk/Cargo.toml sdk/Cargo.lock sdk/README.md sdk/poll.toml sdk/spark.toml "$prefix/share/iarsee/sdk/"

  # Documentation & notices
  for doc in README.md LINUX.md GUIDE.md DEVELOPMENT.md RELEASE.md PLAN.md PEERS.md PLUGIN-RESEARCH.md AUTOMATION.md CHANNELS.md CREDENTIALS.md LAYOUT.md PACKAGES.md WIDGETS.md; do
    [[ -f "$doc" ]] && install -m 0644 "$doc" "$prefix/share/iarsee/docs/$doc"
  done
  install -m 0644 assets/OFL.txt "$prefix/share/iarsee/docs/OFL.txt"
  install -m 0644 "$NOTICES" "$prefix/share/iarsee/docs/NOTICES.txt"
  install -m 0644 sdk/beacon/THIRD_PARTY_NOTICES.md "$prefix/share/iarsee/docs/BEACON-THIRD-PARTY-NOTICES.md"
  install -m 0644 sdk/beacon/DEPENDENCY_LICENSES.txt "$prefix/share/iarsee/docs/BEACON-DEPENDENCY-LICENSES.txt"

  # Desktop metadata & icons
  install -m 0644 packaging/linux/iarsee.desktop "$prefix/share/applications/iarsee.desktop"
  install -m 0644 packaging/linux/iarsee.appdata.xml "$prefix/share/metainfo/io.github.mojomast.iarsee.appdata.xml"
  install -m 0644 assets/mark.svg "$prefix/share/icons/hicolor/scalable/apps/iarsee.svg"
  python3 - "$ROOT/assets/iarsee.png" "$prefix/share/icons/hicolor" <<'PY'
import sys
from pathlib import Path
from PIL import Image

src = Image.open(sys.argv[1]).convert("RGBA")
base = Path(sys.argv[2])
for sz in (256, 128, 64, 48):
    out = base / f"{sz}x{sz}" / "apps" / "iarsee.png"
    src.resize((sz, sz), Image.Resampling.LANCZOS).save(out, "PNG")
PY
}

ARTIFACTS=()

# 1. Portable .tar.gz
echo "==> Building portable .tar.gz"
TAR_NAME="${RELEASE_BASE}"
TAR_ROOT="$STAGE/$TAR_NAME"
populate_prefix "$TAR_ROOT"
install -m 0644 "$NOTICES" "$TAR_ROOT/NOTICES.txt"
tar -C "$STAGE" -czf "$DIST/${TAR_NAME}.tar.gz" "$TAR_NAME"
ARTIFACTS+=("${TAR_NAME}.tar.gz")

# 2. Debian/Ubuntu .deb
echo "==> Building .deb package"
DEB_NAME="${RELEASE_BASE}"
DEB_ROOT="$STAGE/$DEB_NAME-deb"
populate_prefix "$DEB_ROOT/usr"
mkdir -p "$DEB_ROOT/DEBIAN"
INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: iarsee
Version: ${DEB_VERSION}
Section: net
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: iarsee contributors <https://github.com/mojomast/iarsee>
Homepage: https://github.com/mojomast/iarsee
Depends: libc6, libfontconfig1, libx11-6, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libegl1, libvulkan1
Recommends: libwayland-client0, xdg-desktop-portal, libsecret-tools, bubblewrap, libnotify-bin
Description: Native IRC client with pixel typography and channel apps
 iarsee 0.1.2 Supernintendo Chalmers is a native Rust IRC client featuring
 custom pixel typography, Phosphor/Hybrid/Smooth appearance modes, tiled and
 floating conversation panes, live-reloading theme packs, saved profiles with
 Secret Service keyring support, channel management, automation, and opt-in
 WebAssembly and native ELF channel apps.
EOF
dpkg-deb --root-owner-group --build "$DEB_ROOT" "$DIST/${DEB_NAME}.deb"
ARTIFACTS+=("${DEB_NAME}.deb")

# 3. Portable AppImage (requires appimagetool in PATH or APPIMAGETOOL env)
APPIMAGE_FILE="${RELEASE_BASE}.AppImage"
APPIMAGETOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [[ -n "$APPIMAGETOOL" && -x "$APPIMAGETOOL" ]]; then
  echo "==> Building AppImage with $APPIMAGETOOL"
  APPDIR="$STAGE/iarsee.AppDir"
  populate_prefix "$APPDIR/usr"
  install -m 0644 packaging/linux/iarsee.desktop "$APPDIR/iarsee.desktop"
  install -m 0644 "$APPDIR/usr/share/icons/hicolor/256x256/apps/iarsee.png" "$APPDIR/iarsee.png"
  ln -sf iarsee.png "$APPDIR/.DirIcon"
  cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "$0")")"
export XDG_DATA_DIRS="$HERE/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "$HERE/usr/bin/iarsee" "$@"
EOF
  chmod 0755 "$APPDIR/AppRun"
  ARCH="$ARCH" "$APPIMAGETOOL" --appimage-extract-and-run "$APPDIR" "$DIST/$APPIMAGE_FILE"
  ARTIFACTS+=("$APPIMAGE_FILE")
else
  rm -f "$DIST/$APPIMAGE_FILE"
  echo "==> Skipping AppImage (set APPIMAGETOOL or install appimagetool to enable)"
fi

# 4. SHA-256 checksums
echo "==> Writing SHA256SUMS.txt"
(
  cd "$DIST"
  sha256sum "${ARTIFACTS[@]}" > SHA256SUMS.txt
)

rm -rf "$STAGE"
echo "==> Packaged artifacts in $DIST:"
ls -lh "$DIST"
cat "$DIST/SHA256SUMS.txt"
