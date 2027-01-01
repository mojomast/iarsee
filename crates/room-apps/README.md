# Room apps v1

This standalone crate supplies two built-in, headless data models, not a webxdc
implementation or a sandbox. No received code is executed, and the library
performs no I/O. `PixelBoard` has 16×16 cells with palette indices 0–15;
`Checklist` has 32 fixed slots, each with a UTF-8 label of at most 64 bytes
and a checked flag. Empty, unchecked labels clear a slot. The UI defines the
palette. Slots avoid unbounded collections and arrival-order capacity decisions.

## Integration

1. The host chooses unique opaque room and instance IDs and a built-in package
   and constructs `RoomApp::new(Scope { ... })`. The host generates stable,
   unpredictable participant pseudonyms **separately for each room, instance
   and package**, using its established keyed identity mechanism and domain
   separation. Never put real identity or the key in an app event. Devices of
   one participant must coordinate counters or use distinct actor pseudonyms.
   This crate does not generate or authenticate pseudonyms.
2. Obtain explicit user consent and maintain a host-owned `Grant` for each
   actor and scope. Grants are not credentials and must never be trusted from
   the payload. Authenticate each sender and map them to the scoped actor
   independently of the payload. Grant generation must be durable, never
   reused, and advanced on revocation and regrant.
3. Create `Event` with `VERSION`, the exact scope, current generation, a
   logical counter in `1..u64::MAX` and actor, and a package-matching `Action`.
   Persist counters; advance past observed counters before issuing a causally
   later write, using checked arithmetic. `u64::MAX` is rejected and exhaustion
   needs a host-defined migration.
   Encode **only the action** with `encode_action(&action) -> Result<Vec<u8>,
   CodecError>` and carry it in the authenticated encrypted room envelope.
   `decode_action(&bytes) -> Result<Action, CodecError>` accepts at most
   `MAX_ACTION_BYTES` (69) and rejects malformed or noncanonical input.
   The host supplies version, scope, generation, actor and counter from its
   independently authenticated envelope; none are included in action bytes.
   Cap the envelope before allocation. Do not deserialize executable packages.
4. On every action, retry, and asynchronous response, look up the **current**
   grant and call `apply(&event, authenticated_actor, &grant)`. An inactive
   grant or stale generation fails, including replay after regrant. Revocation
   does not undo already accepted writes. Read via `pixel` or `item`; persist
   and restore accepted events plus trustworthy authorization history or
   implement a separately authenticated snapshot format. For example:

```rust
use iarsee_room_apps::{decode_action, Event, Grant, Id, RoomApp, Scope, Stamp, VERSION};

fn receive(app: &mut RoomApp, scope: Scope, actor: Id, counter: u64,
           generation: u64, grant: &Grant, bytes: &[u8]) -> Result<(), &'static str> {
    let action = decode_action(bytes).map_err(|_| "bad action")?;
    let event = Event { version: VERSION, scope, generation, stamp: Stamp { counter, actor }, action };
    app.apply(&event, actor, grant).map_err(|_| "not accepted")
}
```

All parameters other than `bytes` above must come from the host's authenticated
envelope and authorization lookup, not from the action payload.

## Action encoding v1

All fields are single bytes. Pixel: `[1, 0, x, y, color]`. Checklist:
`[1, 1, slot, done, length, UTF-8 label bytes...]`; `done` is exactly 0 or 1,
`length` is 0–64, and empty labels require `done = 0`. Exact length is
required, with no trailing bytes. Coordinates, palette and slot must be in
range. Labels reject Unicode control characters and bidi formatting controls
U+061C, U+200E–U+200F, U+202A–U+202E, and U+2066–U+206F, including on direct
`apply`. This is not a general Unicode spoofing or text-sanitization guarantee.

The host must decide a consistent authorization policy for offline delivery.
Convergence holds only when replicas apply the same set of valid events; if
current grants differ, or a revoked event arrives at one replica before
revocation and another afterward, their states can differ. Reconcile via an
authenticated, consistently ordered authorization log and replay/snapshot
policy outside this crate. Never assume an event's generation proves consent.

## Merge semantics and limits

Each cell/slot retains the maximum `(counter, actor, value)` in lexicographic
order. This is deterministic, commutative and idempotent even for duplicate,
reordered or equivocated events, provided the same authorized set is applied.
It is not wall-clock last-write-wins or a full causal CRDT; a hostile actor can
choose a huge counter (up to `u64::MAX - 1`), and counter exhaustion requires a new instance or a
host-defined migration. Equal stamps use the value as a deterministic
tie-break. Losing values are not retained. Bounds apply to state, not host
queues, event history, decoding allocations, CPU rate or number of instances;
the host must limit those separately. No membership, signatures, encryption,
envelope codec, durable storage, UI, networking, or access control backend is
provided. Scoped pseudonyms are still linkable within an instance.

Run from this directory: `cargo test -j 1` and
`cargo run -j 1 --example simulator` (three participants, disconnect and
rejoin). Build standalone; the sprite handoff depends on `sha2`.

## Repeatable release microbenchmark

From the worktree root, run:

```powershell
$env:CARGO_PROFILE_RELEASE_DEBUG='0'
cargo run --release --locked --manifest-path crates/room-apps/Cargo.toml -j 1 --example bench
```

