# iarsee roadmap

Genesis is a Windows x64 preview. The order below reflects priorities, with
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

## Next · everyday use

| Work | What would demonstrate readiness |
| --- | --- |
| Connection profiles and Windows credential storage | Restore networks by opt-in, rotate a password and forget an account without exposing secrets in configuration, history, logs or app events. |
| Network compatibility | Replay sanitized transcripts from different servers and bouncers. Exercise capability changes, nick collisions, connection loss, failed joins, read markers and backfill. Keep replay separate from fresh app input. |
| Window layout and keyboard use | Restore pane geometry and drafts after a restart. Check focus, cursor position, text selection and scroll anchoring across scale changes. Support keyboard navigation of every panel. |
| Aliases, popups and moderation | Give common nick and channel actions the same validation as typed commands. Test expansion, quoting, cancellation and errors before adding script execution. |
| Data control and distribution | Add retention settings, migration tests, a clear local deletion workflow, signing and a documented rollback path. |

## Then · extensibility and compatibility

1. **App development.** Publish a starter and versioned bindings. Add tables
   and forms, diagnostics for dropped events, and local development reload.
   Reject incompatible manifests before startup and re-request changed grants.
2. **Reliable state.** Test slow apps at sustained message rates. Evaluate
   event IDs, cursors, snapshots and an explicit reset when replay is unavailable.
   A poll should disclose when the count is incomplete.
3. **Classic workflows.** Track `.mrc` commands, identifiers, events and timers
   against fixtures individually. Require explicit consent for executing a
   script. Existing aliases cover a small subset of these use cases.
4. **More windows.** Explore independent OS windows and additional tiles after
   the two-pane layout restores reliably across mixed-DPI displays.

The [extension research](PLUGIN-RESEARCH.md) explains the API tradeoffs.
A public package catalog depends on provenance, updates and rollback.

## Research · trusted peers

Beacon exercises a private loopback relay in Rust. Duet exchanges a pair of
signal lights through an explicitly started Go helper. Neither grants a
general network capability to a Wasm app.

Before a built-in peer service, verify mutual device identity, expiry, visible
connection status and immediate revocation across two Windows machines. Test
LAN, independent NATs, blocked UDP, relay outages and changed keys. Require a
security review before widening access. See [peer design and risks](PEERS.md).

## Measurement plan

Profile release builds with 100,000 wrapped messages, 20,000 nicknames and
bursts of incoming traffic. Record hardware, display scale, refresh rate,
frame-time percentiles, input latency, memory and idle CPU. Compare rendering
presets with the same transcript. These are proposed workloads; Genesis has
no published performance benchmark.
