# Local offline mailbox

Run from the repository root with the locked dependencies cached, including
those of [iarsee-private-store](../../crates/private-store) for native tests.
This binary has its own Cargo workspace and lock.

```sh
cargo run --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1
cargo clippy --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 --all-targets -- -D warnings
cargo fmt --manifest-path experiments/mailbox/Cargo.toml --check
```

Bob publishes a serialized OpenMLS KeyPackage and goes idle. Alice validates
the package, creates a fresh two-member MLS group, and queues its Welcome and
encrypted application message together. Alice's device and local envelope
are dropped. At simulated +60 seconds Bob joins using his retained private
state, authenticates the message, checks its contents, and retries a lost
acknowledgement. The binary checks that the queue ends empty.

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

The recipient uses a separate `iarsee-private-store` database and independent
random test key for one pinned sender/recipient pair. The version 2 test
snapshot requires an explicit receive state. Older snapshots are rejected.

### Interrupted receive and fresh pairing

For the first delivery, the protected inbox advances through three revisions:

1. `Ready` with no accepted records.
2. `Opening` with the exact queue ID, Welcome and PrivateMessage under the
   ordered route pins. Only the caller whose revision-checked marker commit
   succeeded may now call OpenMLS, once. A write error stops before MLS.
3. `Ready` with the verified body and full envelope in one accepted record.
   This commit replaces the marker atomically at the revision returned by
   step 2. The recipient independently reopens the store before requesting
   an ACK. An exact redelivery of the accepted head needs no further write
   or MLS open.

**Finding `Opening` on reopen requires a fresh trusted session.** The
recipient refuses further opens, acceptance confirmation and ACK retries
on that route, even for an earlier accepted record or after queue expiry.
A lost marker reply or a crash before MLS can therefore abandon an unused
KeyPackage. Failed MLS validation also leaves the marker in place.

`crash_after_open_before_inbox_commit_leaves_no_ack_authority` simulates
losing the opened body and both devices before step 3. A fresh child process
checks the persisted marker against the independently reopened queue head
and returns `NeedsNewSession`. The harness then pairs two newly generated
devices with separate pins, a new KeyPackage, group, queue, inbox and keys.
Only a new message is delivered and acknowledged there. The old head stays
pending until its simulated expiry; the lost body is never reconstructed.

`recipient_exits_before_ack` runs two native child processes with separate
temporary databases. Each child creates both MLS devices and exits from the
acceptance callback with the stores still open, bypassing Rust destructors.
The parent retains the store keys and receives only public pins and ciphertext
from the child. It independently reopens the queue and inbox:

| Exit point | Durable evidence and recovery decision |
| --- | --- |
| After MLS open, before acceptance commit | Queue head intact, revision 2 opening marker, no accepted body. Require a new session. |
| After acceptance commit, before confirmation or ACK | Queue head intact, revision 3 with one matching record. The recipient can request an ACK retry. |

The test checks the retry decision without granting a new process access
to the old broker session. It exercises process exit at two known boundaries.
Machine power loss and interruption inside SQLite commit remain untested.

### Lost inbox commit result

```sh
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 lost_inbox_result
```

After one MLS open, the recipient keeps the expected pins and accepted
record in memory. It closes the writer and independently reopens the existing
inbox before requesting deletion. The authenticated snapshot must validate
for both ordered pins. Its latest record must match the ID, every byte of
the Welcome and PrivateMessage, and the accepted body. The broker still
checks the observed head before staging the queue ACK.

The tests inject the same storage error at the acceptance write and drop both
MLS devices before confirmation. They use real temporary protected stores:

| What persisted | Result |
| --- | --- |
| Exact record, commit reply lost | ACK once; reopen an empty queue and one inbox record. |
| No acceptance commit | The marker remains. Require a fresh session and leave the original head pending. |
| Valid snapshot at the expected revision with either pin, ID, either wire field or body changed | Withhold the ACK even for a one-byte difference in the body alone. |
| Committed inbox temporarily inaccessible | Leave the head untouched. Once access returns, retry only the independent read, then ACK on an exact match. |

The expected body is cleared when the pending record is dropped. This check
requires that volatile evidence to survive the lost reply. It never rewinds
MLS state, retries the Welcome or repeats the write. A process crash can
lose that evidence. After restart, reconciliation relies on the trusted
inbox writer and the exact envelope in the authenticated record. The
original in-memory body is no longer available for independent comparison.

### Lost queue ACK and recipient restart

`recipient_restart` drops both MLS devices. The parent test harness retains
the ephemeral store keys and a previously authenticated local queue session.
Each fresh recipient process receives only the inbox key, route pins and
observed head via stdin. It recovers the body and latest delivery ID from
the encrypted inbox without opening the Welcome again.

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

The marker counts toward the inbox limits of four entries and 16 KiB of
combined wire bytes. Each envelope must fit 8 KiB and follow the accepted
IDs in increasing order. The encrypted snapshot also holds the recovered
bodies and pinned route. ACK and queue expiry do not erase inbox history.
Inbox pruning and reauthentication after session loss remain open.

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
provider or private KeyPackage state is saved or restored. The inbox can
recover only previously committed application records. Deletion
drops the queue's copy without guaranteeing secure erasure. The demo supplies one
fresh KeyPackage per delivery by convention; package reservation, replenishment,
key rotation, persistent MLS state, provider storage limits, crash recovery
and durable delivery guarantees remain open. No sockets, service, desktop
integration, vault or real credentials are involved.
