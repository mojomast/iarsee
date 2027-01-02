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
| Signed browser | `src/ui/catalog.rs`, `src/plugins/packages.rs` | Verify the key independently and recheck the reviewed bytes at install. |
| Local routines | `src/automation.rs`, `src/workspace.rs` | Bound work per event, reject history and self echoes, revoke on leave. |
| Detached windows | `src/ui/chat_window.rs` | Check connection identity and destination before sending. |
| Contacts | `src/ui/contacts.rs`, `src/peers.rs`, `src/peers/{identity,session,transfer}.rs` | Invitation expiry, vault failures, transfer consent, recovery and no-overwrite saves. |
| Private LAN rooms | `crates/native`, `crates/delivery`, `src/peers/identity/rooms`, `src/ui/rooms` | [Integration ledger](docs/independence.md), interrupted delivery, protected copies and fresh bilateral app consent. |
| Paired apps | `src/peers/play.rs`, `src/plugins/peer.rs`, `src/ui/contacts/apps.rs` | [Definition format](demos/ready-board/README.md), exact-byte matching, round grants, offline previews and loopback tests. |
| Desktop ports | `src/platform.rs`, `src/credentials.rs`, `src/plugins/launcher.rs` | [Native checklist](PORTING.md), [Linux](LINUX.md), [macOS](MACOS.md) and [worker supervision](UNIX-WORKERS.md). |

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

### LAN room recovery checks

On a connected build machine, run `python -B scripts/check_independence.py`
once to resolve and check all eleven locked standalone manifests. Fetching
only the desktop and SDK dependencies misses the isolated experiments.
Repeat with `python -B scripts/check_independence.py --offline` before
testing without internet. Keep the default `target/independence-check`
local to this checkout. Avoid sharing build outputs between worktrees. The
two real-time native timeout checks run separately with
`cargo test --offline --locked -j1 --manifest-path crates/native/Cargo.toml --test rooms -- --ignored --nocapture`.
Allow at least 25 seconds. The desktop tests use an injected vault. The operator-assisted Windows
`scripts/rooms_smoke.py` checks IRC isolation on loopback. Use temporary
identities there: deleting its temporary directories cannot remove OS credentials.

For real vault checks use disposable OS accounts and profiles, synthetic
messages and a separate test LAN with internet blocked. Use matching builds
and record the platform, build hash and outcome without credentials or chat text.

