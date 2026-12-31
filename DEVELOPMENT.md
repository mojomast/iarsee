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

The [WIT component](plugins/app.wit) and [native SDK](sdk/README.md) share
eight event types, including `restore`. Each v3 instance has its own queue. Rendering consumes
the latest view, so app latency stays off the UI thread. Loss is explicit:
`gap` reports missed events. Disabling removes the grant and discards late replies.
Wasmtime compiles guest bytes inside a separate job-limited helper. Native
apps run in a Windows job with either an AppContainer token or explicit
full user access. Only run code you trust. [Package signatures](PACKAGES.md)
bind the manifest and component to an independently verified key.
The [plugin guide](plugins/README.md) documents the exact limits.
See [sandbox decisions](PLUGIN-RESEARCH.md) for the sources, test plan and
limits of the Windows process model. `channel.commands` and `channel.activity`
are opt-in additions; both leave the existing WIT signature unchanged.
`channel.reply` also requires `channel.commands`. Only addressed requests
may produce automatic replies. Check `deliver` in `src/plugins/apps.rs`
for validation and throttling, and `Workspace::send_scoped` for the final
membership and wire-size checks. `app.storage` supports a single 1 KiB
snapshot. See [widgets](WIDGETS.md) for the interactive view grammar.

Run `cargo run --locked -- --watch-plugins` for local development. A rescan
stops all apps and requires fresh review. `/plugin reload` triggers it manually.

## Run checks

From a source checkout on Windows with Rust MSVC, the C++ Build Tools and
Windows SDK installed:

```powershell
cargo fmt --check
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked --manifest-path sdk/Cargo.toml --all-targets --target-dir target/sdk
cargo clippy --locked --manifest-path sdk/Cargo.toml --all-targets --target-dir target/sdk -- -D warnings
cargo test --locked --manifest-path sdk/beacon/Cargo.toml --target-dir target/beacon
cargo build --locked --release --manifest-path sdk/Cargo.toml --examples --target-dir target/sdk
cargo test --locked portable_examples_run_in_appcontainer_and_stop_on_drop -- --ignored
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
python -B verify_portable.py iarsee-0.1.2-Supernintendo-Chalmers.zip
```

Use `python portable.py --development` for a separate local
`target/iarsee-windows-dev.zip` and checksum during development.
The verifier compares every entry against the build outputs, runs all Wasm
worker protocols and tests a signed install and update in a temporary folder.
Inspect the archive and notices before publishing. Compare its SHA-256
with `Get-FileHash .\iarsee-0.1.2-Supernintendo-Chalmers.zip`. The checksum verifies
file integrity; it does not identify the publisher.

For a desktop smoke check on an interactive Windows session with Pillow and
pywin32 installed, run:

```powershell
python smoke.py --portable iarsee-0.1.2-Supernintendo-Chalmers.zip F1 RIGHT SPACE SPACE LEFT ESC /split /float /effects ESC /demos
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
- SQLite data and app storage snapshots live in `~/Library/Application Support/iarsee/` (overridable via `IARSEE_DATA_DIR`).
- Saved TLS SASL passwords use the macOS Keychain via `Security.framework` (`src/credentials.rs`, service `com.mojomast.iarsee`), identity-bound by SHA-256 of host, port, nick, and account.
- Wasm worker subprocesses (`src/plugins/wasm_worker.rs`) run in dedicated process groups killed on drop (`SIGKILL`) with `setrlimit` caps (`RLIMIT_CORE=0`, `RLIMIT_FSIZE=0`, `RLIMIT_NOFILE=64`). Isolated native apps (`--isolated-app` in `src/plugins/launcher.rs`) run under `/usr/bin/sandbox-exec` with a default-deny Seatbelt profile blocking network and filesystem writes, and fail closed if `sandbox-exec` is unavailable (macOS does not provide Windows AppContainer SIDs).
- Background highlight/mention alerts bounce the Dock icon via `NSApplication::requestUserAttention:` (`src/automation.rs`).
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
icon. The second places the wordmark over the original Genesis landscape.
Run `python assets/make_chalmers.py` to rebuild the 0.1.2 title card.
`src/ui/about.rs` renders the starfield, copper bars and looping release
text, with a separate reader for reduced motion. The two type generators
`assets/make_pixel.py` and `assets/make_display.py` use fontTools.
