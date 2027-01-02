# iarsee roadmap

**Your conversations. Your applications. Your rules.**

The long-term aim is *iarsee — A programmable private internet for you
and your friends.* People should be able to assemble a shared desktop
while keeping personal settings, local data and permissions under their
own control. See the [comparison of existing platforms](docs/competitive.md).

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

## Independence through 1.0

Development is on one integration line for **0.2.0 · Independence**.
Each row below is a release gate. A tested component can ship earlier once
its desktop integration and failure cases pass. See the [integration
ledger](docs/independence.md) for evidence and open work.

| Target | What users should be able to do | Evidence required |
| --- | --- | --- |
| **0.2 Independence** | Choose Create Room, Join Room, IRC or Lab. Exchange private messages directly on a LAN with no accounts or internet. | Two processes, then two desktop machines with internet blocked. Confirm the destination, keys, expiry, leave and delivery states. Time ten fresh setups; target median under 60 seconds. |
| **0.3 Identity** | Keep a device, recognize a contact and notice a replacement. Choose a portrait or scan an invitation. | Test vault denial, lost devices, revocation, local encryption, migration and recovery on each OS. Inspect journals and backups. |
| **0.4 Everywhere** | Recover from a broken connection and see which messages arrived. Opt into remote routes. | Crash at each write boundary; reconnect with bounded retries, gaps and duplicates. Separately test non-overlapping uptime via an authenticated ciphertext mailbox with quotas, expiry and deletion. |
| **0.5 Playground** | Draw and maintain a list or poll together. | Three clients converge after concurrent edits, loss and replay; revoking access stops queued effects. Restore protected app state after restart. |
| **0.6 Workshop** | Modify a starter locally, simulate multiple participants and inspect permissions. | An unfamiliar developer completes a change in ten minutes. Test version negotiation, quotas, isolation, stale output and existing v3 apps. Evaluate Script Studio against synthetic events only. |
| **0.7 Community** | Invite, remove, leave and block in private groups. | Authenticated membership changes survive contention. Three members keep communicating when the creator leaves. Rejoining requires current authorization. |
| **0.8 Pocket** | Use the same messaging engine without the desktop shell. | Headless interoperability fixtures, mobile compilation and lifecycle study, background and memory budgets. |
| **0.9 Trust** | Understand privacy limits, recover safely and verify an installation. | Start now: threat model, dependency and permission reviews, data-loss drills, platform measurements, reproducible test instructions and packaging checks. |
| **1.0 Public release** | Rely on supported clients for daily conversations. | Independent security assessment and retest, zero unresolved critical/high findings or known data-loss defects, 30 days of daily use on all three OSes, complete keyboard journeys and screen-reader/scaling checks, signed packages, notarized macOS distribution, verifiable updates and documented limitations. |

The full acceptance run uses Alice, Bob and Charlie. Bob goes offline
while the other two edit, catches up, then continues with Charlie after
Alice exits. Alice must catch up on return. Record every service used.
The legacy trusted-host rooms cannot pass the creator-offline test.

### Rooms as workspaces

- **0.2, first priority:** direct private messaging, device continuity,
  protected storage, delivery and recovery. The preview supports manual
  reconnect, offline draft and chat copies, and reviewed delivery from a
  separate protected outbox after restart. Both devices must be reachable.
  Personal room layouts now save a starting view and two window rectangles
  under a separate key. Verify restart on each platform and changes of
  display before relying on placement. Fresh Create and Join can review
  one of four bundled templates for this setup. Validate the handoff on
  two physical machines and confirm each app needs separate approval.
- **0.3–0.5:** extend protected recovery to app state, introduce
  versioned resources and revocable transfers. Bring the isolated sprite
  handoff and SDK poll into reviewed room apps. Add personal notes,
  dashboards and tasks. Separate saved edits from transient presence.
- **0.2 creator preview:** [App Studio](docs/app-studio.md) and
  [Workspace Manager](docs/workspace-manager.md) support local editing,
  consent review, synthetic simulation, and portable definitions. Complete
   keyboard-only operation and multi-platform storage testing. Two-device
   live polls and counters now bind both decisions to the room and exact
   version. Next, recover values after independent restart and reapproval.
- **0.6:** extend the graphical tools with the SDK starter workflow.
  The source checkout's offline CLI can compare two validated
  projects. Review source and licenses before remixing;
  preserve lineage and issue new identities. Extend signed packages with
  inspect, disable, update, rollback, export, deletion and uninstall.
  Keep receipt, installation, trust, grants and execution distinct.
- **0.7–0.9:** before enabling groups on the desktop, test durable
  freshness, crash recovery after MLS processing, membership contention
  and authenticated catch-up across independent processes. The experimental
  mailbox can promote an authenticated staged body after restart. Close
  the earlier gap between MLS processing and protected staging before
  enabling delivery through a self-hosted service.
  Then add verified communities, shared launchers, documents, games
  and dashboards. Templates suggest layouts, themes and tools. Test
  Friends, Arcade, Personal and Music Room after their components work.
  Keep notifications, network, automation, typography, contrast, motion
  and windows local. Profile performance and review cross-app data flows.
- **1.0 acceptance extension:** repeat the creator-offline journey in
  Creative Studio. Transfer a sprite with approval, remix a poll and
  review it on another device. Rejoin, converge and export the workspace.
  Import on a fresh device with zero private data or inherited privileges.
- **Beyond 1.0:** assess webxdc compatibility, Wasm Component Model
  bindings, JavaScript/TypeScript tooling, portable skins and sounds,
  more mobile targets, collaborative games, tile editors and sequencers.
  Consider `/build` only with an explicit provider choice, a preview of
  exactly what leaves the device, validation against the public schema,
  isolated execution and ordinary grant review. No model receives room
  history, credentials or authority to expand its own permissions.

## Continuing IRC and desktop work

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
