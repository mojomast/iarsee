# Experimental local mailbox

Run from the repository root with the locked dependencies cached, including
those of [iarsee-private-store](../../crates/private-store) for native tests.
This binary has its own Cargo workspace and lock.

```sh
cargo run --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1
cargo clippy --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 --all-targets -- -D warnings
cargo fmt --manifest-path experiments/mailbox/Cargo.toml --check
```

With no arguments the binary runs the original offline demo. For the separate
one-operation loopback service see the [operator guide](service.md). Neither
mode configures a desktop client.

Bob publishes a serialized OpenMLS KeyPackage and goes idle. Alice validates
the package, creates a fresh two-member MLS group, and queues its Welcome and
encrypted application message together. Alice's device and local envelope
are dropped. At simulated +60 seconds Bob joins using his retained private
state, authenticates the message, checks its contents, and retries a lost
acknowledgement. The binary checks that the queue ends empty.

**Broker scope:** [Mailbox](queue.rs) implements the FIFO, caller checks,
expiry and ACKs in process. The [demo](main.rs) uses real OpenMLS messages
and an in-memory queue. Pairing, connectivity changes, elapsed time and
lost replies are simulated. Native tests add real encrypted SQLite files
and child processes. The harness supplies keys and retains any broker
session needed to delete a message. The [listener test](service_tests.rs)
starts an independent service process per operation with private operator
pipes. It verifies role-specific TLS access across restarts. Both endpoint
providers and the two service keys stay with the parent test.

## Protected queue restart (native tests only)

```sh
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 queue_process_restart -- --nocapture
```

The test commits the pending queue to a temporary SQLite file using
`iarsee-private-store`, drops Alice and the in-memory queue, then launches
two successive queue processes. Each reopens the database, advances the
simulated clock (+30 then +60 seconds), commits and exits. The parent keeps
Bob idle until both have exited. It reopens revision 3, verifies and decrypts
the message as Bob, ACKs it, commits revision 4 and reopens an empty queue.
Only the parent holds Bob's live MLS state. Each test uses a fresh random
32-byte store key; the parent passes it to children through stdin. The
temporary directory is removed on normal teardown.

The encrypted versioned snapshot contains the ordered public device pins,
simulated time, highest accepted ID, last ID removed by ACK or expiry, and
pending IDs, absolute deadlines and MLS wire bytes. SQLite format, revision,
sealed length, file sizes, journal activity and access timing can be visible
on disk. An empty queue still retains route, clock and ID metadata.

Restore requires an existing authenticated commit and independently supplied
pins in the expected direction. It checks the 68 KiB JSON limit, version,
queue quotas, nonempty frames, increasing IDs above the last removal, and
exact agreement of the high-water mark with the tail or last removal.
Deadlines must imply ordered enqueue times at or before the saved clock
and be unexpired at that clock. A caller time earlier than the saved time
fails. Advancing to the supplied time removes entries expired during downtime
before delivery. The test clock has no external trusted time source.

Only a successful revision-checked commit persists a change. A stale writer
must reopen and reconcile; an interrupted or ambiguous write also requires
reopening. **There is no rollback protection.** Replacing the file with an
older valid copy can resurrect acknowledged items and reset the saved clock
and ID history. The test covers orderly queue process exits.

## Recipient restart and ambiguous ACKs (native tests only)

```sh
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 queue::checkpoint::inbox
```

The [recipient inbox](inbox.rs) uses a separate `iarsee-private-store`
database and independent random test key for one ordered pair of device
pins. Version 3 is the inbox payload format. The queue format stays at
version 1. Store revisions count commits independently in each database.

### Request and reply with two lost acknowledgements

Run `cargo test --offline --locked -j1 --manifest-path experiments/mailbox/Cargo.toml bidirectional_delivery`.
The [round trip](round_trip.rs) has two directed routes and four separately
keyed stores. Both messages use the same numeric ID. Crossed keys, routes
and acknowledgements fail. Fresh queue and inbox processes exercise
restart. After a lost acknowledgement in each direction, both queues
drain and each inbox retains exactly one authenticated record.

