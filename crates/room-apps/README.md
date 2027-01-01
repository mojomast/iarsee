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
   nonzero logical counter and actor, and a package-matching `Action`. Persist
   counters; advance past observed counters before issuing a causally later
   write. Send an explicitly encoded bounded event inside the existing
   authenticated encrypted room transport. This crate defines Rust types, not
   a byte-level wire format. Before decoding, cap the frame; reject unknown
   versions, oversized strings, and malformed values. Do not deserialize
   arbitrary executable packages.
4. On every action, retry, and asynchronous response, look up the **current**
   grant and call `apply(&event, authenticated_actor, &grant)`. An inactive
   grant or stale generation fails, including replay after regrant. Revocation
   does not undo already accepted writes. Read via `pixel` or `item`; persist
   and restore accepted events plus trustworthy authorization history or
   implement a separately authenticated snapshot format.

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
choose a huge counter, and counter exhaustion requires a new instance or a
host-defined migration. Equal stamps use the value as a deterministic
tie-break. Losing values are not retained. Bounds apply to state, not host
queues, event history, decoding allocations, CPU rate or number of instances;
the host must limit those separately. No membership, signatures, encryption,
wire codec, durable storage, UI, networking, or access control backend is
provided. Scoped pseudonyms are still linkable within an instance.

Run from this directory: `cargo test -j 1` and
`cargo run -j 1 --example simulator`. Build standalone; it has no dependencies.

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
