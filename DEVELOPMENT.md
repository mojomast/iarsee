# Development and verification

The design starts with a conversation someone can follow in any IRC client.
For a feature like a poll, write down what each participant types and what a
client with no extension will see. Build that exchange in the offline Lab,
then repeat it against a local server. Only add a second transport if the
interaction needs something IRC cannot provide, such as private state shared
between two verified devices.

## Follow one message

Suppose `fern` types `vote B` in `#lounge` while a poll is running.

1. **Parse.** A Tokio connection task validates the IRC frame and parses tags,
   prefix, command and parameters. Registration and keepalive stay on the
   network side. The UI receives a typed `NetEvent`.
2. **Apply.** The session uses the server's case mapping and channel rules to
   route the message. It updates the timeline, unread count and highlight
   state. The workspace checks the original wire event for batch tags and
   the exact target before deciding whether an app may see it.
3. **Dispatch.** The optional log and the app each have their own eligibility
   check. A poll granted access to that connection and channel receives a
   `chat` event. A poll in a different channel gets nothing. Repainting or
   searching the conversation does not enqueue a vote.
4. **Reduce.** The example stores the latest answer for each lowercased nick.
   `vote A` from `fern` replaces the previous answer. This makes a useful
   informal poll; a person who changes nick can vote again.
5. **Present.** The app returns a view. The host draws the counts and known
   actions. Only a command or action can return a draft. Before insertion,
   the host checks the app, current suggestion, channel and empty composer.
   The user can still edit or discard the result.

```text
IRC connection → parsed event → session → workspace → timeline
                                              ├─→ optional SQLite worker
                                              └─→ granted app queue → panel
                                                                   ↓ user review
IRC connection ← validated send ← Enter in the active composer ← draft
```

### Where to make changes

