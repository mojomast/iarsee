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
| A/E coordinator | T, crates/room-core, native session, shared entries and manifests | authenticated source → bounded reducer, ordered replay, receipts | ACTIVE | two-client test |
| B security | T, experiments/mls | primary references → maintained MLS, real three-member test | ACTIVE | membership recovery |
| C storage | T, crates/private-store | injected vault key → encrypted atomic snapshot | ACTIVE | platform adapter |
| D connectivity | T, crates/direct | certificate cards → two processes via mutual TLS | ACTIVE | network lifecycle |
| F desktop | T, src/ui/rooms*, src/ui/panels.rs | service contract → separate private composer | ACTIVE | keyboard testing |
| G/H apps | T, crates/room-apps | versioned interface → convergent board and second app | ACTIVE | encrypted integration |
| I quality | T, scripts/measure_desktop.py, docs/independence-baseline.md | disposable profile → startup, resource and UI measurements | ACTIVE | packaging |
| J review | integrated revision, read only | assembled client → review boundaries and claims | QUEUED | retest corrections |

Checkpoint order: **A** two encrypted headless clients, **B** two LAN
desktops, **C** protected restart and catch-up, **D** group without
creator, **E** app convergence and revocation, **F** remote and asynchronous
delivery, **G** cross-platform candidate. Hold distribution until verified.
See [roadmap](../PLAN.md) and [existing platform procedure](../PORTING.md).
