# Independence · integration dashboard

**Distribution HOLD.** Draft [#5](https://github.com/mojomast/iarsee/pull/5)
targets `feature/ritz`. Code checkpoint `473f7685132a40fbb98beb882766867a5e1058dc`
follows `a28df84`. See [evidence](independence.md) and
[versioned boundaries](independence-contracts.md). A verified test applies
only to its scenario. No initiative is release ready.

| Initiative and owners | Integrated and verified | Remaining acceptance and next assignment |
| --- | --- | --- |
| C11 · A1 reducer, A2 room, A3 reviews, A4 SDK | `8e15d03`, `5e857cf`, `f46c093`, `af57893`, `473f768`. Two executable processes used a shared poll and counter, stopped, remixed and re-paired. SDK dashboard simulates notes and counters. | Graphical two-person journey, explicit recovery of values after renewed consent, full keyboard operation. |
| C12 · W1 activation, W2 inspection, W3 transfer, W4 naming | `89d8b1f`, `0675b90`, `aacd478`, `7b379ab`, `473f768`. Customized templates made a TLS round trip. Tab order, reset, local names and permission isolation have model tests. | Check joint use after import, graphical fresh-profile return, saved placement across displays. Theme and widgets are still suggestions. Arcade remains queued. |
| C13 · G1 policy, G2 persistence, G3 recovery, G4 status | EXPERIMENTAL `fab95f6`, `20cf7bb`, `1bc6a2c`. OpenMLS catch-up, removal, policy codec and revoked relay tests. | Protect the policy checkpoint and map actual recovery to status. Desktop groups BLOCKED on independent authority, ordering, freshness and crash-safe ratchet state. |
| C14 · M1 listener, M2 queue, M3 client, M4 operations | EXPERIMENTAL `88c6dd7`, `203d38e`, `765f253`, `6a9e3f1`. One-shot pinned loopback service with protected identity, restart and [operator instructions](../experiments/mailbox/service.md). Client is test-only. | Test failed provisioning and key loss. Desktop configuration and independent client lifetimes BLOCKED on provisioning, private KeyPackage persistence and the early Opening interruption. |
| C15 · R1 restart, R2 retry, R3 lifecycle, R4 app recovery | `6eb995c`, `64d0099`, `2164a47`, `a5b1053`. Eight sequential protected-delivery launches, explicit one-item TLS schedule, receipt labels and fresh app decisions. | Retry timing is caller-managed. No unattended connection. Rebuild reviewed app history locally before considering any transfer. |
| C16 · Q1 Windows, Q2 Linux, Q3 macOS, Q4 physical | `6211e37`, `689ad64`, `b2b93d9`, `a19b592`. Package validators and [operator matrix](platform-qualification.md). Windows tests use synthetic profiles. | Run exact-head candidates, verify disposable credentials, native pickers, mixed DPI, X11/Wayland, Keychain and physical offline LAN. |

## Flagship journey

These are separate demonstrations. There has been no continuous three-user run.

| Step | Evidence and gap |
| --- | --- |
| 1–3 | Development ZIP launch, temporary identity, local Creative Studio editing demonstrated separately. No public 0.2 installer. |
| 4–5 | Verified direct chat supports two devices. Three-member communication remains in the MLS experiment. |
| 6–7 | Graphical Studio creation and synthetic votes captured on Windows. |
| 8–9 | Independent processes reviewed and used the project with two devices. Third participant and graphical joint use remain open. |
| 10–11 | Sprite drawing verified. Reviewed cross-app handoff has isolated tests only. |
| 12–16 | Experimental absence, continued communication and catch-up use supplied authority. Independent three-profile restart remains blocked. |
| 17–18 | Encrypted mailbox submission demonstrated with retained endpoint state. Independent exits remain open. |
| 19 | Separate service processes reopen the pending encrypted queue. |
| 20–21 | A retained receiver opens once and retries acknowledgement. No independent desktop mailbox restart. |
| 22–23 | Two live replicas converge; session restart clears approvals and values. No three-party automatic app recovery. |
| 24–27 | Graphical fresh-profile import and identical re-export with synthetic selections (`1e9f2bd`). The returned variation used two headless processes. Native picker and joint graphical activation remain open. |

## Resume

- Coordinator owns integration, CI, manifests, shared schemas and UI routing.
  SECURITY reviewed Studio scope and withdrawal. PERFORMANCE ran the reducer
  benchmark. RELEASE integrated SDK checks. USABILITY found seven issues:
  Studio stop, hidden sharing status, keyboard access, returning from import,
  remix eligibility, clipboard wording and repeated application losing undo.
- Keep all registered worktrees under `target`. `phase-creator-pair` contains
  a **fixture-only** replacement for file selection. Never ship it. The
  `qual-*` follow-ups start at `473f768`: G2 and G4 roster and status,
  M2 provisioning failures, R4 replay, W3 app use and usability review.
- Run `python -B scripts/check_independence.py --offline`, then desktop
  `cargo test --locked --offline -j1 -- --include-ignored --skip native_vault::disposable_outbox`.
  Run wall-clock native tests separately. See [vault instructions](outbox-verification.md).
  Real vault testing belongs on disposable hosted machines.
- Use the [physical checklist](physical-lan.md) only with authorized isolated
  devices. No force push, publication, public listener or PR merge.
