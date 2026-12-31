# iarsee roadmap

This roadmap covers the desktop previews. The order reflects priorities, with
acceptance criteria for deciding when a feature is ready. There are no
committed dates for later milestones.

## 0.1.0 preview · Genesis

- **Chat:** offline Lab, TLS connections, session SASL PLAIN, IRCv3 capability
  negotiation, channels, queries, reconnect and rejoin, commands and aliases.
- **Desktop:** two tiled conversations or one floating secondary pane, drafts,
  palette, search, member list, five theme packs and configurable pixel type.
- **Storage:** local settings and opt-in channel history with SQLite FTS5.
- **Apps:** Wasm observers, local tools and channel apps. The v3 interface
  also supports explicitly trusted native programs. Six examples are in
  the portable ZIP. The [Duet experiment](demos/duet/README.md) is source only.

See the [guide](GUIDE.md) for usage and [development notes](DEVELOPMENT.md)
for the tests and packaging process.

## 0.1.2 · Supernintendo Chalmers

- **Desktop:** `/start`, the animated changelog and credits reel, opt-in layout
  restoration, saved profiles and explicit Windows Credential Manager controls.
- **Chat:** live capability changes, nickname popups, channel administration,
  highlights, ignores, timers, expanded aliases and local text scripts.
- **Apps:** Studio, FAQ, Quiz and Traffic bring the portable total to ten.
  Tables, forms, progress bars and pixel art work in panels, docks and separate
  app windows. New grants cover requests, anonymous activity, rate-limited
  replies and bounded local snapshots.
- **Windows isolation:** Wasm workers, native jobs, opt-in AppContainer,
  executable approval, signed local installs and updates, reload with revocation
  and missed-event diagnostics. See [security decisions](PLUGIN-RESEARCH.md).

## 0.1.3 · Vermont

- [Signed local catalog](PACKAGES.md) with permission review, pinned updates
  and Maple, a separately installable Wasm vote.
- [Channel scripts](AUTOMATION.md) with counters, conditional routines and
  synthetic Lab events. Scripts emit local notices only.
- [Detached conversations](CHAT-WINDOWS.md) with independent drafts and scrolling.
- [Trusted contacts](PEERS.md) with temporary encrypted chat and file offers.
- [Vermont](themes/README.md) with five seasonal scenes and a new release reel.
- [Linux and macOS integration](PORTING.md): platform storage, native menus,
  notifications, worker supervision, build scripts and staging checks.

## 0.1.4 · Ritz

- [IRC directory and nickname cards](CHANNELS.md), with Lab fixtures.
- [Script Studio](AUTOMATION.md) for testing local scripts line by line.
- [Marketplace](PACKAGES.md) with manual online checks and signed packages.
- [Friends and groups](PEERS.md) with local bookmarks and verified device keys.
- [Ritz desktop](DESKTOP.md): animated skyline, theme overrides, unread widget
  and [pixel portraits](themes/README.md).
- [Unread navigation, function keys and filtered history](GUIDE.md#ritz-shortcuts),
  plus explicit HTTPS link review and image previews.
- [Desktop preview](https://github.com/mojomast/iarsee/releases/tag/v0.1.4) for Windows x64, Linux x86_64 and universal macOS. See [native verification](PORTING.md).

## Next · everyday use

| Work | What would demonstrate readiness |
| --- | --- |
| Connection profiles and credential storage | Exercise password rotation and account changes in Windows Credential Manager, Linux Secret Service and macOS Keychain. Keep connections manual. |
| Network compatibility | Replay sanitized transcripts from different servers and bouncers. Exercise capability changes, nick collisions, connection loss, failed joins, read markers and backfill. Keep replay separate from fresh app input. |
| Window layout and keyboard use | Test restoration across mixed-DPI displays, focus, text selection and scroll anchoring. Support keyboard navigation of every panel. |
| Aliases, popups and moderation | Exercise permissions and server errors on more IRC networks. Extend the local text scripting fixtures. |
| Data control and distribution | Add retention settings, migration tests, a clear local deletion workflow, signing and a documented rollback path. |

## Then · extensibility and compatibility

1. **App development.** Publish a starter and versioned bindings. Extend
   widget accessibility and app diagnostics.
   Reject incompatible manifests before startup and re-request changed grants.
2. **Reliable state.** Test slow apps at sustained message rates. Evaluate
   event IDs, cursors, snapshots and an explicit reset when replay is unavailable.
   A poll should disclose when the count is incomplete.
3. **Classic workflows.** Track `.mrc` commands, identifiers, events and timers
   against fixtures individually. Require explicit consent for executing a
   script. Existing aliases cover a small subset of these use cases.
4. **More windows.** Test cross-monitor scaling and text selection. Consider
   opt-in restoration of detached conversations after manual reconnect.

The [extension research](PLUGIN-RESEARCH.md) explains the API tradeoffs.
A public package catalog depends on provenance, updates and rollback.

## Research · trusted peers

Beacon exercises a private loopback relay in Rust. Duet exchanges a pair of
signal lights through an explicitly started Go helper. Neither grants a
general network capability to a Wasm app.

Before expanding the experimental peer service, verify mutual device identity, expiry, visible
connection status and immediate revocation across two Windows machines. Test
LAN, independent NATs, blocked UDP, relay outages and changed keys. Require a
security review before widening access. See [peer design and risks](PEERS.md).

## Measurement plan

Profile release builds with 100,000 wrapped messages, 20,000 nicknames and
bursts of incoming traffic. Record hardware, display scale, refresh rate,
frame-time percentiles, input latency, memory and idle CPU. Compare rendering
presets with the same transcript. These are proposed workloads; Genesis has
no published performance benchmark.
