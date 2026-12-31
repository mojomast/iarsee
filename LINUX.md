# iarsee on Linux (`0.1.2 — Supernintendo Chalmers`)

`iarsee` runs natively on Linux using the shared Rust 2024 codebase, GPUI Kit 1.2.0 (`gpui_platform_linux` + WGPU), Wasmtime 48, and bundled SQLite — with no Electron, browser wrapper, or Wine layer.

## Installation

### Portable AppImage (`x86_64`)

```bash
chmod +x iarsee-0.1.2-Supernintendo-Chalmers-linux-x86_64.AppImage
./iarsee-0.1.2-Supernintendo-Chalmers-linux-x86_64.AppImage
```

### Debian / Ubuntu `.deb` (`amd64`)

```bash
sudo apt install ./iarsee-0.1.2-Supernintendo-Chalmers-linux-x86_64.deb
iarsee
```

### Portable `.tar.gz` (`x86_64`)

```bash
tar -xzf iarsee-0.1.2-Supernintendo-Chalmers-linux-x86_64.tar.gz
./iarsee-0.1.2-Supernintendo-Chalmers-linux-x86_64/bin/iarsee
```

Verify downloads against `SHA256SUMS.txt`:

```bash
sha256sum -c SHA256SUMS.txt
```

## Building from source

### Prerequisites (Ubuntu / Debian)

```bash
sudo apt install build-essential pkg-config \
  libfontconfig1-dev libx11-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libegl1-mesa-dev libvulkan-dev libasound2-dev
```

Optional runtime packages for full desktop security and notifications:

```bash
sudo apt install libsecret-tools bubblewrap libnotify-bin
```

### Build & verify

