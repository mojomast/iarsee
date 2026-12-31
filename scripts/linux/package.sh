#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

VERSION="0.1.3"
CODENAME="Vermont"
DEB_VERSION="${VERSION}-1"
ARCH="$(uname -m)"
DEB_ARCH="$(dpkg --print-architecture)"
RELEASE_BASE="iarsee-${VERSION}-${CODENAME}-linux-${ARCH}"
DIST="$ROOT/dist/linux"

if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
  bash "$ROOT/scripts/linux/build.sh"
fi

mkdir -p "$DIST"
STAGE="$(mktemp -d "$DIST/stage.XXXXXXXX")"
trap 'rm -rf -- "$STAGE"' EXIT

# Generate notices for the host (including Tailcat), SDK examples and Beacon.
NOTICES="$STAGE/NOTICES.txt"
python3 - "$NOTICES" <<'PY'
import json
from pathlib import Path
import subprocess
import sys

out = Path(sys.argv[1])
lines = [
    "iarsee — Third-Party Dependency Notices (Linux)",
    "================================================",
    "",
    "Fonts:",
    "- Geist (SIL Open Font License 1.1; see OFL.txt)",
    "- iarsee Pixel & iarsee Display (project fonts)",
    "",
]
for label, manifest in [
    ("iarsee (main binary)", "Cargo.toml"),
    ("iarsee-sdk (poll, spark)", "sdk/Cargo.toml"),
    ("Beacon", "sdk/beacon/Cargo.toml"),
]:
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", manifest],
        encoding="utf-8",
    ))
    packages = sorted({
        (p["name"], p["version"], p.get("license") or "SEE CRATE", p.get("repository") or "")
        for p in metadata["packages"]
    })
    lines.append(f"## {label} ({len(packages)} packages)")
    for name, version, license_name, repository in packages:
        suffix = f"  {repository}" if repository else ""
        lines.append(f"- {name} {version} ({license_name}){suffix}")
    lines.append("")
out.write_text("\n".join(lines), encoding="utf-8")
PY

# Change only the top-level native component in the copied manifest. Fail if
# the expected source value is absent or the edit changes any other TOML data.
stage_native_manifest() {
  python3 - "$1" "$2" "$3" <<'PY'
from pathlib import Path
import re
import sys
import tomllib

source, destination = map(Path, sys.argv[1:3])
component = sys.argv[3]
text = source.read_text(encoding="utf-8")
manifest = tomllib.loads(text)
windows_component = f"{component}.exe"
if manifest.get("id") != component or manifest.get("component") != windows_component:
    raise SystemExit(f"{source}: expected id {component!r} and component {windows_component!r}")
pattern = rf'^([ \t]*component[ \t]*=[ \t]*"){re.escape(windows_component)}(")'
staged, changes = re.subn(pattern, rf"\g<1>{component}\2", text, flags=re.MULTILINE)
manifest["component"] = component
if changes != 1 or tomllib.loads(staged) != manifest:
    raise SystemExit(f"{source}: could not rewrite only the native component")
destination.write_text(staged, encoding="utf-8")
PY
}

PREFIX="$STAGE/$RELEASE_BASE"
RESOURCES="$PREFIX/share/iarsee"
mkdir -p \
  "$PREFIX/bin" \
  "$RESOURCES"/{assets,themes,plugins,sdk/beacon,demos/duet,docs/screenshots,catalog/maple} \
  "$PREFIX/share"/{applications,metainfo,icons/hicolor/scalable/apps}

install -m 0755 target/release/iarsee "$PREFIX/bin/iarsee"
install -m 0644 themes/{aurora,ember,graphite,orbit,paper,vermont}.json \
  themes/README.md "$RESOURCES/themes/"

