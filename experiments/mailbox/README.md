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
expiry; stale or repeated ACKs fail without deleting another entry. The
recipient keeps the accepted ID in memory to retry an ACK without reopening
the Welcome. An ACK means the recipient requested deletion. The queue cannot
prove that the message was read. On verification failure the client withholds
the ACK. A bad head can block later messages until expiry, and a failed join
or decryption may already have consumed one-time state.

## Limits

The runnable demo remains in memory. Only tests checkpoint the queue.
Restarting an MLS client loses its keys, provider state and pending receipts;
the queue cannot recover them. Deletion drops the current queue's copy
without guaranteeing secure erasure. The demo supplies one
fresh KeyPackage per delivery by convention; package reservation, replenishment,
key rotation, persistent MLS state, provider storage limits, crash recovery
and durable delivery guarantees remain open. No sockets, service, desktop
integration, vault or real credentials are involved.