1. Follow [the LAN walkthrough](GUIDE.md#private-lan-rooms). Save one
   identity, exchange ten distinct messages and save a chat and an unsent
   draft. Send another message. Confirm a second save cannot replace either copy.
2. Exit both clients and disconnect the test LAN. Start the first client.
   Deny vault access and confirm there is no plaintext fallback. Restore access,
   restore the device and cancel fingerprint review once before revealing.
   Verify the saved senders, receipt labels and both pages. The last message
   and draft should be absent from saved chat. Verify the separate draft.
3. Confirm deletion of one copy. Restart and verify the other copy remains
   readable. Inspect the test profile, SQLite journals and IRC history for
   synthetic plaintext. Repeat in the opposite deletion order.
4. Reconnect the test LAN, pair afresh and approve Pixel Board on both ends.
   Draw, leave a draft and interrupt delivery. Confirm both clients detect
   the loss. Record detection time separately from pairing time. Cancel one
   reconnect after creating an invitation. Verify the old draft remains and
   an incorrect device card or stale original invitation fails review.
5. Swap host and guest roles and [reconnect](GUIDE.md#reconnect-after-an-interruption).
   Confirm the previous chat is read-only, its draft stays out of the new
   composer and new receipts leave old labels unchanged. Verify that sharing
   needs two new approvals and the board starts blank. Explicit Leave must
   give no reconnect option.
6. Follow the [protected outbox walkthrough](GUIDE.md#queue-text-for-delivery-after-restart).
   Queue two messages on one device and one on the other, exit both processes,
   restart offline and restore. Inspect the encrypted database and journals
   for synthetic plaintext. Try a second process on the same profile while
   the outbox is open: the lease should block it.
7. Restore LAN access. First exchange with one person receiving only, then
   swap roles and exchange in both directions. Confirm the pending and
   received counts after each operation. Check that neither an ordinary
   room nor a changed peer can retrieve queued text. Delete the outboxes
   and verify that independent protected copies remain available.
8. Move a read-only board window, close it with Escape, reopen it and
   confirm the original client receives another remote edit. Leave, restore
   the identity on that same client and [save a personal layout](GUIDE.md#save-a-personal-room-layout).
   Restart offline. Check that restore alone leaves Classic selected and
   opens no app windows. Apply the layout and verify placement after fresh
   approvals and manual opening. Clear it, reopen it and confirm the saved
   device and copies still work.
9. Before exchanging cards in another fresh setup, [share a Creative Studio
   template](GUIDE.md#share-a-starting-view) between two clean profiles.
   Review it, change the clipboard to another template and apply the original
   review. Check that the original view is selected and the saved layout
   is unchanged. Repeat with **Keep current view** and verify typed fields
   survive. Reject extra personal fields without displaying the input.
   Complete pairing and confirm both apps still need fresh approvals.

Use synthetic data and disposable clipboards with history and sync disabled.
Dispose of the test accounts and profiles together with their credentials.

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

From an Independence source checkout on Windows with Rust MSVC 1.100.1+
(Beacon minimum), rustfmt, Clippy, C++ Build Tools, Windows SDK, CMake
and NASM installed:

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
`cargo test --locked peers::tests` uses a private relay fixture for encrypted
chat and transfer checks. It exercises wrong recipients, stale tokens,
declines, destination collisions and revocation. Public-relay and physical
device tests require two consenting testers. See [Contacts](PEERS.md).
`src/workspace/tests.rs` drives Pulse with ordinary chat, a DM, a notice,
batch-tagged history, a different channel and an action. It checks counts,
the draft, the outbound queue and revocation on PART. The Spark tests
compare charts with the [upstream utility](sdk/spark/README.md).
Run [Beacon](sdk/beacon/README.md) and [Duet](demos/duet/README.md) tests
separately. Local relay tests leave Internet connectivity unverified.

## Make a portable preview

For the published packages and verification instructions, see the
[Ritz release](https://github.com/mojomast/iarsee/releases/tag/v0.1.4).
To reproduce Ritz, use the instructions at that tag. The steps below
build **0.2.0 Independence** from `integration/independence` on Windows;
see [Linux](LINUX.md) and [macOS](MACOS.md) for their packaging commands.

Use a clean checkout. The full package additionally needs Python 3.11+,
`cargo-about`, CMake, NASM and `clang` on PATH. The packaging build uses
Clang in MSVC mode to remap C diagnostic paths in both the host and Beacon;
both use AWS-LC and Tailcat. The Go demo ships as source. The following
commands build the Windows binaries, gather dependency notices, and package
tracked resources with an explicit list of executables. Fetching in advance
lets `cargo-about` inspect all locked metadata offline.

```powershell
cargo install cargo-about --version 0.9.3 --locked --features cli --bin cargo-about
python build_preview.py
cargo fetch --locked
cargo fetch --locked --manifest-path sdk/Cargo.toml
cargo fetch --locked --manifest-path sdk/beacon/Cargo.toml
cargo about generate --frozen --fail -o target/NOTICES.txt notices.hbs
cargo about generate --frozen --fail -c about.toml -m sdk/Cargo.toml -o target/SDK-NOTICES.txt notices.hbs
cargo about generate --frozen --fail -c about.toml -m sdk/beacon/Cargo.toml -o target/BEACON-NOTICES.txt notices.hbs
python portable.py
python -B verify_portable.py iarsee-0.2.0-Independence-Windows-x64.zip
python -B scripts/check_packaged_sdk.py iarsee-0.2.0-Independence-Windows-x64.zip
```

Use `python portable.py --development` for a separate local
`target/iarsee-windows-dev.zip` and checksum during development.
The verifier compares every entry against the build outputs, runs all Wasm
worker protocols, checks the signed Maple demo and tests a signed install,
tamper rejection and update in a temporary folder.
The SDK check runs Rust code from the product. Use trusted builds only.
It copies the 29 required files to a fresh directory and runs the locked
tests, shared poll and silent sequencer with Cargo offline. It also creates
and customizes a standalone poll starter, generates that project's own
lockfile offline and checks its test output and final tally. On Linux pass
the extracted `usr/share/iarsee/sdk` directory. On macOS pass the bundle's
`Contents/Resources/sdk` directory.
Inspect the archive and notices before publishing. Compare its SHA-256
with `Get-FileHash .\iarsee-0.2.0-Independence-Windows-x64.zip`. The checksum verifies
file integrity; it does not identify the publisher.

The `Independence release candidates` workflow builds on native Windows x64, Linux
x86_64 and macOS runners on `integration/independence` or manual dispatch. Download the
archives and checksums from the run's artifacts; it does not publish a release
or use signing secrets. The Linux job produces a tarball and Debian package,
not an AppImage. The macOS universal bundle is ad-hoc signed, not notarized,
and may be blocked by Gatekeeper. Artifacts are candidates for review, not
proof of publisher identity or a substitute for interactive platform tests.

With Pillow and pywin32 installed, run
`python -B scripts/windows_preview.py target/iarsee-windows-dev.zip`
for the caption, scrolling and timing checks. It creates a private Windows
desktop and a separate evidence directory under `target`. The disposable
profile and local Lab do not establish internet isolation.

Add `--creator` for keyboard-driven creator captures. On the calibrated
Windows 11 display (125%, 1493 × 934 captured window), use
`--creator-journey` instead to exercise a bundled Studio draft, voting,
Save As, Escape, workspace edits and local approval changes before drawing.
The script posts messages only to the private test window. It checks
reviewed control pixels before each click. A changed font, theme, scale or
layout can stop the run. Inspect the last PNG and review the changed
control before updating a reference in `scripts/creator_journey.py`.
This path avoids the system clipboard, file pickers and vault.

For additional manual checks use a dedicated interactive test session.
The following commands can change focus even with `--behind`:

```powershell
python smoke.py --portable target/iarsee-windows-dev.zip --check-scroll
python smoke.py --portable target/iarsee-windows-dev.zip --behind ESC F1 RIGHT SPACE SPACE LEFT ESC /split /float /effects ESC /demos
python smoke.py --portable target/iarsee-windows-dev.zip --behind F4 TYPE:rust ESC '/whois fern' ESC F6 ESC F9 ESC F3 ESC F2
python smoke.py --portable target/iarsee-windows-dev.zip --behind /detach DETACHED 'Hello from the second window' 'TYPE:New draft' MAIN /next /prev /peers
```

This extracts the ZIP under `target`, opens its own process, asserts Windows
caption hit targets and captures `target/preview*.png` for visual review.
Use only a package you built or trust. Check that the title bar fits, both
panes keep their own scroll positions, and Escape returns focus to the
composer. Test a reviewed draft with an empty composer and an existing draft.
Keep fixtures fictional; never publish live chat screenshots or `data/`.

`--check-scroll` uses its own fresh profile and a small window. It compares
the centers of Settings and Plugins before and after wheel and page-key
input. Inspect the captures for fixed headers and footers and reachable
final actions. A visual change alone cannot prove the right action is visible.

## Rebuild artwork

Generated artwork and fonts are checked in. With Pillow, NumPy and SciPy,
run `python assets/make_icon.py` before `python assets/make_genesis.py`.
The first script draws the stacked logo, horizontal wordmark and multi-size
icon. The second places the wordmark over the original Genesis landscape.
Run `python assets/make_ritz.py` for the Ritz marquee. The skyline in
`src/landscape/ritz.rs` uses the local clock and calendar.
Run `python assets/make_vermont.py` for the Vermont title card. The seasonal
channel scenes are rendered by `src/landscape/vermont.rs`. The previous card
can be rebuilt with `python assets/make_chalmers.py`.
`src/ui/about.rs` renders the starfield, copper bars and looping release
text, with a separate reader for reduced motion. The two type generators
`assets/make_pixel.py` and `assets/make_display.py` use fontTools.