install -m 0644 plugins/README.md plugins/*.wit "$RESOURCES/plugins/"
for app in message-counter pulse tally faq quiz studio traffic; do
  cp -r "plugins/$app" "$RESOURCES/plugins/$app"
done

# Maple remains an unmodified signed catalog package.
install -m 0644 catalog/maple/{package.toml,plugin.toml,maple.wat} "$RESOURCES/catalog/maple/"

for app in poll spark; do
  mkdir -p "$RESOURCES/plugins/$app"
  install -m 0755 "sdk/target/release/examples/$app" "$RESOURCES/plugins/$app/$app"
  stage_native_manifest "sdk/$app.toml" "$RESOURCES/plugins/$app/plugin.toml" "$app"
  install -m 0644 "$RESOURCES/plugins/$app/plugin.toml" "$RESOURCES/sdk/$app.toml"
done
mkdir -p "$RESOURCES/plugins/beacon"
install -m 0755 sdk/beacon/target/release/beacon "$RESOURCES/plugins/beacon/beacon"
stage_native_manifest sdk/beacon/plugin.toml "$RESOURCES/plugins/beacon/plugin.toml" beacon

cp -r sdk/{src,examples,spark} "$RESOURCES/sdk/"
install -m 0644 sdk/{Cargo.toml,Cargo.lock,README.md} "$RESOURCES/sdk/"
cp -r sdk/beacon/src "$RESOURCES/sdk/beacon/"
install -m 0644 sdk/beacon/{Cargo.toml,Cargo.lock,LICENSE,README.md,THIRD_PARTY_NOTICES.md,DEPENDENCY_LICENSES.txt} \
  "$RESOURCES/sdk/beacon/"
install -m 0644 "$RESOURCES/plugins/beacon/plugin.toml" "$RESOURCES/sdk/beacon/plugin.toml"

# Duet remains source-only; Go is not required to build the desktop package.
install -m 0644 demos/duet/{README.md,go.mod,go.sum} demos/duet/*.go "$RESOURCES/demos/duet/"
stage_native_manifest demos/duet/plugin.toml "$RESOURCES/demos/duet/plugin.toml" duet

install -m 0644 \
  AUTOMATION.md CHANNELS.md CHAT-WINDOWS.md CREDENTIALS.md DEVELOPMENT.md \
  GUIDE.md LAYOUT.md LINUX.md MACOS.md PACKAGES.md PEERS.md PLAN.md PLUGIN-RESEARCH.md \
  PORTING.md README.md RELEASE.md UNIX-WORKERS.md WIDGETS.md "$RESOURCES/"
install -m 0644 assets/iarsee.png assets/OFL.txt "$RESOURCES/assets/"
install -m 0644 docs/screenshots/*.png "$RESOURCES/docs/screenshots/"
if [[ -d docs/screenshots/linux ]]; then
  mkdir -p "$RESOURCES/docs/screenshots/linux"
  install -m 0644 docs/screenshots/linux/*.png "$RESOURCES/docs/screenshots/linux/"
fi
install -m 0644 assets/OFL.txt "$RESOURCES/docs/OFL.txt"
install -m 0644 "$NOTICES" "$RESOURCES/docs/NOTICES.txt"
install -m 0644 sdk/beacon/THIRD_PARTY_NOTICES.md "$RESOURCES/docs/BEACON-THIRD-PARTY-NOTICES.md"
install -m 0644 sdk/beacon/DEPENDENCY_LICENSES.txt "$RESOURCES/docs/BEACON-DEPENDENCY-LICENSES.txt"

install -m 0644 packaging/linux/iarsee.desktop "$PREFIX/share/applications/iarsee.desktop"
install -m 0644 packaging/linux/iarsee.appdata.xml "$PREFIX/share/metainfo/io.github.mojomast.iarsee.appdata.xml"
install -m 0644 assets/mark.svg "$PREFIX/share/icons/hicolor/scalable/apps/iarsee.svg"
python3 - assets/iarsee.png "$PREFIX/share/icons/hicolor" <<'PY'
from pathlib import Path
import sys
from PIL import Image

base = Path(sys.argv[2])
with Image.open(sys.argv[1]) as image:
    icon = image.convert("RGBA")
for size in (256, 128, 64, 48):
    out = base / f"{size}x{size}" / "apps" / "iarsee.png"
    out.parent.mkdir(parents=True)
    icon.resize((size, size), Image.Resampling.LANCZOS).save(out, "PNG")
PY
install -m 0644 "$NOTICES" "$PREFIX/NOTICES.txt"

# Every archive uses this same checked prefix.
python3 check_desktop.py linux "$PREFIX" --version "$VERSION"

echo "==> Building portable .tar.gz"
tar -C "$STAGE" -czf "$DIST/$RELEASE_BASE.tar.gz" "$RELEASE_BASE"
ARTIFACTS=("$RELEASE_BASE.tar.gz")

echo "==> Building .deb package"
DEB_ROOT="$STAGE/deb"
mkdir -p "$DEB_ROOT/usr" "$DEB_ROOT/DEBIAN"
cp -a "$PREFIX/bin" "$PREFIX/share" "$DEB_ROOT/usr/"
INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: iarsee
Version: ${DEB_VERSION}
Section: net
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: iarsee contributors <mojomasta@gmail.com>
Homepage: https://github.com/mojomast/iarsee
Depends: libc6, libfontconfig1, libx11-6, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libegl1, libvulkan1
Recommends: libwayland-client0, xdg-desktop-portal, libsecret-tools, bubblewrap, libnotify-bin
Description: Native IRC client with pixel typography and channel apps
 iarsee ${VERSION} ${CODENAME} is a native Rust IRC client featuring custom
 pixel typography, tiled and floating conversation panes, six live-reloading
 themes, automation, and opt-in WebAssembly and native ELF channel apps.
 Vermont adds a local plugin catalog and private Tailcat Contacts sessions.
EOF
dpkg-deb --root-owner-group --build "$DEB_ROOT" "$DIST/$RELEASE_BASE.deb"
ARTIFACTS+=("$RELEASE_BASE.deb")

APPIMAGE_FILE="$RELEASE_BASE.AppImage"
APPIMAGETOOL="${APPIMAGETOOL:-appimagetool}"
if APPIMAGETOOL="$(command -v "$APPIMAGETOOL")"; then
  echo "==> Building AppImage with $APPIMAGETOOL"
  APPDIR="$STAGE/iarsee.AppDir"
  mkdir -p "$APPDIR/usr"
  cp -a "$PREFIX/bin" "$PREFIX/share" "$APPDIR/usr/"
  install -m 0644 packaging/linux/iarsee.desktop "$APPDIR/iarsee.desktop"
  install -m 0644 "$APPDIR/usr/share/icons/hicolor/256x256/apps/iarsee.png" "$APPDIR/iarsee.png"
  ln -s iarsee.png "$APPDIR/.DirIcon"
  cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "$0")")"
export XDG_DATA_DIRS="$HERE/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "$HERE/usr/bin/iarsee" "$@"
EOF
  chmod 0755 "$APPDIR/AppRun"
  ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" "$APPDIR" "$DIST/$APPIMAGE_FILE"
  ARTIFACTS+=("$APPIMAGE_FILE")
else
  echo "==> Skipping AppImage (set APPIMAGETOOL or install appimagetool to enable)"
fi

echo "==> Writing SHA256SUMS.txt"
(
  cd "$DIST"
  sha256sum "${ARTIFACTS[@]}" > SHA256SUMS.txt
)
echo "==> Packaged artifacts in $DIST:"
cat "$DIST/SHA256SUMS.txt"