Each idle device retains its MLS provider and private KeyPackage material
until its turn. The parent supplies keys through stdin, sessions, expected
ciphertexts, pins and simulated time. Both devices are dropped before
acknowledgement recovery. The fixture does not persist a complete client
identity or provide a broker listener.

### Four sequential client processes

Run `cargo test --offline --locked -j1 --manifest-path experiments/mailbox/Cargo.toml nonoverlapping_clients_`.
The [lifetime fixtures](lifetimes.rs) use disposable stores. For the
request and reply, the supervisor reaps each child before starting the next:

1. Bob publishes a KeyPackage and protects a one-use pre-group checkpoint.
2. Alice deposits the request. She keeps her signer and pin, starts a clean
   provider and publishes a return KeyPackage for that same identity.
3. Bob consumes his checkpoint, verifies and accepts the request and commits
   its ACK. Only then does he deposit the reply.
4. Alice consumes her checkpoint and accepts and acknowledges the reply.

Each route uses ID 1, rejects reversed pins and finishes with one accepted
record and an empty reopened queue. The parent supplies wrapping keys and
paths. It never constructs an MLS endpoint. Separate tests cover missing
or miskeyed state, a mismatched pin and retry from a durable receipt after a
lost ACK. The retry fixture retains its broker session.

This tests protected stores directly, with fixture trust and simulated
time. It does not combine the clients with the loopback service. The
test-only v2 checkpoint stores one typed OpenMLS `KeyPackageBundle` and
signing pair (64 KiB limit). Restoration writes the bundle to a fresh
provider using its OpenMLS reference. It cannot detect a
restored backup. Request acceptance and reply deposit are separate commits;
a crash between them can leave the request accepted without a reply.

The [registered service variant](service_lifetimes.rs) runs the same four
client phases through two independently provisioned loopback TLS routes.
Run `cargo test --offline --locked -j1 --manifest-path experiments/mailbox/Cargo.toml nonoverlapping_clients_exchange_through_registered_services`.
Each direction uses four service processes: submit, fetch, acknowledge and
check for an empty queue. Restored clients verify the registered TLS and MLS
identities and confirm the exact durable receipt before acknowledging.
The supervisor supplies registration data and wrapping keys. The disposable
MLS checkpoint and the gap between acceptance and reply still apply.

Two additional service runs restart the recipient after durable acceptance.
If the ACK was withheld, the new client checks the same envelope and route
against its receipt before sending the ACK. If the ACK completed but its
result was discarded, the new client checks for the original receipt and
an empty queue without sending another ACK. An empty queue alone could
also mean expiry. Neither restart receives a private MLS publication key.

### Persistent directed endpoints

`irc_mailbox::persistent::Endpoint` is a separate experimental API. Use a
serialized worker, an exclusive private directory and distinct random keys
for identity and state. Keep the expected revision independently. Never take
it from a restored database or lower it to reopen one. Changes can commit
before the process reports success. If the host cannot reconcile the exact
revision, stop and preserve the profile.

