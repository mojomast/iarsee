# iarsee on Linux (`0.1.4 — Ritz`)

The Linux port targets X11 and Wayland using Rust, GPUI Kit with both display
backends, Wasmtime, and bundled SQLite. Ritz includes seven themes, a
local catalog, an opt-in online marketplace and a [Tailcat Contacts panel](PEERS.md).

## Installation

Download the `.deb` (`amd64`) or portable `.tar.gz` and `SHA256SUMS.txt`
from the [Ritz release](https://github.com/mojomast/iarsee/releases/tag/v0.1.4).
Both packages are unsigned. AppImage is an optional local build target.
Verify the downloaded package before installing it, then choose one method:

```bash
sha256sum --ignore-missing -c SHA256SUMS.txt

# Debian / Ubuntu
sudo apt install ./iarsee-0.1.4-Ritz-linux-x86_64.deb
iarsee

# Portable .tar.gz (launch from any working directory)
tar -xzf iarsee-0.1.4-Ritz-linux-x86_64.tar.gz
./iarsee-0.1.4-Ritz-linux-x86_64/bin/iarsee
```

## Building from source

Use the Rust toolchain required by the locked dependencies (at least
Rust 1.100.1 for Beacon), and install the compiler and development headers.
For Debian 12 or Ubuntu 24.04 and later:

```bash
sudo apt install build-essential cmake pkg-config \
  libfontconfig1-dev libx11-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libegl-dev libvulkan-dev libasound2-dev
```

The application itself builds `tailcat-rust` and AWS-LC for Contacts and TLS.
Beacon also builds its own locked Tailcat dependencies. The C toolchain and
CMake cover AWS-LC as well as the other native build requirements. Go is
needed only if you build [Duet](demos/duet/README.md) separately.

```bash
bash scripts/linux/build.sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

### Packaging

Install Python 3.11 or newer, Pillow, and the Debian packaging tools:

```bash
sudo apt install python3 python3-pil dpkg
bash scripts/linux/package.sh
```

The script runs the read-only `check_desktop.py` preflight against the staged
prefix before writing a `.tar.gz` and `.deb` to `dist/linux/`. It also builds an
`.AppImage` if `appimagetool` is in `PATH` or `APPIMAGETOOL` points to its
executable. `SHA256SUMS.txt` covers the files produced by that run. Set
`SKIP_BUILD=1` to package release binaries already built by `build.sh`.
Build on the target Linux architecture. The packager uses the host triple
and offline, locked Cargo metadata to collect available license texts for
the client, SDK examples and Beacon. Review `NOTICES.txt` before distribution,
especially entries with only an SPDX declaration.
Documentation and screenshots are selected from Git-tracked files, so add new
release resources to the index before packaging.

To recheck an extracted tarball or a Debian package's extracted `usr/`
directory from the source checkout:

```bash
python3 check_desktop.py linux /path/to/extracted/prefix --version 0.2.0
```

The check verifies the staged layout, notices, metadata version, manifest
targets, and ELF headers. Native Linux builds, desktop launch checks, and
per-platform package validation are separate.

## Desktop integration

- **User files:** The database is stored at
  `${XDG_DATA_HOME:-$HOME/.local/share}/iarsee/iarsee.sqlite3`. User themes can
  go in `${XDG_CONFIG_HOME:-$HOME/.config}/iarsee/themes`.
- **Bundled resources:** Look under `<prefix>/share/iarsee` (`/usr/share/iarsee`
  for `.deb`, `usr/share/iarsee` inside the AppImage). Packages include all seven
  themes, seven bundled Wasm apps, Poll, Spark and Beacon native ELF apps,
  SDK sources, screenshots, and documentation.
- **Local catalog:** Open `/catalog` and enter
  `<prefix>/share/iarsee/catalog` to browse the bundled `maple` package.
  **Browse online** explicitly requests the hosted marketplace. Loading
  screenshots, installing packages and granting access are separate steps.
  For AppImage users, extract it to a stable directory to access the
  catalog from a predictable path. See [package trust](PACKAGES.md) for
  publisher verification and installation.
- **Saved SASL passwords:** Install `libsecret-tools` for `secret-tool` and
  unlock a compatible Secret Service keyring.
- **Notifications:** Install `libnotify-bin` to use `notify-send` for native
  desktop notifications.

## Native apps

Native plugins start locked. To authorize a trusted app for a launch,
pass `--native-app` the absolute path of its ELF executable, for example:

```bash
iarsee --native-app /usr/share/iarsee/plugins/poll/poll
```

`--isolated-app` requires `bubblewrap` and enabled unprivileged user namespaces.
For native app authorization with AppImage, copy the executable and staged
manifest to a stable location, such as
`${XDG_DATA_HOME:-$HOME/.local/share}/iarsee/plugins/poll/`. An AppImage's
mount path can change between launches.

Source manifests target Windows `.exe` files. Packaging rewrites the copies
for Linux to name extensionless ELF programs. Duet is a separate source
experiment. This branch ships its Windows helper sources only.

## Windows reference screenshots and Linux display notes

- [Workspace](docs/screenshots/ritz-workspace.png)
- [Channel manager](docs/screenshots/channel.png)
- [Tiled split panes](docs/screenshots/split.png)
- [Floating pane](docs/screenshots/floating.png)
- [Appearance controls](docs/screenshots/appearance.png)
- [Plugin manager](docs/screenshots/plugins.png)

The 0.1.2 Linux port was tested on Ubuntu 22.04.5 LTS with KDE Plasma on X11
using Mesa software rendering. Those results do not establish Ritz
compatibility. If a non-composited X11 desktop with Mesa's software Vulkan
driver shows a blank window, the port used OpenGL/EGL by running:

```bash
VK_ICD_FILENAMES=/dev/null iarsee
```
