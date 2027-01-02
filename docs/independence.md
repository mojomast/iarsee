# Independence integration ledger

Local branch `integration/independence`. Start from `v0.1.4` /
`5c329799a1aac53c0ff1605f31ba958c1914fb1d` (Ritz, draft #4 → Vermont).
Draft #3 → main has conflicts. Main at `cc14047` declares 0.1.2.
Platform PRs #1 and #2 remain open. No merges or publishing.
Base **T** = `b1c48f06e6acc64f7f8739baf714e9c3ee940183`: preserved
the 33 local Tailcat files on this branch. Windows locked build passed,
163 tests passed plus one ignored; including the worker, 164 passed.
Strict Clippy passed. Public relay, real vaults and physical devices remain open.

Windows 11, Rust/Cargo 1.100.1, 16 cores / 24 threads, about 64 GiB RAM,
20 GiB free disk at baseline. Keep desktop builds serialized, jobs 2.
Isolated component builds use one job each. Worktrees live inside `target`;
do **not** clean the root target directory while they are registered.

States: QUEUED → ACTIVE → READY FOR REVIEW → INTEGRATED → VERIFIED;
BLOCKED requires a recorded dependency. A worker's result alone cannot
advance an integration gate. Each worker owns its listed paths only.

| ID / owner | Base, paths | Dependency → acceptance | State / returned commit / verification | Next |
| --- | --- | --- | --- | --- |
| A coordinator | T, `crates/native`, `crates/room-core`, shared entries and manifests | pinned session → bounded events, delivery, terminal capacity | VERIFIED `4dc2084`, `96cdd9e`, `8928840` (worker `bf67a8f`); loopback and reducer | test real LAN failure modes |
| B groups | T, `experiments/mls` | pinned fixture keys and ordered commits → three-member exchange | VERIFIED fixture `fac8a6a` | authenticated membership, durable recovery and ordering review |
| C storage | T, `crates/private-store`, `src/peers/identity*` | vault key → separate authenticated snapshot | INTEGRATED `c0c005b`, `14cb2de` (worker `9e31cd1`); fake vault, journal recovery | real platform stores on disposable profiles |
| D connectivity | T, `crates/direct` | private IPv4 and verified devices → mutual TLS | VERIFIED loopback `96cdd9e`; policy only `5287799` | interrupted LAN sessions and explicit peer re-verification |
| E delivery | `9e31cd1`, `crates/delivery` | unique per-conversation store → atomic draft, outbox and dedup | VERIFIED standalone `fb191c4` (worker `7674002`) | bind persistent conversation IDs, allocate separate vault keys, commit before ACK |
| F controls | `d3d4ffc`, `src/ui/rooms/{apps,keys}.rs` | native service → keyboard activation and preserved rejected drafts | INTEGRATED `a469937` (worker `3b1e407`) | keyboard-only desktop walkthrough |
| G apps | T, `crates/room-apps` | authenticated app scope → convergent data models | VERIFIED `71b3479`, `0a2c48f`, `ae6d37b`; standalone sprite `f408289`, benchmark `e668055` | shared-state catch-up and explicit sprite handoff |
| H room lifecycle | `d3d4ffc`, `src/ui/rooms.rs`, `rooms/{identity,view}.rs`, `src/ui/shell.rs` | separate composer → hidden chat, disconnected draft, storage cancellation | INTEGRATED `14cb2de`, `d3d4ffc`, `3c33643` (workers `dac1818`, `e17c4dd`, `1de8d6a`) | verify hidden-room control, caption and late vault result |
| I quality | T, `scripts`, `docs/independence-baseline.md` | disposable profiles → measurements, checks and manual procedure | INTEGRATED `4185480`, `38c826c`, `854d9cd` | repeat GUI checks without disturbing open profiles |
| J review | read only, `8988d40` then `d3d4ffc` | combined client → lifecycle and permission review | crossed consent, queue capacity, conflicting additions, hidden status, stalled vault, keyboard and Leave issues recorded | recheck combined changes |
| S Studio | T, `crates/studio` | bundled example → reviewed local remix and safe publication | VERIFIED CLI `f8666fa`, `a71047f` | connect editor to Script Studio with separate package and grant review |
| W templates | T, `crates/workspaces` | bounded schema → reviewed export and fresh import | VERIFIED CLI `d890ddc`, `903ff3c`; desktop starting tab `d3d4ffc` | test two clean devices and preserve personal settings |
| C1 journal | `cf17b39`, `team-journal`, `crates/{delivery,private-store}` | authenticated store → strict reopen, binding inspection, atomic initial draft | VERIFIED `fe76dda` (worker `c8239ae`), 26 library tests | preserve crash recovery and no replacement |
| C1 binding | `cf17b39`, `team-delivery`, `crates/native/{src/lib.rs,tests/rooms.rs}` | authenticated hello → full session digest and exact device pins | VERIFIED `71a04d6` (worker `558ef1e`), 8 native tests | design a separate stable identifier for resumption |
| C1 integration | `cf17b39`, coordinator, root manifests, `src/peers/identity*`, `src/ui/rooms*`, docs | both workers → explicit draft save and offline recovery | INTEGRATED `14db18f`, simulated vault and service restart | real vault on disposable profiles; interrupted key deletion |
| B fixture | `cf17b39` then `14db18f`, coordinator, `target/team-pair` only | isolated debug build → two desktop processes exchanging text and board edits | VERIFIED loopback `aaae854`, draft review `e62cb9e` | private test pipe replaces clipboard; keep fixture out of builds |
| C2 transcript | `297b6ff`, `team-transcript`, `crates/delivery/src/{lib,transcript}.rs`, transcript tests | authenticated store → immutable, strictly bounded chat copy | VERIFIED `257312d` (worker `8a755be`), queued label `439b1c7` | preserve historical labels and exact device roles |
| C2 replay | `297b6ff`, `team-catchup`, `crates/delivery/{tests/catch_up.rs,README.md}` | existing delivery API → two independent durable queues | INTEGRATED `5111e46` (worker `32ee5fe`) | simulated handoff only; no native replay |
| C2 desktop | `297b6ff`, coordinator, `src/peers/identity*`, `src/ui/rooms*`, docs | transcript → separate key, explicit save, offline review and deletion | INTEGRATED `439b1c7`, simulated vault | real vault, crash boundaries and physical LAN |
| C2 review | `297b6ff`, read only | native service and UI → interruption and receipt semantics | COMPLETE | distinguish partial writes and absent receipts; disclose 128-line eviction |
| C2 endings | `297b6ff`, `team-end-reasons`, `crates/native/{src/lib.rs,tests/rooms.rs}` | authenticated Leave vs interruption → typed termination | VERIFIED `71199d7` (worker `92cb341`), 12 native tests | measure silent timeout and partial writes |
| C2 fixture | `20f09c4`, coordinator, `target/team-pair` only | desktop and debug-only interruption → two pages, separate deletion and one missing receipt | VERIFIED loopback `a728240` | keep stdout, test vault and fault injection isolated |
| C3 reconnect | `8541c9b`, `team-repair`, `crates/native/src` | authenticated interruption → both devices review a fresh invitation for the same chat | VERIFIED `32f8005` (worker `12644ae`) | exact pins, bounded wait, cancellation, empty app grants |
| C3 regression | `8541c9b`, `team-pair-qa`, `crates/native/tests/retry.rs` | reconnect API → negative cases on loopback | VERIFIED `9b7bfe1` (worker `7c3331c`) | six public API tests, plus coordinator role swap and consent in `46735fb` |
| C3 delivery | `8541c9b`, `team-tls-replay`, `crates/delivery` dev dependencies, tests and README | direct TLS + encrypted queues → lost receipt across restart | VERIFIED `b5e1a89` (worker `acd75d4`), 25 tests | distinct stores, fresh invitation and no duplicate |
| C3 queue | `b5e1a89`, `team-queue`, `crates/delivery` API, tests and README | reviewed front item → committed intent before write | VERIFIED `e7e2fe0` (worker `9d6ea15`), 29 tests | reject stale revisions and mismatched attempts |
| C3 desktop | `8541c9b`, coordinator, `src/ui/rooms*`, native retry budget, tests, documentation and `target/team-pair` | reconnect API → explicit host and guest flows, previous chat read-only | VERIFIED `46735fb`, `4f07ba6`, fixture `6e32817` | preserve drafts on cancellation; never resend or regrant |
| C4 storage | `f2133b9`, `team-outbox-vault`, `src/peers/identity*` | encrypted checkpoint → one leased outbox per saved profile | VERIFIED `a351805` (worker `b1cc924`), four simulated-vault tests | fail closed on key, binding or revision changes |
| C4 exchange | `f2133b9`, `team-text-link`, `crates/native` source and standalone manifests | pinned TLS + protected queue → one reviewed text per direction | VERIFIED `755bdb2` (worker `979dd6a`), five exchange tests | commit before write and receipt, cancellation, no replay of other frames |
| C4 restart | `f2133b9`, `team-restart-qa`, `crates/native/tests/exchange.rs` | exchange API → two restored devices and encrypted stores | VERIFIED `601736d` (worker `da323ce`), six integration tests | test receipt loss, receive-only and mismatched bindings |
| C4 desktop | `f2133b9`, coordinator, `src/ui/rooms*`, IRC guards, root lock, docs and isolated `target/team-pair` | saved devices and live verified session → explicit creation, offline queue and reviewed exchange | VERIFIED on loopback `0fc30f8`, `77db4b1`, fixture `392bfdf` | no automatic traffic, display pending and received text separately |
| C4 review | `0fc30f8` code, two read-only reviewers, Rooms UI and docs | verify cancellation, retention, keyboard review and current product claims | COMPLETE | retain uncertain writes, serialize cancelled vault work, clarify restart scope |
| C5 messaging | `e011e1f`, `team-c5-messages`, `src/ui/rooms*` | hidden unread state, message states, offline review | INTEGRATED `4895799` | C6 read-only windows `4b474a5`, Friends `f4a678e`; explore session-only trust |
| C5 groups | `e011e1f`, `team-c5-mls`, `experiments/mls/` | headless removal and protected clean restart | INTEGRATED `55fb9f3`, `7857503` | C6 competing membership decisions `5aed42b`; trusted sequencer |
| C5 SDK | `e011e1f`, `team-c5-sdk`, `sdk/` | shared app interface, poll starter and simulation | INTEGRATED `e8082f4` | C6 board and list adapters |
| C5 layouts | `e011e1f`, `team-c5-layout`, `crates/workspaces/` | local launcher, sealed layouts, Creative Studio and Friends | INTEGRATED `99fdec6` | C6 review sprite transfers; vault and window placement still host responsibilities |
| C5 asynchronous delivery | `e011e1f`, `team-c5-mail`, `experiments/mailbox/` | bounded ciphertext queue, non-overlapping uptime | INTEGRATED `37856fd` | C6 test queue restart `c476f89`; recover lost ACKs next |
| C5 platform | `e011e1f`, `team-c5-vault`, outbox tests and operator guide | simulated failure tests, opt-in [vault probe](outbox-verification.md) | INTEGRATED `83ad639` | C6 physical LAN evidence collection; require actual devices |
| C5 Studio | `e011e1f`, `team-c5-studio`, `crates/studio/` | offline inspection, editing and remix | INTEGRATED `82f33c2` | C6 terminal builder with undo `b555a9b`; no code execution |
| C5 integration | `e011e1f`, coordinator, shared UI outside Rooms, CI, acceptance harness, docs and PR #5 | manual onboarding and three-member journey | INTEGRATED `58c95a4`, `ff2e4de`, `4bf1ae4` | review grant continuity and verify combined builds; HOLD distribution |
| C5 desktop evidence | `83ad639`, isolated `team-pair` | paired debug clients and simulated vault | VERIFIED `59214af` | repeat after keyboard and consent changes; keep instrumentation isolated |

Checkpoint order: **A** two encrypted headless clients, **B** two LAN
desktops, **C** protected restart and catch-up, **D** group without
creator, **E** app convergence and revocation, **F** remote and asynchronous
delivery, **G** cross-platform candidate. Hold distribution until verified.
See [roadmap](../PLAN.md) and [existing platform procedure](../PORTING.md).

## Evidence and handoff · 2027-01-01

### C5 and C6 integration

- `d5798c4`: 191 standard standalone tests passed. The public SDK poll
  runs over the three-member fixture with delayed delivery and revocation.
  `67d1fa8` binds a deferred snapshot to the recipient's exact grant.
  The subsequent combined run passed 207 Windows desktop tests (vault
  excluded) and 16 group tests. Each fixture participant now saves its own
  sealed launcher, checks every restored pixel against authenticated history
  and repeats local app review. A different current chat partner forces a
  fresh outbox comparison. The preview identifies both devices and the ID.
- Paired fixture `59214af` on top of `83ad639`: four Windows loopback
  scenarios passed after moving to private desktops, with 91 nonblank
  screenshots. The first restart had brought a window forward and the
  guard stopped that attempt. The successful runs used a simulated vault
  and an empty-outbox preview. A subsequent test-only import was unbuilt.

- `3d90af1`: 202 Windows desktop tests passed; the disposable OS-vault
  probe was excluded. Across eleven standalone manifests 187 standard
  tests passed, plus the two native wall-clock tests. Child-process
  repetitions are excluded. Strict Clippy, formatting and frozen notices
  passed. Eight synthetic [LAN evidence](physical-lan.md) tests passed at
  `cf34018`; they provide no physical measurements.
- The group fixture now checks the original ordered roster, independent
  actor mapping, room, instance, minimum grant generation and exact
  concurrent pixel winner. Historical replay uses only authenticated
  checkpoint contents. A delayed pre-revocation edit fails after restart
  and reapproval. The host must still supply current approvals.
- `dd47880` adds SDK board and list adapters plus a silent sequencer.
  `3d90af1` keeps comparison tests in `crates/native` so the standalone
  SDK works after extraction. `aaab19f` stages its tests on Unix and
  checks native manifests. `f2ce4d1` demonstrates two independent
  approvals for a single sprite transfer. These are developer examples.
- `c52f1dd` adds an explicit in-memory comparison preference scoped to
  one outbox ID and both pins. Reopening is manual and network exchanges
  still require confirmation. `7a7d664` adds isolated recipient restart
  after inbox commit; loss before that commit remains possible.

- Windows at `83ad639`: 198 desktop tests passed, including the plugin
  worker, with the native vault probe explicitly excluded. The earlier C4
  ZIP is preserved as `target/iarsee-e011e1f.zip`.
- `4bf1ae4`: 12 OpenMLS tests passed, including the [workspace journey](../experiments/mls/README.md#three-person-workspace-journey).
  Alice, Bob and Charlie exchanged five chat messages and converged on
  Pixel Board after alternating clean suspensions. The test consumes each
  suspended client and restores its encrypted checkpoint. It projects the
  resulting board into a local launcher and verifies a fresh, blank import.
  Identity checks, authorizations and missed-message order are supplied by
  the harness. The process retains the key and a single-use freshness check.
  This cannot establish process-loss recovery or concurrent chat ordering.
- Production desktop rooms remain two-device. Neither experiment is linked
  to the desktop. The [mailbox](../experiments/mailbox/README.md) is local
  and uses synthetic identities; no relay has been deployed. Preserve the
  separate release gates for blocked-internet LAN, real vaults, mobile and
  platform testing, rollback protection, security review and signing.

### Earlier checkpoints

**HOLD.** A passed on Windows loopback. B requires two physical desktops
with external connectivity independently blocked. C supports manual device
restore, manual reconnect while both clients remain open, one explicit
local draft, a separate chat copy and a manually provisioned
[protected text outbox](../GUIDE.md#queue-text-for-delivery-after-restart).
Only explicitly queued text participates in restart delivery. Live chat,
unqueued text and app grants still end at exit. A restored valid old database
cannot be detected reliably; keep live ratchet state out of this store.
D uses in-memory providers and a trusted test sequencer. E covers two
live clients and separate synthetic three-way convergence. F has no
native relay or mailbox. G needs Windows GUI retesting and native Linux
and macOS results. No signed Independence installer or public release.

- `d3d4ffc5dc99d7e1487f8e2def5440d448d3abce`: Windows locked tests
  including the worker (170 passed), strict Clippy, frozen notices,
  preview build and portable verification passed. The verifier exercised
  eight Wasm workers and signed install, tamper rejection and update.
  The initial fresh-profile GUI smoke stopped at the caption drag check
  (`HTCLIENT` where `HTCAPTION` was expected). See [measurements](independence-baseline.md).
- `ae6d37b`: `python -B scripts/check_independence.py --offline --target-dir crates/native/target`
  passed formatting, strict Clippy and 72 tests across nine standalone
  manifests (including the child-process entry). One synthetic
  two-process exchange measured 129.0 ms setup and 4.56 ms to client ACK;
  simultaneous board edits converged in 16.03 ms. These exclude human setup.
  Tests cover crossed approvals, cancellation with a full edit queue,
  clean regrant, concurrent checklist adds and Leave at both limits.
- `fa8963e`: 175 desktop tests passed with ignored tests included.
  Caption checks (drag, minimize, maximize, close) passed on Windows.
  The verified 139-file ZIP was 29,529,737 bytes, SHA-256
  `8efee71db607fa293680c1e34e6b8c2f0cdb6c5722c0ae91fa1aca26dae4a01c`.
  Screenshots showed the Join review action below the fold. `088124b`
  moved setup review to the footer. An earlier instrumented two-window
  fixture stopped during keyboard navigation before pairing.
- `b3456b9dd613ee8741f19376dee2337de28557ed`: fixed shared dialog
  scrolling and added `python -B smoke.py --portable target/iarsee-windows-dev.zip --check-scroll`.
  The packaged Windows test passed at 840 × 560 logical pixels (125%),
  including wheel and Page Up/Down, with the Settings bottom actions
  visible and the header and footer fixed. Checked Plugins scrolling
  separately from the shorter panels. All 175 desktop tests, formatting,
  strict Clippy and portable verification passed. Development ZIP:
  139 files, 29,536,659 bytes, SHA-256
  `b86be2fd1505cc6d76402f7e397d547ccd122e19663c795fb027060550308785`.
- `14db18fe4f00709923a5fee6cbc2642691ffb166`: 180 locked desktop tests
  including ignored workers, 80 standalone tests in nine manifests, strict
  Clippy and formatting passed on Windows. A loopback test saved an unsent
  draft, dropped both services, rejected a fresh temporary device and
  recovered the text after manual device restoration using a fake vault.
  The UI discards late results after cancellation or device changes.
  A draft occupies the only slot until confirmed deletion; interrupted
  deletion can leave a file without a key. Never reset that file silently.
- `e62cb9e` (local `independence/paired-desktops` only): two Windows
  processes on `127.0.0.1` completed keyboard pairing, both chat directions,
  both board approvals and one edit per device. Both boards showed both
  edits. The host saved a draft, left, restored the device, reviewed both
  pins, displayed the original unsent text and confirmed deletion.
  This debug fixture substitutes child pipes for clipboard exchange and
  a process-local map for the OS vault. The GUI run stays in one process
  lifetime per participant. It exercises the review controls synthetically;
  humans must still compare fingerprints on separate physical devices.
- `2d3535b8ea2a43b000e559abdf5a85c0dcd90123`: unsigned development archive
  preserved as `target/iarsee-2d3535b.zip`, 139 files, 29,551,980 bytes, SHA-256
  `d8ced7edec0fdb85d7d6ad921e2bad4e0a8d75800500c956cf6c7c0396f214f1`.
  Frozen notices, eight Wasm protocols, Maple install, tamper rejection,
  update, caption hit tests and the 840 × 560 Settings/Plugins scroll
  regression passed. Extracted at `target/Independence-D8CED7ED/iarsee-windows-dev/iarsee.exe`,
  SHA-256 `1a4dea5f3a1e21dc22056f805d2968eaafc372bd2548285dd6192b2d6747d87f`.
- `439b1c7de6049299f3621266105dac25f7d7d6f4`: 182 Windows desktop tests,
  94 standalone tests across nine manifests, strict Clippy and formatting
  passed. Native loopback distinguishes peer Leave, dropped connection after
  submission, protocol error, setup failure and event queue exhaustion.
  The simulated vault test saves peer text and a separate unsent draft,
  drops both services and reads both offline after manual identity restore.
  A separate test reopens both clients' encrypted queues after lost receipts,
  including all 64 at capacity. It uses synthetic bindings and local calls.
  The desktop still has no persistent delivery queue or network catch-up.
- `20f09c4` fixed duplicate GPUI accessibility IDs in selectable chat rows
  detected by the paired debug build. `a728240` on `independence/paired-desktops`
  passed both Windows loopback runs. The first exchanged ten messages,
  verified two board edits, restored the saved device within the host process,
  deleted the draft, paged through the intact chat in both directions and
  confirmed chat deletion. In the second, the guest received a final line
  and the fixture closed the connection before its receipt. The host showed
  only that line as unconfirmed. Both used synthetic text, private pipes and
  a simulated vault. See [real-device checks](../DEVELOPMENT.md#lan-room-recovery-checks).
- `45f73c9683efe5890081952f45b6384991287362` (desktop `20f09c4`):
  182 desktop tests passed again after the accessibility fix. Unsigned
  `target/iarsee-45f73c9.zip`, 139 files, 29,574,080 bytes, SHA-256
  `55309a7985cee91900ffc3105e5fda040c8d29c0e6ce345b51ea35fe25330b39`.
  Extracted `target/Independence-55309A79/iarsee-windows-dev/iarsee.exe`,
  SHA-256 `53695afc9ef4f0ee34c0fa4b70b8b2d5a348d3cabea1cb07c4f6e4df8b023a12`.
  Archive contents, eight Wasm workers, signed plugin installation, rejected
  changes, update, caption hit tests and 840 × 560 dialog scrolling passed.
- Rebuild after code changes. Each end of a test connection must use
  the same revision: the consent payload changed in `ae6d37b`. Never mix
  results from the earlier portable preview with a corrected build.

- `4f07ba60a82a72884d268b01d8469e02f762cb6e`: Windows offline locked
  formatting, strict Clippy, 183 desktop tests and 109 standalone tests
  across nine manifests passed. The reconnect handshake checks the full
  prior session digest inside fresh pinned TLS. Each device allows five
  explicit starts in ten minutes, including cancelled starts. No listener
  or dial starts during review. The devices can swap roles. Reconnecting
  replaces any older read-only chat and starts with an empty composer and
  no grants. Explicit Leave, a protocol error on a live chat or a local
  traffic limit ends eligibility.
- Paired debug fixture `6e32817b3b2e18adab752d38fcdc44cebf94c802`
  passed both Windows loopback runs against desktop `4f07ba6`. The guest
  received a synthetic message and closed before its receipt. After
  cancelling setup once, the host and guest exchanged a fresh invitation
  and new messages in both directions. The previous chat still showed
  just one missing receipt on the host and the unsent draft on the guest.
  The other run repeated board consent, drawing, draft recovery and
  independent two-page chat recovery. Only this isolated worktree uses
  a simulated vault, private test pipes and the synthetic interruption.
- The [TLS catch-up test](../crates/delivery/tests/tls_catch_up.rs) simulates
  review of a stable conversation identifier and keeps both keys and device
  exports in memory while reopening both encrypted stores. The recipient
  commits before the lost receipt, then detects the retried message without
  another write. The sender checks the reviewed revision, sequence and
  attempt against one authenticated snapshot. A first submission checks
  the revision again on commit. Preparation does not reserve a message or
  make a network write atomic. This test predates desktop outbox support.
- `14f5ecbed401284dc2c45a6f6eb880d38fc02d6b` adds two opt-in wall-clock
  tests. All 24 native tests passed with `--include-ignored`, bringing
  distinct standalone coverage to 111. On Windows loopback a missing
  receipt despite continuing peer heartbeats triggered interruption in
  20.018 s, and an incomplete frame in 25.030 s. Both kept the original
  pair eligible. One two-process run measured 153.42 ms setup, 10.20 ms
  acknowledgement and 15.33 ms concurrent pixel convergence. These
  measurements exclude human pairing and physical network conditions.
- Windows development ZIP at `14f5ecb` (desktop code `4f07ba6`):
  `target/iarsee-14f5ecb.zip`, 139 files, 29,613,625 bytes, SHA-256
  `8a2731e8da83da74e7c1737e605e135c0c66cad37063f2559e5d0f6249e0e36b`.
  Extracted `target/Independence-8A2731E8/iarsee-windows-dev/iarsee.exe`,
  SHA-256 `c61ec3f2c4b6260f4536ac871cd6e5783d052187a66a0164db6caed8f8baf5de`.
  Archive and eight workers passed verification, including plugin signing,
  tamper rejection and update. Caption hit tests and 840 × 560 dialog
  scrolling passed. The desktop binary is unsigned. Use matching builds.
- `77db4b1622847d553c38e2cb8f7b73b340403a74`: 190 desktop tests, 120
  standard standalone tests across nine manifests and two additional
  wall-clock native tests passed on Windows. Formatting, locked offline
  Clippy with warnings denied, and frozen dependency notices passed.
  The [exchange tests](../crates/native/tests/exchange.rs) restore two
  services and encrypted databases. They cover receive-only, swapped
  roles, explicit retry, duplicate and conflicting replay, wrong pins or
  outbox ID, ordinary room isolation and cancellation while listening.
  The desktop retains an uncertain local write with its original sequence,
  attempt ID and exact text for manual retry. Closing discards the view;
  a blocking write can still finish. A separate empty lock file survives
  normal deletion. A missing key or inconsistent database blocks reuse.
- `392bfdf56dff92f9e259a90e6e692eee099973c3` on the isolated fixture
  branch passed all four Windows loopback scenarios below against `77db4b1`.
  The outbox runs exited and relaunched both clients using disposable
  profiles. A synthetic save-result loss left the original text available;
  retry produced one pending item. After restart, the receive-only guest
  committed one incoming item, withheld its own reply and dropped the
  receipt. The host showed delivery unconfirmed. A fresh exchange reported
  the duplicate and delivered the reply. Both clients read exactly one
  incoming message and confirmed local deletion. See `host-box-retry-save.png`,
  `host-box-interrupted.png` and `guest-box-received.png` in `target/team-pair`.
  The other two runs verified fresh reconnect, draft and receipt isolation,
  Pixel Board consent and drawing, plus independent offline copy recovery.
- C4 unsigned Windows development ZIP at `148350815645426c3ba82cb72db672fae9475537`
  (desktop code `77db4b1`): `target/iarsee-windows-dev.zip`, 139 files,
  29,778,673 bytes, SHA-256
  `e8443bb0547742a23bd260430b543bce3a752054d438f1e83d4d7120d1eea91d`.
  Extracted `target/Independence-E8443BB0/iarsee-windows-dev/iarsee.exe`,
  SHA-256 `b991fe6d2bb814a4d38e26cae37c92f936833f97b9b7b655db7c683fc5a7c708`.
  Verified archive contents, eight Wasm workers, signed plugin install,
  wrong key and tamper rejection, update, Windows caption hit targets and
  scrolling at 840 × 560 logical pixels. The extracted preview responded
  in its own window. The two earlier previews remained open.

One [local-lab trial](independence-baseline.md) with a fresh profile
measured 0.921 s to a visible responsive window. External connectivity
was not independently blocked or measured. These values describe one
launch and Windows message dispatch; they cannot establish typical
startup or input-to-paint latency.

```json
{
  "mode": "local-lab",
  "archive_bytes": 29778673,
  "unpacked_bytes": 74198537,
  "sha256": "e8443bb0547742a23bd260430b543bce3a752054d438f1e83d4d7120d1eea91d",
  "pid": 112228,
  "visible_responsive_seconds": 0.9212165998760611,
  "first_wm_null_ms": 14.213199960067868,
  "idle_sample_seconds": 10.000546999974176,
  "idle_cpu_percent_one_core": 0.9374487215573517,
  "working_set_bytes": 127303680,
  "private_bytes": 100347904,
  "wm_null_ms": [
    0.08679996244609356, 0.028299866244196892, 0.02150004729628563,
    0.021399930119514465, 0.012999866157770157, 0.011299969628453255,
    0.01109996810555458, 0.011299969628453255, 0.011299969628453255,
    0.01109996810555458
  ]
}
```

### Reproducing paired desktop checks

Use only the local `independence/paired-desktops` worktree in
`target/team-pair`, with the **debug** build. This branch deliberately
substitutes private child-process pipes for clipboard operations and an
in-memory test vault for OS credentials. Use synthetic profiles and text
only. Never package the fixture. From that worktree, build with
`cargo build --locked --offline -j 1` and run `python -B pair_smoke.py`
once for each set of environment variables:

| Scenario | `PAIR_OUTBOX` | `PAIR_LOST_ACK` | `PAIR_INTERRUPT` |
| --- | --- | --- | --- |
| Live chat, drawing and offline copies | 0 | 0 | 0 |
| Interrupted live chat and fresh reconnect | 0 | 0 | 1 |
| Queue, restart both clients and exchange | 1 | 0 | 0 |
| Lose local save result, then drop peer receipt after commit | 1 | 1 | 0 |

The parent keeps synthetic vault entries in memory across child exits.
The encrypted outboxes and lock markers persist in the disposable
profiles across restarts. The fixture addresses its own Windows processes and binds
`127.0.0.1`. It cannot establish physical LAN reachability, human review,
OS prompt handling, machine restart recovery or backup rollback detection.

## Follow-up decisions

- The [GPUI root](https://docs.rs/crate/gpui-base/1.2.0/source/src/root.rs)
  binds Tab before raw key handling. Use Rooms-scoped actions and query
  the current editor's focus handle after sending replaces the editor.
  Check reverse traversal, screen-reader behavior and mixed DPI separately.
- Use [existing-only SQLite opens](https://docs.rs/rusqlite/0.37.0/rusqlite/struct.OpenFlags.html)
  on published state. Keep UI cancellation separate from writes already
  running in [blocking tasks](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html).
- C4 assigns an independent random ID during live pairing. The setup code
  includes the live session digest and both device fingerprints. The users
  must compare the ID and fingerprints before creating their local stores.
  Exchange uses its own version marker, sequences and receipts within a
  fresh pinned TLS connection. Never replay the room event stream: it also
  carries app permissions and Leave. A fresh session requires new grants.
- Next: run the [operator walkthrough](../DEVELOPMENT.md) on two physical
  machines using disposable OS accounts. Check real vault cancellation,
  interrupted deletion, conflicting processes, interrupted receipt and
  restore after power loss. Keep distribution on hold pending those results.
