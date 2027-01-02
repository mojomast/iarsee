# Native delivery checkpoint

`iarsee-delivery` is a standalone native crate for one conversation’s local
outbox, draft, and inbound replay window. It stores one versioned checkpoint in
`iarsee-private-store`. Use a **separate database file and a unique, randomly
generated vault key per conversation**. The caller allocates and protects both
and passes the opened `Store` to `Delivery::open`. Do not reuse a profile,
identity, or another conversation’s key. Use blocking workers for this API.

- `Delivery::open(store, binding, create)` binds a pristine store only on
  explicit creation. `Binding` contains a fixed 32-byte room ID and both exact
  32-byte pins in local and peer roles. Each bound read or write verifies the
  binding. Rotate pins by provisioning a separate store and key. Unknown
  checkpoint formats are rejected; there is no downgrade or implicit migration.
- `Delivery::create_with_draft(store, binding, draft)` commits the binding and
  draft together at revision one. It rejects any occupied store, including
  one with the same binding.
- For recovery, use `Store::open_existing(path, key)` and then
  `Delivery::inspect_binding(&store)`. Inspection validates the full checkpoint
  without writing and returns only the binding. Independently verify the room
  and pins before `Delivery::open(store, binding, false)`.
- `checkpoint()` returns the committed revision, next outbound sequence,
  submission and acknowledgment cursors, ordered pending messages, inbound
  cursor and replay, and draft. Sequences are one-based and belong separately to
  each direction. `set_draft(revision, ...)` requires the observed revision.
- `enqueue(sequence, attempt, body, clear_draft)` takes the observed next
  sequence and a caller-assigned unique 16-byte attempt ID. If `clear_draft` is
  set, the matching draft is cleared in the same transaction. For an ambiguous
  result, reopen and retry with the **same sequence, attempt, body, and flag**.
  A retry returns the existing status; a different attempt or body conflicts.
  Retain that request identity if the calling app needs to retry across its own
  restart. An expired receipt cannot confirm that an older attempt matched.
- For one message in flight, review `checkpoint()` and its first pending item.
  Native exchange calls `prepare_reviewed_front` with that revision,
  sequence, attempt and `content_digest()` of the reviewed checkpoint.
  This also rejects a different history at the same revision. Keep the
  digest in memory for the review only. It cannot detect a rollback that
  predates the review. The lower-level `prepare_front` checks only the
  revision and item identifiers.
  It returns the original `Outgoing` only after submission intent is committed.
  The store checks the reviewed revision again when committing. An empty queue,
  a mismatched front or a stale revision (even after an unrelated write) fails
  without advancing the queue. After an ACK, review the new front separately.
  Explicitly preparing an already submitted front with a current review returns
  the same item without another write. Preparation does not reserve the item,
  retry automatically or make network sends or other external effects atomic
  with the local commit.
- `mark_submitted(sequence)` records intent **before** the caller attempts
  external delivery. It advances in sequence order. Both queued and submitted
  items remain in `pending` until `acknowledge(sequence)` records a peer ACK.
  ACKs advance one submitted sequence at a time; repeats are no-ops. After a
  crash the caller may explicitly retry a submitted item using that item's
  original sequence and bytes. This crate does not transmit or schedule retries.
- `receive(sequence, body)` commits the next authenticated inbound message
  before returning `Accepted`. An exact retry still in the window returns
  `Duplicate`; conflicting bytes, gaps, and older replays are rejected without
  advancing the cursor. A caller can read back persisted messages after a crash
  before deciding whether to acknowledge them or apply UI effects.

The checkpoint holds at most 64 unacknowledged outbound messages, 64 inbound
messages for replay, 64 acknowledged outbound receipts, and one draft. Messages
and drafts are limited to 16 KiB each. The outbox rejects new messages when
full; only replay and receipt windows evict old entries. This is not a permanent
inbox or an exactly-once delivery guarantee. A storage conflict or ambiguous I/O
failure must be reconciled against the reopened checkpoint.

Transport, peer authentication, key allocation and recovery, app side effects,
and conversation lifecycle are caller responsibilities. Provide only events
already authenticated for the bound room and pins. The checkpoint contains no
crypto session state. SQLite metadata and checkpoint size may remain visible;
authenticated older databases can still be restored. Message bodies are
plaintext in application memory.

## Offline chat copies

The `transcript` module writes an immutable snapshot to a dedicated store
with its own key. `create` accepts 1–128 printable messages in order, up to
4,096 UTF-8 bytes each. `inspect` validates revision one and the entire
snapshot before returning the binding. Check both pins before `read`.
Delivery labels describe observations at save time. A missing submission
event or missing receipt leaves delivery uncertain. This format contains
no retry queue, session secrets, app state or grants.

## Two-client catch-up test

Run `cargo test --offline --locked -j1 --test catch_up` in this crate.
[`tests/catch_up.rs`](tests/catch_up.rs) gives each client its own temporary
database and test key. It models crashes **between commits** by dropping both
clients and reopening both stores. At each restart the caller checks the two
stored bindings against a stable synthetic room ID and independently supplied
device pins, with local and peer roles reversed on the other client. Only then
does the caller explicitly resume and retry pending sequences with their
original bytes. All handoffs and ACKs are local calls.

- A restart after enqueue or submission preserves the work. If the receiver
  committed before the ACK was lost, retry returns `Duplicate` without a
  second write. A committed ACK removes that sequence from subsequent retries.
  Both directions finish with empty outboxes and one ordered copy of each
  message in the receiver’s replay window.
- A changed peer or room, conflicting bytes, and gaps in messages or ACKs
  leave the checkpoints unchanged. Even if all 64 ACKs are lost, the full
  outbox still fits the peer’s replay window. After catch-up, the next message
  displaces the oldest replay entry; retrying that entry returns `ReplayExpired`.

## Catch-up over loopback TLS

Run `cargo test --offline --locked -j1 --test tls_catch_up` in this crate.
[`tests/tls_catch_up.rs`](tests/tls_catch_up.rs) uses `iarsee-direct` for
mutually authenticated TLS on IPv4 loopback only. Each client has a dedicated
encrypted store and random key. The fixture simulates user approval of both
device fingerprints and a separately generated conversation ID. It retains
these decisions, keys and device exports in memory across a simulated restart.
The native `SessionBinding.room` identifies a single invitation and changes
with each fresh invitation, even for the same devices.

Alice reviews the front and calls `prepare_front` before writing the returned
sequence and bytes. Bob commits the message, then
the test drops both connections, devices and stores before he sends an ACK.
The clients restore their devices, verify both stored bindings with reversed
local and peer roles, check the new invitation’s pins and confirm the stable
conversation ID over TLS. A different device or conversation prevents replay.
Alice explicitly retries the original sequence and bytes. Bob reports
`Duplicate` without changing his checkpoint and sends the ACK over TLS.
After both directions catch up, a final reopen verifies empty outboxes and
one ordered copy of each message.

The fixed-size exchanges and retry decisions exist only in this test. The
desktop [protected outbox](../../GUIDE.md#queue-text-for-delivery-after-restart)
uses a [separate exchange](../native/src/exchange.rs) for one explicitly
reviewed text per direction. It never replays live room events. Neither test
exercises a production vault, UI effects, app state or permissions. Resuming
delivery grants no app permissions: the host must check current consent, scope
and grant generation before applying any app action, including a retry.
