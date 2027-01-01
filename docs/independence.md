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

Checkpoint order: **A** two encrypted headless clients, **B** two LAN
desktops, **C** protected restart and catch-up, **D** group without
creator, **E** app convergence and revocation, **F** remote and asynchronous
delivery, **G** cross-platform candidate. Hold distribution until verified.
See [roadmap](../PLAN.md) and [existing platform procedure](../PORTING.md).

## Evidence and handoff · 2027-01-01

**HOLD.** A passed on Windows loopback. B requires two physical desktops
with external connectivity independently blocked. C has manual device
save/restore, plus a separate [checkpoint library](../crates/delivery/README.md).
The desktop still loses room state at exit. A restored valid old database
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
  fixture stopped during keyboard navigation before pairing. A full
  desktop chat and app exchange remains unverified.
- `b3456b9dd613ee8741f19376dee2337de28557ed`: fixed shared dialog
  scrolling and added `python -B smoke.py --portable target/iarsee-windows-dev.zip --check-scroll`.
  The packaged Windows test passed at 840 × 560 logical pixels (125%),
  including wheel and Page Up/Down, with the Settings bottom actions
  visible and the header and footer fixed. Checked Plugins scrolling
  separately from the shorter panels. All 175 desktop tests, formatting,
  strict Clippy and portable verification passed. Development ZIP:
  139 files, 29,536,659 bytes, SHA-256
  `b86be2fd1505cc6d76402f7e397d547ccd122e19663c795fb027060550308785`.
- Rebuild after code changes. Each end of a test connection must use
  the same revision: the consent payload changed in `ae6d37b`. Never mix
  results from the earlier portable preview with a corrected build.
