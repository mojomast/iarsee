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

### C11–C16 · `473f768` · distribution HOLD

See the [release dashboard and resume notes](independence-dashboard.md)
and [shared contracts](independence-contracts.md). Continue draft #5 on
`integration/independence` above `feature/ritz`. The prior pushed `a28df84`
had 622 local Rust tests. Its Windows candidate's disposable V3 credential
step passed. Its macOS desktop runner failed to acquire capacity and was
retried. These results apply to that revision only.

**Windows 11 local:** 309 desktop tests excluding the real credential
probe, 375 top-level standalone tests and two wall-clock interruption cases
passed (**686 distinct Rust tests**). The independent guest
prints a second copy of the Studio test result; count that test once.
Formatting, strict Clippy, 45 Python checks and generation of three frozen
notices passed. Two additional Python checks require Unix file modes or
symlink support. No user credential probe or physical LAN exercise.

The `473f768` Windows executable (SHA-256
`2628eecf0d1d903340d0049b8c8f7479c62882a4ef6374bdb5952bcdf0d94893`)
passed the 36-frame private-desktop creator walkthrough in 30.345 seconds
and the archived SDK passed offline, including the new dashboard. The
initial archive was assembled during documentation edits; verify the
repacked copy with its matching basename and checksum. The Linux portable
core cross-check passed on Windows. It does not exercise Linux desktop UI.

**Separate graphical fixture:** `1e9f2bd` on adapter `4db9486` captured
34 frames across two sequential synthetic Windows profiles at 125%.
Alice exported Science Club and an edited workspace. Bob reviewed two
attributions, opened read-only, independently approved reuse and created
a new project with Alice's revision as parent. Both workspace app decisions
were pending at import. The template re-export matched byte for byte
(`b7fd0d812430154260b0d494420e03877512cf9a6f5644686cf2725c1c0344f6`).
The adapter substitutes file selections. Keep this fixture off the integration
branch; the trial covers neither native dialogs nor network transfer.

The [two-process journey](../crates/native/tests/live_studio.rs) exchanges
custom Creative Studio suggestions and a changed version using pinned TLS.
App edits still fail without approval. A poll then receives two votes,
a counter edit and a changed vote. Both replicas observe Park 0, Lake 2,
counter 3. The guest stops sharing and offers an independently identified
remix. The host reviews it and increments to 5. A new pairing rejects
the old workspace binding and app instance. The fixture shares setup cards,
invitations and synchronization markers through disposable files.
The [service journey](../experiments/mailbox/service_tests.rs) starts a
fresh process per operation and checks persistence, wrong-role denials,
exact duplicate handling, withheld ACK and final removal. Both MLS clients
and operator keys stay in the test process. Neither test exercises the GUI.

On the Core i7-14650HX Windows host, the optimized
[reducer benchmark](../crates/studio/examples/live_bench.rs) converged in
500/500 rounds at 12 controls, 16 lineage entries, 32,768 package bytes
and 50 edits per actor. Mean startup 26.19 µs per session, local edit
138.8 ns, catch-up 13.8 µs per pair and view construction 22.97 µs per
session. This measures local computation. A live offer still has only
2,031 bytes for compact JSON. No network or rendering timing is inferred.

### C7–C10 follow-up · `e2ce104` · distribution HOLD

Three independent desktop reviews of `41673b3` led to `801c941` (Studio
simulation and source lifetime), `748c673` (workspace revocation and
identical item replacement), `7e75ef1` (protected comparison and completion)
and `417591b` (selection checks at asynchronous boundaries). The second
Windows build `dece086` saved the named poll but retained focus on a hidden
input. The guarded walkthrough stopped before clicking on the unexpected
screen. `58fb8e5` returns focus to the panel when the input disappears.

