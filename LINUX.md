# iarsee on Linux (`0.1.0 preview — Genesis`)

Native Linux port of `iarsee` built on Rust 2024, GPUI Kit 1.2.0 (`gpui_platform_linux`), WGPU, Wasmtime 40, and bundled SQLite.

## Installation

Prebuilt x86_64 Linux packages are produced by `scripts/linux/package.sh`:

- **AppImage (portable):**
  ```bash
  chmod +x iarsee-0.1.0-preview-linux-x86_64.AppImage
  ./iarsee-0.1.0-preview-linux-x86_64.AppImage
  ```
  In container or FUSE-less environments, pass `--appimage-extract-and-run`.
- **Debian / Ubuntu (`.deb`):**
  ```bash
  sudo apt install ./iarsee_0.1.0~preview-1_amd64.deb
  iarsee
  ```
- **Portable archive (`.tar.gz`):**
  ```bash
  tar -xzf iarsee-0.1.0-preview-linux-x86_64.tar.gz
  ./iarsee-0.1.0-preview-linux-x86_64/bin/iarsee
  ```

Verify downloads against `SHA256SUMS.txt` using `sha256sum -c SHA256SUMS.txt`.

## Build from source

Install Rust (edition 2024 toolchain), C/C++ build tools, `cmake`, `pkg-config`, and Linux GUI/font development libraries (`libfontconfig1-dev`, `libx11-dev`, `libxcb1-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`, `libegl1-mesa-dev`, `libvulkan-dev`).

```bash
./scripts/linux/build.sh
./target/release/iarsee
```

To produce the `.tar.gz`, `.deb`, AppImage (when `appimagetool` is installed or passed via `APPIMAGETOOL`), and `SHA256SUMS.txt`:

```bash
./scripts/linux/package.sh
```

## XDG directories and permissions

On Linux, `iarsee` follows the XDG Base Directory specification and discovers resources independently of the current working directory:

- **Database / private data:** `$XDG_DATA_HOME/iarsee/iarsee.sqlite3` (default `~/.local/share/iarsee/iarsee.sqlite3`). Directory is created `0700`; database file is set `0600`.
- **Themes:** searched from lowest to highest precedence across `$XDG_DATA_DIRS/iarsee/themes`, `<exe>/../share/iarsee/themes`, `<exe>/themes`, `./themes`, `$XDG_DATA_HOME/iarsee/themes`, and `$XDG_CONFIG_HOME/iarsee/themes`. Existing theme directories are watched for live JSON reload.
- **Plugins:** searched across `$XDG_DATA_DIRS/iarsee/plugins`, `<exe>/../share/iarsee/plugins`, `<exe>/plugins`, `./plugins`, and `$XDG_DATA_HOME/iarsee/plugins`.

## Native ELF plugins

Native v3 plugins (`poll`, `spark`, `beacon`, and experimental `duet`) are disabled by default and require explicit launch-time authorization with `--native-app <absolute-path-to-elf>`:

```bash
iarsee --native-app /usr/share/iarsee/plugins/poll/poll
```

On Linux, `iarsee` verifies that the path matches `--native-app` exactly, has no symlink in the binary or its parent directories, has the executable bit set, and begins with the Linux ELF magic bytes (`\x7fELF`).

## Duet (experimental Unix-domain socket transport)

`demos/duet` includes a Linux Unix-domain socket backend (`pipe_linux.go`, `pair_linux.go`) using `$XDG_RUNTIME_DIR/iarsee/duet-v1.sock` (`0700` directory, `0600` socket) with `SO_PEERCRED` UID verification and raw TTY hidden input (`termios`). Build with Go 1.27+:

```bash
cd demos/duet
go test ./...
go build -o duet .
```

## Tested environment

- **Distribution:** Ubuntu 22.04.5 LTS (`x86_64`), Linux `6.8.0-1060-aws`
- **Desktop / Window Manager:** KDE Plasma KWin on X11 (`DISPLAY=:0`, non-composited)
- **Graphics backend:** WGPU OpenGL/EGL (`Mesa swrast` software rasterizer; no hardware GPU attached in the test VM)
- **Rust toolchain:** `rustc 1.101.0`
- **Go toolchain (Duet only):** `go 1.27.4`

## Screenshots

Genuine Linux desktop captures from the tested environment are in `docs/screenshots/linux/`:

- `workspace.png` — Offline iarsee Lab workspace
- `split.png` — Side-by-side split view (`Ctrl+\`)
- `floating.png` — Floating conversation pane (`/float`)
- `genesis.png` — Animated Genesis About screen (`F1`)
- `appearance.png` — Type & effects (`Phosphor`, `Hybrid`, `Smooth`)
- `plugins.png` — Extensions dialog with Wasm and authorized native ELF plugins

## Known limitations

- **Non-composited X11 + Vulkan `llvmpipe`:** On headless/non-composited X11 environments without a hardware GPU, Mesa's Vulkan `llvmpipe` ICD can fail to present onto 32-bit X11 visuals (resulting in a blank window). Forcing WGPU's OpenGL/EGL backend via `VK_ICD_FILENAMES=/dev/null` resolves this.
- **Window decorations:** Under non-composited X11, `gpui_platform_linux` falls back to server-side decorations; `iarsee` hides its duplicate custom minimize/maximize/close buttons when `Decorations::Server` is active and shows them when `Decorations::Client` is active.
- **Untested environments:** Wayland compositors (GNOME Mutter, KDE KWin Wayland), hardware Vulkan GPUs, fractional Wayland scaling, and `aarch64` (ARM64) packages were not directly tested in this VM and are not claimed as verified.