1. Create each endpoint once. Compare its public TLS card, MLS identity and
   signing key independently with the other party. Give the reviewed public
   pairs to `registration` and the [operator](service.md#embedded-operator).
   Compare the service card separately before confirming `Endpoint::review`.
2. Publish the recipient's public KeyPackage. Keep the private bundle in its
   encrypted profile. The sender seals once and can reopen and retry the
   identical ciphertext with fresh invitations. Queue storage is pending.
3. The recipient reserves the exact head before opening it. A successful
   protected replacement stores the accepted text and full receipt together.
   `prepare_ack` checks the observed head against the latest receipt. Sending
   the ACK takes another invitation. Loss of its result requires a new peek.
4. Independently verify the delivery ID, envelope digest and route before
   confirming a transition. `Retire` discards the sender's retry. `Rotate`
   preserves the recipient receipt and publishes a fresh package. `Replace`
   abandons an interrupted opening without reusing its package or producing
   a receipt. This cannot recover the interrupted plaintext. Coordinate a
   fresh delivery with a higher ID. Never substitute queue disappearance for
   confirmation from the other party.
5. Review an oldest prefix before removing local receipts. The newest
   receipt and replay floor survive. At most four receipts and 256 retired
   sender package references are supported. No automatic archival or secure
   erasure is provided.

`tests/process_delivery.rs` runs sequential endpoint processes on loopback.
Each endpoint generates its own private material. The parent controls storage
keys, expected revisions and the service; the reverse route uses fresh
profiles. This scenario discards the ACK result after processing. It does
not test a power failure, independent revision custody or physical devices.

### Native client library

`irc_mailbox::client::Client::new` borrows a local TLS device and a separately
verified service card. It opens no connection. Each `health` or `peek` call
requires a fresh loopback invitation matching both pins. `peek` returns
bounded, unverified envelope metadata. It cannot authorize an ACK alone.

`Sender::seal` consumes a volatile sender and prepares one envelope locally
for a verified recipient and a nonzero ID. The body limit is 4 KiB; the
KeyPackage and combined encrypted envelope are each limited to 8 KiB.
Keep `Sealed` for explicit `put` attempts with fresh invitations. A retry
submits the same bytes. `Stored` and `AlreadyPending` describe the queue;
neither proves delivery. The sender cannot recover this handle after exit.

For a new receiving route, explicitly provision the protected inbox with a
fresh key and independently verified sender pin. `Recipient::publish` consumes
the volatile receiver and returns a publication handle and public KeyPackage.
Losing the handle before acceptance requires new provisioning. Keep it out
of the application inbox and never restore it from an older backup.

On a serialized storage worker, `Pending::accept` authenticates the delivery,
promotes it to the protected inbox and reopens the receipt. `read_accepted`
returns only promoted text. On restart, use `Client::observe` and consume its
`QueueView::recover` result on the storage worker. An authenticated empty
peek can finish promoting a staged receipt after expiry without producing
ACK authority. A transport error never substitutes for an empty observation.
For an existing head, `Pending::recover` checks the exact ordered pins and
ciphertext without needing private MLS state.
Both paths require the host to maintain an independently verified association
between service, TLS identity, MLS pins and local storage. Only an exact match
provides a one-use acknowledgement for the original client. Sending it requires
an explicit `send` with a fresh invitation. Interrupted `Opening` still needs
a new session. There is no autonomous registration or durable MLS backend.

The [CLI](main.rs) still runs the demonstration with no arguments.

### Version 3 receive lifecycle

For the first delivery into a new inbox, each numbered step is one
revision-checked commit:

1. `Ready` with no accepted records.
2. `Opening` with the exact queue ID, Welcome and PrivateMessage under the
   ordered route pins. Only the caller whose revision-checked marker commit
   succeeded may now call OpenMLS, once. A write error stops before MLS.
3. `Pending` replaces `Opening` immediately after [Device::open](mls.rs)
   returns the authenticated application body. The inbox stores that body
   with the exact envelope. The accepted history is unchanged. This state
   permits recovery but cannot authorize an ACK.
4. `Ready` with the pending record appended once. The recipient reopens
   the inbox to validate `Pending`, then commits the append and clears
   `Pending` together. It closes the writer and independently verifies
   `Ready`, both pins, the next revision, the version and the entire
   accepted history before requesting an ACK.

Recovery from step 3 needs no MLS provider. An exact redelivery of the latest
accepted head needs no further inbox write or MLS open. On restart, an empty queue
or newer head still allows promotion of `Pending` without an ACK. An earlier
head or the same ID with changed bytes blocks promotion and ACK.

**Version 2:** A valid `Ready` snapshot retains its accepted history and
can confirm a retry without migration. The next new delivery writes version
3 with its `Opening` marker. A version 2 `Opening` still requires a fresh
session. Readers reject version 2 `Pending`, a missing receive state and
all versions other than 2 and 3.

### Where a receive can still be lost

**Reopening an inbox in `Opening` requires a fresh trusted session.**
The marker cannot distinguish a lost marker reply before MLS from a crash
during MLS or after successful authentication but before `Pending` commits.
For these devices, `StagedWelcome::new_from_welcome` consumes Welcome key
material even if the caller never completes the join. Failed validation
also leaves the marker. The recipient refuses further opens and ACKs on
that route, including retries for earlier records, even after queue expiry.
This can abandon an unused KeyPackage or lose a body held only in memory.

`crash_after_open_before_inbox_commit_leaves_no_ack_authority` simulates
losing the opened body and both devices before step 3. A fresh child process
checks the persisted marker against the independently reopened queue head
and returns `NeedsNewSession`. The harness then pairs two newly generated
devices with separate pins, a new KeyPackage, group, queue, inbox and keys.
Only a new message is delivered and acknowledged there. The old head stays
pending until its simulated expiry; the lost body is never reconstructed.

[`recipient_exits_before_ack`](interruption.rs) runs three native child
processes with separate temporary databases. Each child creates both MLS
devices and exits with both stores still open, bypassing Rust destructors.
The parent retains the store keys and receives only public pins and ciphertext
from the child. It independently reopens the queue and inbox:

| Exit point | Durable evidence and recovery decision |
| --- | --- |
| After MLS open, before staging commits | Revision 2: `Opening` only. Require a new session. |
| After staging commits, before acceptance | Revision 3: `Pending` with the exact body and envelope. Promote to revision 4, verify, then allow an ACK retry. |
| After acceptance commits, before confirmation or ACK | Revision 4: `Ready` with one matching record. Allow an ACK retry without another write. |

The parent verifies the queue head is intact and reconciles twice to check
that acceptance never duplicates a record. This test stops at the recovery
decision; the parent has no broker session for submitting an ACK.
Machine power loss and interruption inside SQLite commit remain untested.

### Lost inbox commit result

```sh
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 lost_inbox_result
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 promotion_requires_independent_confirmation_before_ack
```

After one MLS open, the recipient keeps the expected pins, envelope and
authenticated body in memory across an uncertain staging write. The
`lost_inbox_result` tests inject a storage error, drop both MLS devices
and independently reopen the protected inbox:

| What persisted | Result |
| --- | --- |
| Exact `Pending` record, staging reply lost | Promote and verify, ACK once, then reopen an empty queue and one accepted inbox record. |
| No staging commit | `Opening` remains. Require a fresh session and leave the original head pending. |
| Valid snapshot at the expected revision with either pin, ID, either wire field or body changed | Withhold the ACK even for a one-byte difference in the body alone. |
| Staged inbox temporarily inaccessible | Leave the head untouched. Once access returns, validate the staged record, promote and verify before ACK. |

The separate promotion test loses the **acceptance** write result. If
`Pending` remains, the recipient withholds the ACK and can reconcile again.
If the expected `Ready` commit persisted, independent confirmation permits
the retry. A changed body fails confirmation. After process loss the
original in-memory body is unavailable. Recovery trusts the inbox writer
and the authenticated snapshot. It can compare the history across promotion
only if it starts from `Pending`. A restart from `Ready` checks the latest
accepted envelope against the observed head.

### Lost queue ACK and recipient restart

In `recipient_restart` the first child promotes `Pending` before the parent
stages an ACK. The parent drops the uncommitted queue writer and both MLS
devices are gone by the first retry. The harness retains the ephemeral store
keys and a trusted local queue session. Each recipient child receives only
the inbox key, route pins and observed head via stdin. It returns a decision
by exit code. The parent submits any ACK through the retained session.

| Observed after restart | Action |
| --- | --- |
| The ACK was staged but the queue write never committed. ID 7 and both wire fields match. | Request a retry. The broker rechecks the route and exact observed head before a revision-checked queue commit. |
| The queue committed the ACK but its reply was lost. ID 9 is now first. | Leave ID 9 alone. An empty queue also needs no ACK. Absence alone cannot distinguish deletion from expiry. |
| Same ID with changed bytes, an earlier head, mismatched pins, unreadable store or missing record | Withhold the retry. Never substitute a new head for the observed one. |

**Storage unavailable before marking:** The test moves the closed inbox file
aside. Opening the existing store fails, leaving the exact queue head intact
with no ACK. It restores the file and reopens the queue, then verifies one
committed inbox record and persisted removal. This restarts storage handles
only: Bob retains his original provider and unused private KeyPackage state.
Restoring file access cannot replace those keys or undo a consumed Welcome.

`Opening` or `Pending` counts as one entry toward the inbox limits of four
entries and 16 KiB of combined wire bytes. Each envelope must fit 8 KiB and
follow the accepted IDs in increasing order. Each stored body must fit
within its PrivateMessage length. The JSON payload is capped at 132 KiB.
ACK and queue expiry do not erase inbox history.
`client::RemovalReview::prepare` selects older entries from the start of a
ready inbox. The host must show `selected()` privately and obtain explicit
approval before `confirm`. The latest full receipt always stays available
for replay checks and ACK recovery. Confirmation checks the ordered pins,
revision and full reviewed history, then independently reopens the result.
No automatic removal, archival copy, secure erasure or rollback detection
is provided. Reauthentication after session loss remains open.

## Trust and visibility

- The fixture generates separate, temporary device keys. Pairing supplies
  both endpoints and the queue with trusted credential and signing-key pins
  before the exchange. Alice checks Bob's validated KeyPackage against his
  pin. Bob checks the exact two-member roster before joining, then verifies
  the OpenMLS-processed sender against Alice's pin and the queue ID against
  MLS authenticated data. A matching name alone fails.
- A private Rust caller handle issued by the local device gates queue access:
  only Alice can submit, only Bob can fetch or ACK. This assumes trusted
  in-process calls. There is no network authentication or signed receipt.
- The queue knows the route, public pins, sequential IDs, enqueue/expiry
  times, sizes, retries, fetches and ACKs. MLS framing exposes metadata
  including the group ID, epoch, authenticated data and KeyPackage reference.
  The queue retains opaque wire bytes without plaintext or private keys.

## Queue contract

One FIFO route holds at most four entries, 8 KiB per entry and 16 KiB total
for serialized Welcome plus PrivateMessage bytes. Both must be nonempty.
Overflow or invalid size rejects the write without eviction or consuming
the ID. Each entry expires at age 300 seconds on the explicit simulated
clock; advancing time purges expired entries. Clock overflow is rejected.

New IDs must be positive and strictly increasing. Retry the **same bytes**
with the same pending ID: this succeeds without extending expiry. Different
bytes conflict. A high-water mark rejects old IDs after ACK or expiry, and
skipped IDs cannot be backfilled. Reaching `u64::MAX` exhausts the route.

Fetch leaves the head in place. Only a matching head ACK removes it before
expiry; stale or repeated ACKs fail without deleting another entry. In the
runnable demo the recipient keeps the ID in memory to retry without reopening
the Welcome. An ACK means the recipient requested deletion. The queue cannot
prove that the message was read. On verification failure the client withholds
the ACK. A bad head can block later messages until expiry, and a failed join
or decryption may already have consumed one-time state.

## Limits

The runnable demo remains in memory. Protected queue and inbox storage are
test-only. The marker assumes a trusted writer and an intact inbox. Replacing
the database with an older authenticated copy can erase the guard. Neither
file protects against rollback. MLS processing, inbox persistence and queue
ACK remain separate operations without an exactly-once guarantee. No MLS
provider or private KeyPackage state is saved or restored. Only committed
`Pending` or accepted records preserve a body. Deletion drops the queue's
copy without guaranteeing secure erasure. The demo supplies one
fresh KeyPackage per delivery by convention; package reservation, replenishment,
key rotation, persistent MLS state, provider storage limits, crash recovery
and durable delivery guarantees remain open. No sockets, service, desktop
integration, vault or real credentials are involved.

### Integration gate for earlier recovery

The [locked](Cargo.lock) OpenMLS 0.10.0 stack uses `OpenMlsRustCrypto`
0.7.0 with `MemoryStorage`. The `openmls_traits` 0.7.0 `StorageProvider`
API exposes separate operations such as `delete_key_package` and
`write_message_secrets`. It supplies no transaction spanning those calls
and the inbox. [Store::commit](../../crates/private-store/src/lib.rs)
atomically replaces one application snapshot. Keep live MLS state out of
that store.

Before relaxing `NeedsNewSession`, demonstrate a supported provider that
durably commits one-time key consumption, receive state and the authenticated
body plus exact envelope together. Extend `recipient_exits_before_ack` with
exits during Welcome handling and around that commit. A fresh process must
recover exactly one verified record after commit and refuse ambiguous
state before commit. Reject any Welcome replay, stale-state restore,
duplicate append or premature ACK.