| Worker follow-up | Integrated evidence | Remaining boundary |
| --- | --- | --- |
| G3 `e36c838` → `e2ce104` | [Returning creator](../experiments/mls/README.md#returning-creator-and-missing-chat): reversed replies, authorized fallback after timeout, revocation, wrong author and position, clean restore. | Supplied pins, authorization and retained history. In-memory scheduler acknowledgement precedes the separate clean checkpoint. |
| S2 `49a4730` → `c0797e7` | [Poll creator](../crates/studio/tests/creator.rs): source and appearance edits, two independently reviewed packages, reordered votes, revocation and isolated remix. | In-memory synthetic actors and package bytes. |
| W1 `3e58fa9` → `32f7a5c` | [Creative Studio round trip](../crates/workspaces/tests/creative_flow.rs): private restoration, independent activation, local edits and returned template without contents or grants. | Headless with a synthetic key. The graphical manager saves suggestions separately. |
| M1 `b91e399` → `b52209c` | [Request and reply](../experiments/mailbox/round_trip.rs) on opposite routes reuse ID 1. Each accepted inbox has one entry after lost ACK recovery and both queues drain. | Parent retains sessions and keys. Idle client MLS providers survive until needed. Independent device restart and hosted transport remain open. |
| Q2 `0f9aea2` → `21c24e7`, `020a172` | [V3 disposable probe](outbox-verification.md#optional-native-vault-probe) covers both definition stores and the earlier four credentials. | Compiled locally; execution reserved for a disposable hosted runner. |

**Local verification:** 295 desktop tests with the user vault excluded,
325 standalone tests and two additional native wall-clock cases = **622
distinct Rust tests**. Strict Clippy, formatting, 26 Python tests and three
frozen notices passed. The [privacy and delivery guide](privacy-and-delivery.md)
describes what is retained, sent and exported.

**Windows development ZIP:** `target/iarsee-e2ce104.zip`, 158 files,
30,438,161 bytes, SHA-256
`5c59d60b898b921153bcd7a5254d945f71543e3d1db685d48806d0b1f2674d2f`.
The only changed entry from `dece086` is `iarsee.exe`. Signed package
checks, eight worker checks, 22 packaged SDK tests, examples and the
customized starter passed. One private desktop Lab trial on Windows 11,
Core i7-14650HX (16 cores / 24 threads), reached a responsive window in
0.790 s. Working set 128,024,576 bytes, private bytes 101,785,600,
CPU 1.25% of a logical processor sampled over ten seconds. These are
single-run observations.

**Graphical evidence:** The 36 frames in
`iarsee-qa-4423bc026d7a4bebbd4e7e779056615a` show
[a named poll snapshot](screenshots/independence-studio-votes.png) retaining
the active synthetic tally (Art 0, Science 2) and counter 1. The
[second Creative Studio copy](screenshots/independence-workspace-copy.png)
kept the Terminal suggestion and board-first order with a fresh revision
and pending approval. All three Escape returns matched the initial
composer pixel for pixel. The sprite canvas and preview were restored after
undo-clear. The scripted 30.989 s includes deliberate capture delays.
No clipboard, file picker, live participant or real vault interaction.
The [calibrated walkthrough](../scripts/creator_journey.py) in `e364685`
passed again in 29.914 s (36 frames, `iarsee-qa-01d8d273c3f54b458d0b2d63ae4a7875`).
The preview launched from its own `Independence-5C59D60B` directory as
PID 115520 without changing the foreground window. Five earlier previews
remained responsive. Changes after `e2ce104` cover documentation, captures
and the Windows test harness.

Next: graphical receipt and remix across fresh profiles, physical input
and monitor tests, independent persistent group and mailbox ownership.

### C7–C10 desktop integration · `41673b3` · distribution HOLD

The four initiatives share the `integration/independence` branch and
[draft PR #5](https://github.com/mojomast/iarsee/pull/5). `416ae8a` was the
162-commit review baseline. Its [desktop checks](https://github.com/mojomast/iarsee/actions/runs/53233505851)
passed after retrying one macOS job that never acquired a runner.
All three [candidate jobs](https://github.com/mojomast/iarsee/actions/runs/53233505884)
also passed, including the disposable Windows four-credential probe and
the customized starter in the Windows ZIP, Debian package and macOS bundle.
These results predate the new creator stores and desktop integration.

| Area and assignments | Integrated | Acceptance still open |
| --- | --- | --- |
| C7 G1 membership, G2 durable transitions, G3 catch-up, G4 recovery | `319e967`, `a4aa988`, `a654006`, `e36e375`, `bac7daa`. Authenticated OpenMLS application traffic during creator absence, reviewed removal, rejected branch, bounded synchronization and explicit recovery decisions. | Experimental. The policy authority, ordered history, pins and freshness come from the caller. The child publication proof retains a parent witness. No desktop group, autonomous restart or physical-device convergence. |
| C8 S1 shell, S2 simulator, S3 review, S4 source editor | `80062f3`, `d228db1`, `ee694e0`, `03dd5ac`, `1782f61`, `9c2315d`. [App Studio](app-studio.md) opens local projects and reviews a remix, edits declarative JSON and tests synthetic actors. | Live participants cannot use these projects together. Source review establishes no publisher trust. Full keyboard and recipient journeys need further work. |
| C9 W1 portable model, W2 companions, W3 workspace UI, W4 sprites | `90b4e6f`, `b9682be`, `03e08b2`, `ca32cf4`, `bf3debc`, `582a39b`. [Local copies](workspace-manager.md), separate approval of Checklist and Pixel Board, sprite editing, display-relative window hints. | Customized recipes stay in the manager. LAN setup accepts unchanged presets only. App contents and grants are excluded. Real monitor and file-picker tests remain open. |
| C10 M1 inbox, M2 retries, M3 operations, M4 delivery UI | `09a8db0`, `c8d3bcc`, `69c2bdf`, `5cbcd4d`. [Inbox v3](../experiments/mailbox/README.md) recovers a staged record without consuming MLS again. [Offline operations](../experiments/mailbox/local-operations.md) exercise a disposable queue. | Early Opening still requires a new session. No deployed listener or desktop relay, independent durable freshness or automatic sending. The opt-in scheduling engine is headless. Production protected delivery requires simultaneous reachability. |
| Q1 portability, Q2 storage, Q3 navigation, Q4 desktop QA | `1a5f837`, `dadad44`, `b054876`, `11e9fc7`, `3b61308`, `6ef927a`. Coordinator `41673b3` wires the tools, explicit portable files and serialized device-owned definition stores. | Real credentials for the two new slots, restart with vault lock/unlock, power failure, native Linux/macOS UI, mixed DPI and disconnected-internet physical LAN require dedicated validation. |

**Local evidence.** 284 Windows desktop tests excluding the user's vault,
320 standard standalone tests and two additional wall-clock tests passed:
**606 distinct Rust tests**. The desktop test build initially linked a stale
workspace library. Rebuilding the five local dependencies in the dev profile
resolved it. Formatting, strict Clippy, 26 Python checks and an offline
Linux-target compile of room core, room apps and SDK passed. The portable
check also enforces a reviewed normal dependency list. No mobile code ran.

Unsigned `target/iarsee-41673b3.zip`, 154 files, 30,310,299 bytes, SHA-256
`4031890aacd38abeba67c306b5763c60866c473e2f61a66a52a4298fa2e43d83`.
The Windows package passed eight Wasm worker checks, signed install/update,
wrong-key and unsigned-change rejection, 22 SDK tests, both examples and the
customized starter. These repeats are excluded from the distinct counts.

`scripts/windows_preview.py --creator` ran on a private Windows desktop
with a disposable Lab profile. All 17 captures in `iarsee-qa-7e99b56feb6e40e69899c2e1af538444`
were nonblank. Reviewed [Studio](screenshots/independence-app-studio.png),
[manager](screenshots/independence-workspaces.png) and
[sprite](screenshots/independence-sprite.png) captures are crops from that run.
All three Escape returns matched the starting composer pixel for pixel.
Keyboard paint, undo, redo, clear confirmation, cancellation, clear and
undo-clear changed the expected regions. The restored canvas matched the
painted canvas. This run never invoked the system clipboard, vault or file picker.
One separate Lab trial reached a responsive window in 0.789 s, with
127,729,664 working-set bytes, 101,806,080 private bytes and 2.031% of one
logical CPU over ten seconds. Networking was neither blocked nor measured.

### C5 and C6 integration

#### Process interruption · `cbb3daa` · distribution HOLD

- On `66df97a`, all six [desktop](https://github.com/mojomast/iarsee/actions/runs/53230170045)
  and [candidate](https://github.com/mojomast/iarsee/actions/runs/53230169921)
  jobs passed. The Windows job exercised four disposable Credential Manager
  entries and required the V2 cleanup marker. The Windows ZIP, extracted
  Debian package and macOS bundle each passed their offline SDK checks.
  The newer digest check and customized starter still require hosted validation.
- `b099747` covers two [process interruption boundaries](outbox-verification.md#process-interruption-checks).
  Killing a writer with an open journal left all 64 replay entries intact.
  In another child, both sides used the native transfer over duplex streams.
  Exit 73 occurred after inbound commit and before the ACK's first byte.
  Both leases were reacquired. A reviewed retry acknowledged only the
  original item; its receiver's revision and contents were unchanged.
  The second item stayed queued. No physical network or power loss was involved.
- `cbb3daa` integrates the group worker's separate failed-publication test.
  Bob's child wrote a reply to its private pipe and exited before suspending.
  The fixture withheld the result and Alice and Charlie converged without
  that reply. Bob remained on the roster without recoverable current state.
- Local rerun: **504 distinct Rust tests** (251 desktop with the real vault
  excluded, 251 standard standalone and two additional native timeouts).
  Standalone formatting and strict Clippy passed. Twenty Python checks
  passed. Changes after `e580fdf` affect tests, tooling and documentation.
  The unsigned preview below remains the verified desktop binary.

#### Reviewed delivery and portable setup · `e580fdf` · distribution HOLD

- **Coordinator, messaging:** `4ff6cd2`, `6c178db` check the reviewed
  revision and content digest before an uncertain local retry, deletion and
  protected exchange. The native exchange repeats the content check on
  the snapshot used to commit submission intent. Two synthetic histories
  with identical counters and attempts but different text or later items
  cannot substitute for the original review. The lease remains exclusive.
  This cannot detect rollback before a review. `e671b96` and `5b2fcbc`
  preserve known incoming saves, duplicates and matching peer ACKs when
  waiting stops. A completed result takes priority. Cancellation while a
  receipt write was pending left its local outcome uncertain; reopening
  tested both success and denied persistence. A blocked worker could not
  restore a forgotten in-memory copy. The latter regression exercises
  the job, device check and discard helper outside the desktop focus loop.
- **Coordinator, setup:** `3ce734c` offers [four bundled starting views](../GUIDE.md#share-a-starting-view)
  in fresh Create and Join. The user can review one suggestion and apply
  it to this setup. No app approval, code, credentials, personal positions
  or messages travel with it. `60bcc1a` and `e580fdf` document setup,
  recovery and developer prerequisites.
- **Paired Windows worker:** `f000e4c` exercised both setup roles, malformed,
  oversized and permission-bearing input, Keep, Use, Escape, pairing,
  independent app approvals and pairing again. Coordinator checked the 85
  events and 34 nonblank captures in `pair-template-w05e_rzy`. Both initial
  consent panels matched the fresh pairing pixel for pixel. `a11c289`
  restored the Checklist window after two client restarts. The 57 events
  and 23 captures in `pair-layout-checklist-1qyczmg1` showed fresh grants,
  manual opening, identical blank pixels at `(106, 92, 709, 764)`, a new
  remote item, remote revocation and acknowledged chat in both directions.
  Pixel Board and keyboard placement checks passed again. The worker saw
  a final update error during guest teardown in each walkthrough. These
  fixtures are separate commits on private desktops, with synthetic storage
  and clipboard boundaries and real loopback. Evidence lives under
  `target/team-pair/target`. Physical clipboard transfer, OS reboot and
  changes of display remain open.
- **Workspace and creator workers:** `303169b` and `6698f2c` cover separate
  CLI processes, optional app review, fresh workspace identity and independent
  personal placement. `9197bb1` restores default declines at EOF in the
  local demo; reviewed imports require complete choices. `ff0746c` and
  `94c1293` compare validated offline Studio projects and make invisible
  changes to license claims visible. Claims remain unverified. SDK `8f1e4cd`
  exercises missing history, reapproval and instance replacement. A worker
  customized and ran the starter offline with a fresh lockfile in 9.77 s
  for the cold build and run. The [measurements](independence-baseline.md)
  include five scripted creator journeys (median 64.82 ms) and three paired
  runs (median sends to receipt 84.4 and 80.2 ms). Human review and physical
  network latency were outside those measurements.
- **Group worker:** `21c9894` and `cded84a` extend the [isolated OpenMLS
  journey](../experiments/mls/README.md#native-child-process-regression).
  After Bob catches up and replies, a second child restores his next
  encrypted checkpoint. A replay is rejected; both original peers accept
  both replies. All agree on seven lines. Grants expire and a failed
  restore consumes its witness. Both launching processes remain alive on
  one OS account. The test uses private pipes. Parent loss, durable freshness,
  interruption between MLS operations and persistent delivery, and automatic
  group catch-up still block desktop integration.
- **Combined Windows checks:** 251 desktop tests excluding the real vault,
  248 standalone tests across eleven manifests plus two additional native
  wall-clock tests = **501 distinct Rust tests**. Filtered child reruns are
  excluded. Formatting, strict Clippy, 20 Python tests (including the four
  starter checks added in `c642e2d`) and byte comparisons
  of the three frozen notices passed. Intermediate unsigned archive
  `target/iarsee-60bcc1a.zip` (151 files, 29,934,741 bytes, SHA-256
  `e82882f9e79d5f0e1ff4580a2cc7579f8a74754f61e063efe2e84766700b2f8c`)
  passed portable verification, 22 SDK tests, both collaborative examples
  and a private-desktop walkthrough. It predates the final submission check.
- **Unsigned Windows preview:** `target/iarsee-e580fdf.zip`, 151 files,
  29,934,600 bytes, SHA-256 `9bcc565701e5e8cea80cd1cfc1080302ce9ab80ccbf62a92c7df8470a6ed71af`.
  Extracted `target/Independence-9BCC5657/iarsee-windows-dev/iarsee.exe`
  matches the release-mode binary, SHA-256
  `ab5de814be8717885564c4b581a344ad2bda342633bf72465690b2c7446e29a4`.
  The preview was visible in the background. All four previous previews
  remained responsive. Verified eight Wasm workers, signed install and
  update, wrong-key and unsigned-change rejection, caption controls and
  13 scroll captures under `target/iarsee-qa-0783b2d98217487099ea325c45428170`.
  One private-desktop Lab launch: 0.734 s to a responsive window,
  127,057,920 bytes working set, 100,544,512 private bytes and 1.094% idle
  CPU of one logical core over ten seconds. `c642e2d` checked this ZIP's
  29-file SDK offline. The 22 tests, two examples and a separate customized
  starter passed. The starter generated its own lockfile and rejected a
  stale withdrawal after reapproval. These repeated SDK tests are outside
  the Rust total.

**Next assignments:** the paired worker will check keyboard discard while a
synthetic worker is blocked. The group and delivery reviewers are assessing
abrupt process exits; the layout and creator reviewers are checking focus
and packaged onboarding. Coordinator owns integration, CI, the draft and
the [physical LAN procedure](physical-lan.md). Do not infer physical LAN
readiness or desktop group support from these results.

#### Review checkpoint `7c1dfa5` · distribution HOLD

- `26df915` samples the active write before draining queued submissions.
  A second write cannot leave an earlier line marked Sending while its
  submission event waits for the next poll. A regression covers successive
  sends and message ID reuse after reconnect. The disposable probe now
  requires an exact revision conflict from a stale layout clear. Its
  workflow records only counts and exit status on failure. All 18 synthetic
  exit, summary and cleanup marker combinations passed locally.
- `7c1dfa5` adds a test-only [mailbox process-exit check](../experiments/mailbox/README.md).
  Each recipient exits in the acceptance callback with the stores open.
  Before commit, the parent finds a marker, no body and a requirement to
  pair afresh. After commit, it finds one matching body and a retry decision.
  Both queue heads are intact. The parent holds temporary store keys. This
  does not test power failure, a torn SQLite commit or actual broker login.
- **Windows:** 246 desktop tests (real vault excluded), 234 standard
  standalone tests across eleven manifests and two additional wall-clock
  tests = **482 distinct Rust tests**. The two filtered queue-process runs
  are excluded. The standalone checks ran offline with a fresh target.
  Formatting, strict Clippy, eight LAN evidence tests and eight synthetic
  SDK packaging tests passed. Three frozen notices matched byte for byte.
- **Unsigned preview:** `target/iarsee-26df915.zip`, 151 files, 29,908,777
  bytes, SHA-256 `958f5542164673a6ab6b43c6e304a5c8210859c9d2f75985587d3c13762382e5`.
  Extracted `target/Independence-958F5542/iarsee-windows-dev/iarsee.exe`,
  SHA-256 `793c79c78f8e94819d7c7f09f4f5d6abda5a7b530fcfbc91c18234203fc5b6de`.
  All eight Wasm protocols, signed plugin installation/update, wrong-key
  and tamper rejection passed. The fresh SDK copy passed its 20 offline
  tests and both examples. Caption and scrolling checks captured 13 images
  in `target/iarsee-qa-5eef59953c5c4417b8a0b30a35b09331`. One local Lab
  trial: responsive in 0.868 s, working set 128,364,544 bytes, private
  101,879,808 bytes and 1.094% idle CPU of one logical core over ten seconds.
  The separate preview window was visible in the background and all three
  earlier preview processes responded. The subsequent mailbox test and
  documentation do not change the desktop executable.

**Assignments:** paired fixture owner to check native Close, remote revoke
and the four default journeys. Messaging and layout workers reviewed
write ordering and display fallback. SDK and platform reviewers checked
candidate paths and probe cleanup. Group and mailbox workers exercised
cross-process restoration and interrupted acceptance. Coordinator owns
the combined evidence and CI on draft #5. Next: repeat the protected
store walkthrough on disposable OS logins, the [physical LAN run](physical-lan.md)
and mixed-DPI placement. Keep MLS desktop integration gated on independent
freshness, transactional message recovery, membership and catch-up checks.

#### Personal layouts and companion recovery · distribution HOLD

- **Desktop:** `99d6629`, `17a6745`, `4752511`, `b6e5180`, `60e44ab`,
  `05ee2f7` and `fc0aa22` integrate the workspace, window, identity and
  vault workers' changes. A saved device can review a preset and two
  optional logical window rectangles. Saving, applying, resetting this
  launch and clearing storage are separate actions. Clearing writes an
  empty revision and retains the key. Startup, identity restore and
  reconnect do not apply the layout. App consent and opening remain manual.
  `cfbbfcb` tests separation from portable templates, independent app
  reviews and blank contents in a second in-memory profile.
- **Storage:** the 40-byte layout uses a separate encrypted database and
  OS credential. Initial publication stages the database under the profile
  lock. An explicit first save can replace an empty reservation only with
  an absent key, no published database and no sidecars. A populated staging
  file or an orphaned credential blocks reuse. `d320e12` distinguishes
  interrupted setup and extends the disposable probe to verify all four
  credentials, including the layout after outbox deletion and after clear.
  Local tests exclude the real vault. The earlier three-credential result
  cannot establish the new probe's outcome. `c703476` uses fake credentials
  and the real platform lock. A child can enter before the first save and
  is excluded while the reservation is held. A lost provisioning reply
  after the key was saved preserves both the key and the reservation.
- **Polling:** fixture `233ddf0` showed a 1.16 ms identity result going
  unread for 20 seconds. Escape had closed the last window associated
  with the host entity. `c7593c3` ties polling, directory, link and catalog
  results to the window that started the task. The fixture also bypassed
  GPUI's deferred placement by hiding companions during creation. Using
  normal creation with focus disabled fixed the measurement.
- **Windows loopback:** private-desktop fixture `416ed41` on `c7593c3`
  passed host and guest Escape/reopen, interruption/reconnect, outbox
  restart and lost save result/ACK. The next host/guest poll took 5.414 /
  24.205 ms; host identity restore took 38.882 / 49.364 ms respectively.
  Both windows reopened at native edges `(40, 40, 580, 685)`. Independent
  review confirmed 131 nonblank captures and exact image matches against
  the remote edit on each reopened board. Evidence in `target/team-pair/target/`:
  `pair-000-ghdbwg7v`, `pair-000-j4fogylz`, `pair-001-a1ld7dzt`,
  `pair-100-_i7w8m68`, `pair-110-s4ok_u31`. Simulated vault and private
  test pipes; fixture changes remain outside integration.
- **Layout restart:** `0531fbe` on `fc0aa22` used the same isolation.
  The keyboard run saved Friends at revision 1, cancelled Clear, restarted,
  restored the identity and confirmed Classic. Applying Friends changed
  fresh Create and Join. Clearing kept Friends active, Home Reset selected
  Classic and a second restart read an empty revision 2. After a separate
  paired restart, both operators granted fresh consent and manually opened
  a blank board. Its window returned to `(41, 42, 579, 689)` at 125% DPI.
  The lost-reply regression also passed. Reviewed event logs, placement
  and 60 nonblank captures in `pair-layout-keyboard-v0qeazxq`,
  `pair-layout-placement-4ef52db9` and `pair-110-u99i_x0m`. `d3d12c1`
  subsequently accounts for a partially visible second window when a
  monitor disappears. Both opening orders have unit coverage.
- **Windows preview `31a1c41`:** unsigned `target/iarsee-31a1c41.zip`,
  151 files, 29,899,945 bytes, SHA-256
  `882575b5c1fd3c70e119c9f6dd27d9d8a30620bb7beebb13bdb21ecd1fe4ec50`.
  `target/Independence-882575B5/iarsee-windows-dev/iarsee.exe` SHA-256
  `30ed4c4333236aeef5233d4803f3828da50769a082c0f8ede0781746e0428f76`.
  Eight Wasm protocols, signed demo installation and update, wrong key and
  tamper rejection passed. All 29 SDK files staged, 20 offline tests and
  both examples passed. Private desktop caption and scroll checks captured
  13 images in `target/iarsee-qa-f79049896b9a448d904b319ac18906c4`.
  One local Lab trial: responsive in 0.948 s, working set 127,004,672 bytes,
  private 100,421,632 bytes, idle CPU 1.406% of one logical core over ten
  seconds. No physical network isolation. The two prior previews remained
  responsive; the new window was confirmed in the background.
- **Delivery:** `2932094` preserves a completed exchange report or conflict
  warning on late cancellation and explains which draft snapshot was saved.
  `f4abd64` distinguishes confirmed duplicates from newly committed inbound
  messages when receipt processing fails. `28c1fbf` samples the current
  local text write separately from the bounded event queue. Fast writes
  can complete between polls. A disconnected or saved snapshot never
  infers submission from an in-progress write.
- **Isolated experiments:** `9f3733f` stops the group after a consumed
  application message fails validation. `9471594` transfers Bob's one-use
  restore authority through a private pipe. A child process reopens his
  encrypted checkpoint, checks the roster and transcript and sends a new
  MLS line accepted by Alice and Charlie. All 28 group tests passed. The
  parent stays alive and shares an OS account with the child. Independent
  profiles, durable freshness and recovery from a crash remain open.
  `215679d` checks the exact reopened inbox record before an ACK following
  an ambiguous write. `d9a2a8c` commits an encrypted receive marker before
  MLS processing. An unresolved marker blocks reopening and ACKs and
  requires a new session. The test inbox v2 rejects earlier records.
  The guard cannot restore a lost message or detect a rolled-back database.
  Production rooms still require two reachable devices.
- **Local Windows verification:** 245 desktop tests passed with the native
  vault probe excluded. Formatting and strict Clippy passed. The native
  suite passed 47 tests including both wall-clock cases. Shared Cargo
  artifacts across worktrees produced a stale native library during an
  inventory check. The counts here supersede intermediate worker counts:
  the coordinator removed only `iarsee-native` dev artifacts and verified
  recompilation of both the native library and client and execution of
  the new tests. Keep separate Cargo targets across worktrees.
- **CI:** [desktop checks](https://github.com/mojomast/iarsee/actions/runs/53226560514)
  passed on `9500650`. Its [Windows candidate](https://github.com/mojomast/iarsee/actions/runs/53226560626/job/164829490553)
  passed packaging and the three-credential probe, including contention,
  restart and cleanup. [All three candidate jobs](https://github.com/mojomast/iarsee/actions/runs/53226560626)
  passed: Linux 14m59s, macOS 22m13s and Windows 20m23s. GitHub reported
  a Node.js 20 action deprecation warning. `00192bc`, `31a1c41` and
  `3d89189` add offline extracted SDK checks on all three platforms and
  eight synthetic staging tests. Eight LAN evidence validator tests also
  passed locally.

#### Review checkpoint `d50f2a1` · distribution HOLD

- **Desktop:** `51bbcfd`, `8de3478`, `2fa03b3` and `f9646b5` add retained
  room navigation, explicit unread review, stable snapshots and keyboard
  paging for current, previous and saved transcripts. `c1dcfc1` keeps
  unconfirmed outgoing lines within the 128-line cap. At 64 outstanding
  messages, a rejected send keeps the draft. A late receipt frees a slot.
  `cd4eefb` shows the host address, port and fingerprint on both invitation
  paths and checks expiry again before copying.
- **Protected delivery:** `637be5d` and `c1dcfc1` retain the original
  request in zeroizing memory across Stop waiting. Reopening checks the
  binding, sequence, attempt and body against pending messages or retained
  receipts. Retry requires the original revision and a fresh lease.
  A changed queue can be inspected read-only. A different binding hides
  the retained text. Never infer delivery from a missing or expired record.
  Closing the process loses a request that did not reach disk.
- **Failure tests:** `c2db92b` and `d8fd5b6` deny SQLite journal writes
  on Windows over loopback. Failed inbound persistence withholds the ACK.
  Failed sender receipt persistence leaves the submitted item pending,
  and retry after simulated restart produces no second copy. `cd4eefb`
  distinguishes conflicting history, confirmed inbound saves, missing ACKs
  and unconfirmed receipt writes. `db4a610` simulates successful key removal
  reported as failure. Ciphertext remains inaccessible and blocks reuse;
  device, draft and transcript slots survive. No automatic orphan deletion.
- **Workspace:** `f8a503e` reconciles consent separately per app. `91864a3`
  and `ff95438` protect companion lifetime, add checklist scrolling and
  remember normal bounds separately per app for this launch. Placement on
  missing, negative and small displays has unit coverage. Mixed-DPI hardware
  and durable personal layouts remain open. `68d8350` tests template isolation
  after encrypted reload. A scripted Sprite Studio transfer rendered color 7
  at (2, 1) in the read-only viewer after both approvals.
- **Group experiment:** `2fa03b3` and `13c5164` cover fixed-roster chat
  reordering, missing predecessors across clean suspension, conflict rejection
  and shared history capacity. The 23 group tests include the three-person
  journey. See [assumptions](../experiments/mls/README.md#three-person-workspace-journey).
  Missing ciphertext is provided manually. Rejection after MLS processing may
  consume a message. Production groups, crash-safe recovery and independent
  freshness checks are open. `2633da7` covers mailbox retry before MLS opening;
  failure between opening and durable inbox commit remains unresolved.
- **Local verification:** 219 desktop tests with the disposable credential
  test excluded, 211 standard tests across eleven manifests, two additional
  native timeout tests: **432 distinct Rust tests**. Formatting, strict
  Clippy and three frozen notice generations passed. Eight synthetic LAN
  evidence tests passed. No physical LAN result is inferred.
- **Hosted evidence at `be46943`:** [Credential Manager probe](https://github.com/mojomast/iarsee/actions/runs/53223684182/job/164820224650)
  passed on the disposable Windows runner. Linux and macOS candidate jobs
  passed. Ubuntu and standalone checks passed; the initial macOS desktop
  job failed to acquire a runner and was retried. `641151c` and `fa89586`
  require a subsequent probe to verify lock contention, fresh-process
  absence of all credentials and directory cleanup before reporting success.
- **Private desktop fixture `8a00b69` on `c2db92b`:** four loopback scenarios
  passed with 103 nonblank screenshots; 105 original screenshot hashes
  retained. The guest opened, closed and reopened a companion. Remember,
  Forget, unread review, lost save completion and dropped ACK were exercised.
  An additional host-companion variant timed out twice at identity restore
  after six seconds. Recheck this path before claiming reliable restoration.
- **Windows development ZIP:** `target/iarsee-d50f2a1.zip`, 151 files,
  29,878,292 bytes, SHA-256
  `1bf2526a584969bc06935eca33c7affe99054af23e2a235c1c1d94a37d6abab2`.
  Extracted `target/Independence-1BF2526A/iarsee-windows-dev/iarsee.exe`,
  SHA-256 `9da8ab7011db5f0fd464e52813f2dca31ad4c5475ff2b0f0256584f681e3fd51`.
  Unsigned. `d50f2a1` separates exact SDK paths from case-insensitive
  Windows collision detection. Archive and eight Wasm workers, wrong key,
  signed plugin installation, tamper rejection and update passed. The 29
  extracted SDK files passed 20 tests plus the poll and silent sequencer
  examples offline. These SDK tests repeat part of the standalone total.
- **Private desktop smoke:** `python -B scripts/windows_preview.py target/iarsee-windows-dev.zip`
  ran caption hit tests and 840 × 560 dialog scroll checks, saving 13
  screenshots and `metrics.json` under `target/iarsee-qa-59619e6b38ff4335b70f9ef99495cf2d`.
  The harness checks ownership and desktop, keeps the test processes in a
  kill-on-close job and never switches the interactive desktop. One local
  trial with a disposable profile and packaged resources reached a visible,
  responsive window in 0.850 s. Working set 128,315,392 bytes; private
  101,945,344 bytes; 1.719% of one logical CPU over ten seconds. This is
  a single dispatch measurement with no external network isolation. The
  packaged resource directory differs from the earlier C4 measurement.
  The new preview and prior C4 client were both responsive after launch.

**Assignments at that checkpoint:** paired fixture owner and desktop reviewer to diagnose
host-side restore after companion closure; coordinator to integrate verified
fixes and monitor hosted candidates. Follow with protected personal layout
storage (no app contents or grants), explicit group recovery after processing
failure, and the [two-device LAN checks](physical-lan.md). Keep group and
mailbox code isolated from the desktop.

#### Earlier integration evidence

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