The benchmark performs 100,000 in-process constructions and drops per app,
100,000 authorized writes to one register, and 500 catch-up rounds. In each
round three initially disconnected participants independently apply 64 edits;
the timed catch-up delivers each participant's other 128 edits in reverse order
plus one duplicate (387 calls total). It verifies all three states are equal
after the timed region. Events and grants are prepared beforehand; offline
edits, setup, equality checks, transport and synchronization are not timed.
The apply test uses a winning write each time; checklist labels in this
workload are about 21 bytes. Times are aggregate averages, not percentiles.

Example single run on Windows 10.0.26300 x86-64, Intel Core i7-14650HX,
Rust 1.100.1, release profile:

| App | Construction and drop | Apply | Catch-up round | Per delivery |
| --- | ---: | ---: | ---: | ---: |
| Pixel Board | 326.3 ns | 12.8 ns | 6.1 µs | 15.9 ns |
| Checklist | 326.4 ns | 59.7 ns | 36.5 µs | 94.4 ns |

These are synthetic, single-process timings and fluctuate with allocator,
CPU scheduling, optimization and hardware. Construction is not process or
client startup. Grant lookup, persistence, cryptography, UI, network and actual
offline waiting are excluded; no full-client latency or memory claim is implied.

The benchmark also reports a **layout estimate**, not measured allocation or
a strict allocator bound. On that build it prints 120 inline bytes plus 16,640
bytes for the two allocated vectors per `RoomApp`, giving approximately 16,760
bytes for a board. Assuming each of 32 populated checklist labels allocates
exactly its maximum 64-byte content, it estimates 18,808 bytes for a checklist.
Both vectors exist in either package. The estimate mirrors private register
layouts using `size_of`, which Rust does not guarantee to match private layout;
it also assumes exact vector and string capacities. Allocator rounding and
metadata, temporary clones, event/grant storage, replay queues, broker/viewer
state, stack, executable and other host memory are excluded. The model limits
label *length*, not allocator overhead or external queues; use an allocator
profiler for real memory and separately bound the host's buffered data.

## Local Pixel Board to Sprite Viewer

`sprite` adds a separate, local-only consumer. It snapshots exactly 256
row-major palette indices into an opaque, non-cloneable `PendingSprite`.
SHA-256 covers a domain tag, transfer ID, both room and instance IDs, both
app-scoped participant pseudonyms, both grant generations and the bytes. The
source and destination types fix the packages to Pixel Board and Sprite
Viewer. Delivery checks the digest, palette bounds and scope, and consumes the
pending object even on failure. The viewer exposes only individual pixels and
provenance; it has no resource export, forwarding, or event ingestion API.

1. Create a `sprite::Provenance` with a fresh host-assigned transfer ID,
   Pixel Board `Scope`, a distinct `ViewerScope` in the same room, and the
   independently scoped producer and consumer IDs.
2. Obtain explicit consent from both sides, represented by host-owned active
   `TransferGrant`s with matching provenance and respectively `Direction::Export`
   and `Direction::Import`. These are separate from room write grants; a write
   grant does not authorize export. The host authenticates identities and
   advances durable, never-reused grant generations on revoke/regrant.
3. Call `SpriteBroker::prepare(&board, provenance, &export, &import)`. The
   broker rejects duplicate transfer IDs for its lifetime, retaining at most
   `MAX_TRANSFERS` (1024) IDs without eviction. At capacity it fails closed.
4. Immediately before `SpriteViewer::deliver(pending, &export, &import)`,
   fetch both **current** grants. Synchronize lookup, revocation and delivery
   under the host's authorization lock or equivalent transaction. Changed
   generations, revocation, wrong viewer and integrity failures reject without
   changing the displayed sprite. `examples/sprite.rs` demonstrates the API
   with synthetic grants; run `cargo run -j 1 --example sprite`.

This is not a security boundary against a malicious host or native Rust caller:
grant structs are host assertions, and a viewer's visible pixels can be copied
outside this interface. The checksum detects corruption but is not a MAC or
signature; it does not authenticate a sender. No external resource decoder or
network format is provided. The host must control access to the broker and
viewer, prevent onward forwarding/reconstruction and loops at integration
boundaries, and ensure a unique transfer ID cannot be reused across brokers or
process restarts (including failures after preparation). The in-memory broker
alone does not provide durable or cross-process replay protection. Revocation
cannot erase pixels already delivered. Never treat displayed pixels as an
authorized new Pixel Board source.

## Design research

* [Webxdc API](https://webxdc.org/docs/spec/api.html) isolates apps from the
  network and uses sendUpdate/setUpdateListener; its
  [selfAddr](https://webxdc.org/docs/spec/selfAddr_and_selfName.html) recommends
  app-specific unlinkable identities. This crate borrows the host-mediated
  state-update concept, not its JS API or binary compatibility.
* [Automerge conflicts](https://automerge.org/docs/reference/documents/conflicts/)
  describes deterministic actor/counter conflict winners while retaining
  conflicting values. This intentionally smaller register model discards losers
  and is not Automerge.
* [Wasmtime interruption](https://docs.wasmtime.dev/examples-interrupting-wasm.html)
  distinguishes deterministic fuel from nondeterministic epochs; its
  [configuration](https://docs.wasmtime.dev/api/wasmtime/struct.Config.html)
  notes that host calls need separate limits and memory must be bounded. No
  Wasmtime is used here; executing untrusted code would require a separate
  security design and is explicitly out of scope.