```bash
./scripts/linux/build.sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

### Packaging

```bash
# Builds .tar.gz and .deb (plus AppImage if appimagetool is in PATH or APPIMAGETOOL is set)
APPIMAGETOOL=/path/to/appimagetool ./scripts/linux/package.sh
```

Outputs are written to `dist/linux/` with `SHA256SUMS.txt`:
- `iarsee-0.1.2-Supernintendo-Chalmers-linux-x86_64.AppImage`
- `iarsee-0.1.2-Supernintendo-Chalmers-linux-x86_64.tar.gz`
- `iarsee-0.1.2-Supernintendo-Chalmers-linux-x86_64.deb`

## Linux integration & security

### XDG directories & permissions

- **Data / SQLite database:** `$XDG_DATA_HOME/iarsee/iarsee.sqlite3` (default `~/.local/share/iarsee/iarsee.sqlite3`)
- **Configuration & user themes:** `$XDG_CONFIG_HOME/iarsee/themes` (default `~/.config/iarsee/themes`)
- **State / Cache:** `$XDG_STATE_HOME/iarsee` and `$XDG_CACHE_HOME/iarsee`
- User data directories are created with mode `0700` and SQLite database files are hardened to `0600`.
- Theme and plugin discovery is independent of the current working directory, searching `$XDG_DATA_DIRS` (highest-precedence first), `<prefix>/share/iarsee`, `./`, and user XDG directories.

### Saved SASL credentials (Secret Service)

- Saved TLS SASL logins use the Freedesktop Secret Service keyring via `secret-tool` (compatible with GNOME Keyring, KWallet Secret Service, and KeePassXC).
- Passwords are piped exclusively over stdin — never passed on the command line or written to plaintext files.
- If `secret-tool` or an unlocked Secret Service daemon is unavailable, saving/loading logins fails closed with an explicit error and never falls back to plaintext.

### Process isolation & plugins

All seven Wasm plugins (`message-counter`, `pulse`, `tally`, `faq`, `quiz`, `studio`, `traffic`) and three native ELF plugins (`poll`, `spark`, `beacon`) are bundled and disabled by default:

- **Wasm workers:** Run in isolated child processes with `PR_SET_PDEATHSIG(SIGKILL)`, `PR_SET_NO_NEW_PRIVS`, `RLIMIT_CORE=0`, `RLIMIT_FSIZE=0`, and `RLIMIT_DATA=512 MiB`, in addition to Wasmtime fuel and memory limits with no WASI imports.
- **Native ELF plugins (`--native-app`):** Require explicit launch-time authorization with the exact absolute ELF path (`iarsee --native-app /abs/path/to/poll`). Executables are checked for symlinked ancestors, executable mode, ELF magic bytes, and SHA-256 image fingerprint.
- **Isolated native ELF plugins (`--isolated-app`):** Run inside a `bubblewrap` (`bwrap --unshare-all --die-with-parent --new-session`) Linux namespace sandbox with read-only system/plugin binds, no network namespace, and no access to `$HOME` or host data. If `bwrap` or unprivileged user namespaces are unavailable, launch fails closed and never silently downgrades to unsandboxed execution.
- **Signed local packages:** `--plugin-package keygen|sign|install` works identically on Linux for both Wasm and extensionless ELF components.
- **Developer hot reload:** `--watch-plugins` watches all discovered plugin directories (including extensionless ELF binaries).

### Native desktop notifications

Unfocused highlight/alert notifications dispatch via `notify-send` (`libnotify-bin`) with a direct `gdbus` fallback to `org.freedesktop.Notifications.Notify` (no shell interpolation).

### Optional Duet Tailcat experiment (`demos/duet`)

On Linux, `demos/duet` uses a private Unix-domain socket at `$XDG_RUNTIME_DIR/iarsee/duet-v1.sock` (falling back to `$XDG_STATE_HOME/iarsee/duet-v1.sock` or `$HOME/.local/state/iarsee/duet-v1.sock`, never `/tmp`) with directory mode `0700`, socket mode `0600`, idempotent shutdown cleanup, and `SO_PEERCRED` UID verification.

```bash
cd demos/duet && go test ./...
```

## Tested environment

- **OS:** Ubuntu 22.04.5 LTS (`x86_64`, Linux `6.8.0-1060-aws`)
- **Desktop / Display:** KDE Plasma KWin on X11 (`DISPLAY=:0`, non-composited)
- **Renderer:** WGPU OpenGL/EGL (`Mesa swrast`)
- **Checks:** `cargo fmt --check`, strict `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked` (97/97), `demos/duet` `go test ./...` (4/4), `--plugin-package keygen|sign`, and clean out-of-repo launch of `.tar.gz` and `.AppImage`.

## Screenshots (Linux)

- [Workspace](docs/screenshots/linux/workspace.png)
- [Supernintendo Chalmers About reel](docs/screenshots/linux/chalmers.png)
- [Plugins manager](docs/screenshots/linux/plugins.png)
- [Channel manager](docs/screenshots/linux/channel.png)
- [Tiled split panes](docs/screenshots/linux/split.png)
- [Floating pane](docs/screenshots/linux/floating.png)
- [Appearance controls](docs/screenshots/linux/appearance.png)

## Known limitations & differences from Windows

- **Non-composited X11 + Vulkan software (`llvmpipe`):** On non-composited X11 desktops without a hardware GPU, Mesa's Vulkan `llvmpipe` fails to present to 32-bit visuals, resulting in a blank window. Forcing WGPU's OpenGL/EGL backend works cleanly:
  ```bash
  VK_ICD_FILENAMES=/dev/null iarsee
  ```
- **Wayland, hardware Vulkan, fractional scaling & ARM64:** GPUI's Linux backend supports X11 and Wayland, and the build script supports `aarch64`, but Wayland compositors, hardware Vulkan GPUs, fractional Wayland scaling, and ARM64 packages were not tested in this VM.
- **Secret Service & `bwrap` runtime dependencies:** Saved SASL logins require `libsecret-tools` (`secret-tool`) and an unlocked Secret Service keyring; `--isolated-app` requires `bubblewrap` (`bwrap`) with unprivileged user namespaces enabled. Neither feature falls back to insecure alternatives.
- **AppImage native app paths:** Because AppImage mounts at an ephemeral `/tmp/.mount_*` path per run, authorize native ELF plugins from a stable user path such as `~/.local/share/iarsee/plugins/<id>/<id>`.
- **Packages are unsigned:** The `.AppImage`, `.deb`, and `.tar.gz` artifacts are not GPG-signed; verify integrity with `SHA256SUMS.txt`.
