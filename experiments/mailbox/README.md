# Local offline mailbox

Run from the repository root with the [MLS experiment](../mls/README.md)'s
dependencies cached. This binary has its own Cargo workspace and lock.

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

Single process, simulated connectivity, volatile memory. Restart loses the
queue, deduplication state, device keys and pending receipts. Deletion drops
the queue's copy without guaranteeing secure erasure. The demo supplies one
fresh KeyPackage per delivery by convention; package reservation, replenishment,
key rotation, persistent MLS state, provider storage limits, crash recovery
and durable delivery guarantees remain open. No sockets, service, desktop
integration, vault or real credentials are involved.
