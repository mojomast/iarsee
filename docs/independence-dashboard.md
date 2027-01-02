# Independence · integration dashboard

**Distribution HOLD.** Draft [#5](https://github.com/mojomast/iarsee/pull/5)
targets `feature/ritz`. The verified Windows development archive at `1d24d01` predates
the changes below. See [evidence](independence.md) and
[versioned boundaries](independence-contracts.md). A verified test applies
only to its scenario. No initiative is release ready.

| Initiative and owners | Integrated and verified | Remaining acceptance and next assignment |
| --- | --- | --- |
| C11 · A1 reducer, A2 room, A3 reviews, A4 SDK | `473f768`, `4977f1a`, `dff3c9e`. Two loopback processes used a poll and counter, stopped, remixed and re-paired. A separate timeout run recovered values with reversed roles and explicit consent. | Graphical two-person journey, keyboard walkthrough and independent restart. |
| C12 · W1 activation, W2 inspection, W3 transfer, W4 naming | `594eeb4`. Two processes exchanged layouts, made independent app decisions and edited a shared board. Synthetic file selection covered fresh-profile re-export separately. | Native picker journey, graphical joint use and saved placement across displays. Theme and widgets are still suggestions. |
| C13 · G1 policy, G2 persistence, G3 recovery, G4 status | EXPERIMENTAL. [Ordered recovery](../experiments/mls/tests/ordered_recovery.rs) combines encrypted provider transactions with the [pinned operator](../experiments/mls/ordering.md). | Supply durable independent witnesses and authenticated desktop provisioning. Operator equivocation, joint rollback and power loss remain unqualified. |
| C14 · M1 listener, M2 queue, M3 client, M4 operations | EXPERIMENTAL. Separate processes reopened their own identities and private publications. A [route continuity test](../experiments/mailbox/tests/route_continuity.rs) exercised two deliveries on one reviewed route. | Qualify interrupted session replacement, platform custody and graphical activation. The service is still loopback-only. |
| C15 · R1 restart, R2 retry, R3 lifecycle, R4 app recovery | `cf8298d`. A scheduled host can distinguish a disconnect between frames after sending from a truncated reply. An observed ACK blocks another attempt. Eight sequential protected-delivery launches and Studio history replay have separate coverage. | Retry timing is caller-managed. No unattended connection. Recheck macOS lock contention on hosted runners. |
| C16 · Q1 Windows, Q2 Linux, Q3 macOS, Q4 physical | `6211e37`, `689ad64`, `b2b93d9`, `a19b592`. Package validators and [operator matrix](platform-qualification.md). Windows tests use synthetic profiles. | Run exact-head candidates, verify disposable credentials, native pickers, mixed DPI, X11/Wayland, Keychain and physical offline LAN. |

## Focused loopback checks

Rust 1.101 passed strict Clippy on the MLS and mailbox experiments with
the configured TLS backend. These tests ran on one Windows host:

- `bafde72` with registration in `f1061b8`: three MLS members exercised
  ordered self-update, interrupted registration, operator restart, removal
  and subsequent messaging. The test held the witness in memory.
- `783366d`: changed bindings and stale handles were refused. A second test
  exercised publication withdrawal, identical retries and lost ACK recovery.
  The test controlled the wrapping keys and retained revisions.

## Process evidence

- `143c7a4` — the sender sealed locally and exited. Later processes submitted
  and retried the same ciphertext. The recipient accepted, restarted and
  recovered the receipt. After intentionally discarding the ACK result, a
  new process observed an empty queue and retained the accepted text.
  The parent supplied storage keys over pipes and ran the operator. This
  demonstrates non-overlap on one Windows host; it does not qualify a LAN.
- `f2fab5d` — separate focused checks exercised process exits around a
  ratchet write, rollback refusal against a supplied revision, encrypted
  creator removal and independent operator restart. No combined desktop
  recovery or operator equivocation protection is claimed.

- `e3e8f6a`, `24cee48` · withholding the independent witness after creator
  removal stopped recovery. In a separate run both survivors exited before
  their replacements restored, rejected replay and exchanged fresh messages.
  The live supervisor still supplies ordering and freshness.
- `a8dd963` · explicit local removal freed three older inbox slots while
  preserving the newest full receipt. A fifth envelope was accepted and
  replay of a removed ID failed. No archival copy or secure erasure is implied.
- `63604c3` · the [mailbox library](../experiments/mailbox/README.md#native-client-library)
  seals once, retries identical bytes, accepts into a protected inbox and
  recovers an ACK from a matching receipt. All 64 mailbox tests passed on
  Windows Rust 1.101.0. The later persistent endpoint API supersedes the
  earlier fixture-only publication restoration.
- `2e669a9` · a confirmed manual host sent only the reviewed first message
  to a receive-only loopback client. The consumed invitation became unavailable.
  Physical LAN and graphical retry qualification remain open.

- `56c93eb` · `peers_continue_after_creator_exit`: the creator's process
  exits before the other two members exchange messages, advance the epoch
  and exchange messages again. Both survivors share a process. Ordering is
  supplied by the fixture. The absent creator remains a member.
- `1e7a2c5` · `independent_peers_after_creator_exit`: Alice, Bob and
  Charlie run in three processes. Both survivors join before Alice exits.
  Bob waits for a successful exit before sending, then the survivors
  exchange messages on either side of a self-update. `9fd4900` adds a
  second update removing the offline creator. Both survivors check the
  two-member roster and exchange another authenticated request and reply.
  Alice remains offline, so this run cannot demonstrate a failed decryption
  by a removed member. Trust and ordering still come from the fixture.
- `dbab20d` · after removal, Charlie saves a protected checkpoint and exits.
  A replacement process resumes without a Welcome, rejects a consumed message
  and exchanges new messages with Bob. The supervisor passes a one-use
  witness and wrapping key through a pipe. Recovery requires this handoff.
- `84ab7a5` · two one-way loopback services use the same clients in reversed
  roles. Both routes reject wrong-role operations and independently acknowledge
  their envelopes across service restarts. This test retains both client devices.
- `6a3d61e` · `nonoverlapping_clients_deliver_one_prekey_message`: three
  sequential children publish, deposit and receive. The parent holds storage
  wrapping keys and orchestrates exits. A disposable one-use prepublication
  checkpoint, supplied pins and direct access to protected stores isolate
  this test from the service transport. No production rollback guarantee.
- `2aa7eac` · separate missing-checkpoint, wrong-key and mismatched-pin
  runs left the ciphertext queued without creating an inbox. The pin
  mismatch consumed the disposable checkpoint.
- `beb2345` · after a lost ACK, a fresh recipient process reads its
  protected receipt and confirms the exact pending envelope. Reopening
  finds one accepted record and an empty queue. The fixture broker keeps
  its authenticated session; the original MLS device is dropped.
- `interrupted_stop_prevents_one_sided_recovery`: an accepted Stop followed
  by worker cancellation before transmission prevents recovery on both
  devices. The chat can still accept a new offer.
- `637e017` · Stop can overtake an approval. Its completion cannot release
  the pending approval or allow another Share while that decision is queued.
  If only one peer completes a reconnect before the next interruption,
  the two clients may need to pair afresh.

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
| 17–18 | Four sequential client processes exchanged an encrypted request and reply through eight one-shot loopback service operations. |
| 19 | Separate service processes reopen the pending encrypted queue. |
| 20–21 | A fresh TLS client verified a durable receipt before sending a withheld ACK (`c20cf67`). A separate restart after discarding the completed ACK result found one record and an empty queue (`db19d13`). Desktop mailbox restart remains open. |
| 22–23 | Two live replicas converge; session restart clears approvals and values. No three-party automatic app recovery. |
| 24–27 | Graphical fresh-profile import and identical re-export with synthetic selections (`1e9f2bd`). The returned variation used two headless processes. Native picker and joint graphical activation remain open. |

## Integrated demonstration: working run sheet

**0/26 accepted.** This proposed sequence tracks a continuous desktop run.
Keep the 27-step Independence and 21-step Renaissance journeys, the C27
(14), C28 (13) and C30 (10) checks and the 217 Renaissance tasks separate.
Do not add their totals. The [C32 device matrix](connectivity-qualification.md)
qualifies hardware combinations separately.

Start with three new fictional profiles on authorized isolated machines.
Record the exact revisions, package digests, platforms, elapsed time, input
method and result at each step. Keep only reviewed application-window images
free of credentials, invitations and private content. Record a blocked step
when a fixture, supervisor or developer tool would have to stand in for a user.
Do not count a later isolated success as a continuous run.

| # | Observable result | Closest evidence or missing prerequisite |
| --- | --- | --- |
| 1 | Launch offline without an account or IRC connection. | Windows development launch only. |
| 2 | Create three independent protected identities. | Disposable stores; native custody pending. |
| 3 | Restart each client and verify the same identity. | Native restart pending. |
| 4 | Verify both contacts and reject a substituted invitation. | Two-device direct tests. |
| 5 | Create a private group with reviewed workspace and privacy choices. | Desktop provisioning pending. |
| 6 | Invite two contacts; each reviews membership before joining. | MLS fixtures. |
| 7 | Exchange messages with attributable senders on all three clients. | Ordered MLS tests. |
| 8 | Install a reviewed shared application and approve its scope. | Two-device Studio only. |
| 9 | Make independent edits and compare all three views. | Two replicas tested. |
| 10 | Close the creator and continue communicating. | Supplied ordering authority. |
| 11 | Restart the creator and reconcile missed messages once. | Process tests retain supervisor custody. |
| 12 | Remove a member and verify subsequent messages stay private. | Ordered removal tests. |
| 13 | Revoke app access and reject an outstanding edit. | Scoped worker tests. |
| 14 | Configure an independently operated private mailbox. | Local supervised CLI; private LAN pending. |
| 15 | Review route, service identity and visibility before approval. | Directed loopback onboarding. |
| 16 | Queue while the recipient is offline; distinguish queued from stored. | Worker journey only. |
| 17 | Restart the service with an undelivered message. | Loopback process tests. |
| 18 | Close the sender, retrieve once and confirm removal separately. | Sequential endpoint tests. |
| 19 | Interrupt acknowledgement and reconcile without duplicate display. | Durable receipt tests. |
| 20 | Reply by a separately approved return route in the same conversation. | Two directed process routes; unified UI pending. |
| 21 | Enable sync explicitly, pause it and confirm no further dispatch. | Desktop lifecycle pending. |
| 22 | Reconnect after bounded retries and reconcile app state without restoring grants. | Read-only history comparison only. |
| 23 | Review a model and outgoing fields, cancel, then generate a declarative draft. | Renaissance; approved inference pending. |
| 24 | Review changes, iterate and install only after approval. | Renaissance editor tests; provider integration pending. |
| 25 | Establish a consented encrypted test call; verify mute, push-to-talk and hangup. | Renaissance; synthetic PCM and test sinks only. |
| 26 | Restart offline and inspect permissions and redacted diagnostics. | Combined restart and privacy review pending. |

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