Paths are relative to the [source tree](https://github.com/mojomast/iarsee).

| Area | Start here | Check |
| --- | --- | --- |
| Protocol and state | `src/network.rs`, `src/model.rs`, `src/state.rs` | Frame sizes, server capabilities, JOIN/PART, nickname changes and reconnect. |
| User actions | `src/commands.rs`, `src/workspace.rs`, `src/ui.rs` | Typed command and palette behavior, active target, drafts and recall. |
| Desktop | `shell.rs`, `chrome.rs`, `timeline.rs`, `panels.rs` under `src/ui/` | Focus and scrolling in tiled, floating and compact layouts. |
| Text and color | `src/ui/phosphor.rs`, `src/formatting.rs`, `src/theme.rs` | Font fallback, wrapping, selection and invalid theme edits. |
| Persistence | `src/storage.rs` | Queue pressure, search scope and logging exclusions. |
| Extensions | `src/plugins.rs`, `src/plugins/apps.rs`, `sdk/src/lib.rs` | Grant lifecycle, limits, gaps, failure isolation and draft review. |

### Rendering method

GPUI Kit supplies the Windows windowing, Direct3D 11 rendering and text
layout. For short printable ASCII lines that fit, `fontdue` rasterizes the
95 characters into a sheet at the display's physical size. Coverage of
neighboring pixels produces the edge light. The texture option shades
alternate rows inside the glyphs. The cache keeps up to 32 sheets keyed
by size, color and effects. It caches letters independently of chat content.

A selectable label underneath supplies hit testing. A line that needs
wrapping, formatting or a different script goes through the native shaper
as a unit. Test mixed scripts, long URLs, selected text and Windows scaling
when changing either path.

### Extension boundaries

The [WIT component](plugins/app.wit) and [native SDK](sdk/README.md) use the
same five event types. Each v3 instance has its own queue. Rendering consumes
the latest view, so app latency stays off the UI thread. Loss is explicit:
`gap` reports missed messages. Disabling removes the grant and output handle.
Wasm has memory and fuel limits. Native subprocesses have a reply deadline,
but can independently read files and use the network. Only run code you trust.
The [plugin guide](plugins/README.md) documents the exact limits.

## Run checks

From a source checkout on Windows with Rust MSVC, the C++ Build Tools and
Windows SDK installed:

```powershell
cargo fmt --check
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked --manifest-path sdk/Cargo.toml --all-targets --target-dir target/sdk
cargo clippy --locked --manifest-path sdk/Cargo.toml --all-targets --target-dir target/sdk -- -D warnings
```

The host tests use scripted loopback IRC and injected session events.
`src/workspace/tests.rs` drives Pulse with ordinary chat, a DM, a notice,
batch-tagged history, a different channel and an action. It checks counts,
the draft, the outbound queue and revocation on PART. The Spark tests
compare charts with the [upstream utility](sdk/spark/README.md).
Run [Beacon](sdk/beacon/README.md) and [Duet](demos/duet/README.md) tests
separately. Local relay tests leave Internet connectivity unverified.

## Make a portable preview

Use a clean checkout. The full package additionally needs Python 3.11+,
`cargo-about`, CMake, NASM and `clang` on PATH. The packaging build uses
Clang in MSVC mode to remap C diagnostic paths in Beacon's dependencies;
the base client uses Rust MSVC. The Go demo ships as source. The following
commands build the Windows binaries, gather dependency notices, and package
tracked resources with an explicit list of executables. Fetching in advance
lets `cargo-about` inspect all locked metadata offline.

```powershell
python build_preview.py
cargo fetch --locked
cargo fetch --locked --manifest-path sdk/Cargo.toml
cargo fetch --locked --manifest-path sdk/beacon/Cargo.toml
cargo about generate --frozen --fail -o target/NOTICES.txt notices.hbs
cargo about generate --frozen --fail -c about.toml -m sdk/Cargo.toml -o target/SDK-NOTICES.txt notices.hbs
cargo about generate --frozen --fail -c about.toml -m sdk/beacon/Cargo.toml -o target/BEACON-NOTICES.txt notices.hbs
python portable.py
```

Inspect the archive and notices before publishing. Compare its SHA-256
with `Get-FileHash .\iarsee-0.1.0-preview-Genesis.zip`. The checksum verifies
file integrity; it does not identify the publisher.

For a desktop smoke check on an interactive Windows session with Pillow and
pywin32 installed, run:

```powershell
python smoke.py --portable iarsee-0.1.0-preview-Genesis.zip F1 ESC /split /float /effects ESC /demos
```

This extracts the ZIP under `target`, opens its own process, asserts Windows
caption hit targets and captures `target/preview*.png` for visual review.
Use only a package you built or trust. Check that the title bar fits, both
panes keep their own scroll positions, and Escape returns focus to the
composer. Test a reviewed draft with an empty composer and an existing draft.
Keep fixtures fictional; never publish live chat screenshots or `data/`.

## macOS build and packaging

Platform-specific paths, modifiers, and OS boundaries live in `src/platform.rs`. On macOS:

- Resources resolve from `Contents/Resources/` inside `iarsee.app` (falling back to the executable directory and working directory when running from Cargo).
- SQLite data lives in `~/Library/Application Support/iarsee/iarsee.sqlite3` (overridable via `IARSEE_DATA_DIR`).
- Native application menus (`iarsee`, `File`, `Edit`, `View`, `Window`, `Help`) and `QuitMode::Default` with Dock reopen handling are installed in `src/main.rs`.
- Native traffic-light controls replace custom caption buttons; title-bar double-click and drag use GPUI's native macOS window APIs.
- Hardened Runtime entitlements (`macos/entitlements.plist`) request only `com.apple.security.cs.allow-unsigned-executable-memory` (required by Wasmtime JIT's `mprotect(PROT_EXEC)` without `MAP_JIT`) and `com.apple.security.network.client` (for IRC/TLS).

To build and package Universal 2 (`arm64` + `x86_64`) release artifacts on macOS:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
python3 build_macos.py --arch universal
python3 package_macos.py --arch universal
```

Use `--arch arm64` or `--arch x86_64` for single-architecture builds, and `--sign-identity "<Developer ID Application: ...>"` when signing with an Apple Developer ID certificate. Without `--sign-identity`, `package_macos.py` produces an ad-hoc-signed development preview and verifies it with `codesign --verify --deep --strict`.

macOS screenshots in `docs/screenshots/macos/` were captured on macOS 26.6.2 (build 25G83), Apple Silicon (`arm64`), running the Universal 2 `iarsee.app` bundle at 1600×1200 display resolution.

## Rebuild artwork

Generated artwork and fonts are checked in. With Pillow, NumPy and SciPy,
run `python assets/make_icon.py` before `python assets/make_genesis.py`.
The first script draws the stacked logo, horizontal wordmark and multi-size
icon. The second places the wordmark over the seeded landscape. The About
screen animates highlights in `src/ui/about.rs`. The two type generators
`assets/make_pixel.py` and `assets/make_display.py` use fontTools.
