# Native plugin SDK for iarsee 0.2.1-alpha.1

Start with the [offline collaborative poll](QUICKSTART.md). This development
build keeps the existing plugin protocol. The lifecycle and transfer modules
are experimental host models; neither grants access to a live room.

From this directory, run `cargo run --offline --locked --example lifecycle_review`
to see how a simulated host handles a delayed reminder. Suspension and a
grant change each invalidate the earlier approval. The example schedules
no system notifications.

`iarsee-sdk` is a standalone Rust crate for native iarsee plugins. From a
neighboring crate, add `iarsee-sdk = { path = "../sdk" }` to `[dependencies]`.
Use `serve` with a closure that can keep state between events:

```rust
use iarsee_sdk::{View, serve};

fn main() -> std::io::Result<()> {
    let mut events = 0;
    serve(|_event| {
        events += 1;
        View::new().line(format!("Events received: {events}"))
    })
}
```

## Protocol

Read UTF-8 JSON events from stdin and write exactly one compact JSON `View` per
event to stdout. Each message ends with LF, and each JSON payload is at most
16 KiB, excluding the LF. `serve` handles framing and flushes every reply.
The desktop host discards stderr and gives a native app three seconds per
reply. Keep stdout exclusively for the protocol. The event shapes are:

```jsonl
{"type":"restore","state":"saved state"}
{"type":"open"}
{"type":"command","input":"Where should we eat?"}
{"type":"action","label":"Results"}
{"type":"chat","nick":"ada","text":"vote A","highlight":false}
{"type":"request","nick":"ada","input":"vote A"}
{"type":"activity","kind":"join"}
{"type":"gap","missed":3}
```

`restore` arrives once before the initial `open` if a matching
`app.storage` snapshot exists. `open`, `command` and `action` are local
events. A table selection or form submission arrives as `command`.
Observations require opt-in permissions in a v3 manifest:

- `channel.read` delivers ordinary new `chat` with nick, text and highlight
  in the granted channel; there is no history or DM access.
- `channel.commands` delivers `request` only for new ordinary channel chat
  addressed to this plugin with the exact lowercase `!<package-id> [args]`.
  `nick` is the author;
  `input` contains the arguments without the command prefix, or `""` if there
  are no arguments. The host rejects manifests that combine `channel.commands`
  and `channel.read` to prevent duplicate delivery.
- `channel.activity` delivers anonymous `activity` with only a `kind`: `join`,
  `part`, `kick`, `topic`, `message`, or `action`.

A view has `lines` (up to eight visible lines of at most 256 characters
each) and `draft` (optional). A draft requires `channel.draft` and a
`command` or `action` event. It must be nonblank, at most 350 UTF-8 bytes,
with no controls, directional formatting characters or slash after leading
whitespace. **Insert into composer** requires an empty input in the original
channel, and the user sends the draft manually.
`View::new().line("…").draft("…")` builds a view. Example response:

```json
{"lines":["Where should we eat?","A: 1   B: 0"],"draft":null}
```

Use `.line("@save STATE")` once in a `command` or `action` response when
granted `app.storage`. `STATE` is at most 1,024 UTF-8 bytes, with no controls
or directional formatting characters. The host maintains one local slot per
package ID and restores it only for the same component digest and scope.
Use `.line("@reply TEXT")` once in a `request` response when granted
`channel.reply`, which also requires `channel.commands`. `TEXT` must be
trimmed, 1–300 UTF-8 bytes, and free of controls, directional formatting
characters and an initial `/`, `!` or `.`. With that grant the host can
send a public reply in the original channel without review: one pending
reply per instance and at most one accepted every ten seconds. Excess
replies are dropped. The two directives are removed from the panel.

## Native launch modes

Pass one flag and the exact absolute path per app, then review its
runtime, file SHA-256, and any channel grant in `/plugin` or `/demos`.
Approval is for this host launch; a [signed package](../PACKAGES.md) still
requires the flag and review. The host checks the executable again before
launch. It does not verify adjacent libraries. Use a `.exe` component on
Windows and an extensionless executable on [Linux](../LINUX.md) or
[macOS](../MACOS.md). See [Unix launch modes](../UNIX-WORKERS.md) for
bubblewrap and Seatbelt requirements.

| Flag | Windows boundary | Job limits |
| --- | --- | --- |
| `--isolated-app` | Capability-free AppContainer, no child processes; choose **Run isolated** | 1 process, 256 MiB job memory, 20% CPU hard cap |
| `--native-app` | Runs with your Windows user access to files and networking; choose **Trust & run** | 8 processes including the app, 512 MiB job memory, 50% CPU hard cap |

Both modes run inside a kill-on-close Windows job and use only the protocol
stdio handles, with stderr discarded. The launcher constructs an environment
with `SystemRoot` and `WINDIR`; isolated apps also get `LOCALAPPDATA` pointing
to their per-user AppContainer profile, keyed by the executable's path.
Channel grants filter what iarsee passes to the app; they do not restrict
what a full-trust program can do with its own OS access.

For isolated apps use an ordinary local NTFS folder. The executable, any
DLLs it needs, and the working path must be readable or traversable by the
AppContainer as appropriate. If Windows denies launch, check read/execute
and traversal ACLs for the reported AppContainer SID on the required paths.
The launcher supplies no network capabilities and refuses profiles with a
Windows loopback exemption; OS ACLs and firewall policy determine effective
access. There is no fallback from AppContainer to full trust. Tools that
require loopback, such as Beacon, need the explicit full-trust mode.

## Shared apps v1 (standalone Rust)

`iarsee_sdk::shared` provides data-only replicas. The examples run entirely
in memory. This module has no desktop integration, network,
storage or code loader. The `serve` protocol and the IRC channel poll below
are unchanged.

### Run the portable examples

The iarsee 0.2.0 desktop package includes the `iarsee-sdk` 0.1.0 Rust crate.
`shared::VERSION` (1) versions the shared app API. Manifest v3 describes
desktop plugins. The shared examples need no plugin manifest or desktop grant.

1. Install Rust and Cargo with a native linker (tested with Rust 1.100.1).
   The crate uses edition 2024. The full example suite also uses let chains,
   which require Rust 1.88 or newer.
2. Copy the entire `sdk` directory to a writable development folder. Find it
   beside `iarsee.exe` on Windows, under `share/iarsee` on Linux or inside
   the macOS app's `Contents/Resources`. In a source checkout use `sdk`
   directly. Open a terminal **inside `sdk`**, beside `Cargo.toml`.
3. Offline builds require a populated Cargo cache. The package includes a
   lockfile but no registry cache. Prepare the cache with `cargo fetch --locked`
   on a connected development machine before working offline, or use an
   existing cache containing those locked dependencies.

```text
cargo run --offline --locked -j1 --example shared_poll
cargo run --offline --locked -j1 --example shared_sequencer
cargo run --offline --locked -j1 --example shared_dashboard
cargo test --offline --locked -j1 --all-targets
```

In the [three-replica example](examples/shared_poll.rs), Charlie disconnects
after voting. Alice and Bob vote. Charlie sees revision 3 before 2, catches up
through replay with a duplicate, then changes his vote. All three replicas
agree at revision 4: morning 1, afternoon 2. The simulated host rejects a
pending withdrawal both during revocation and after regrant. Charlie opens
a fresh replica, catches up and submits a new withdrawal. Revision 5 ends
at morning 1, afternoon 1. Names, identities and grants are synthetic.

In the [silent sequencer](examples/shared_sequencer.rs), two writers edit
an 8 × 16 boolean grid. A read-only participant reconnects and recovers
from a checkpoint. `sequencer::SetCell { row, step, active }` assigns one
cell. The grid has no timing, audio or playback.

### Shared dashboard

The [standalone dashboard](examples/shared_dashboard.rs) implements `SharedApp`
in one file. Alice and Bob propose edits at revision 0. A read-only viewer
disconnects after revision 1, sees revision 5 out of order and replays 2–5.
Retrying the final increment after replay leaves Alice at **2, Ready** and Bob at
**1, Testing**. The example checks all three replicas against the committed
state and asserts that a reader cannot write, Bob cannot submit Alice's
effect, and a different instance cannot authorize it.

Each authenticated writer can edit only their own row. All readers can see
every row. The first edit reserves one of 32 rows for the life of the instance.
`Increment` adds one to a counter starting at zero; increments beyond 255
and new rows beyond 32 return `Error::Capacity`. `SetNote` replaces the note
without changing the count. An empty note clears the text. Notes allow up to
64 UTF-8 bytes and reject controls, line and paragraph separators, and bidi
formatting characters. Run `cargo test --offline --locked -j1 --example shared_dashboard`
inside `sdk` to check replay, authorization and the bounds.

### Pixel Board and Checklist adapters

Use `Replica::<PixelBoard>` or `Replica::<Checklist>` with the corresponding
`SharedApp::PACKAGE` in the scope. Both use the host's committed order:

| Module and model | Operation supplied to `propose` | Read from `state()` |
| --- | --- | --- |
| `pixel_board::PixelBoard` | `Pixel { x, y, color }` with each field in 0–15 | `pixel(x, y)`; blank is 0 |
| `checklist::Checklist` | `Item { slot, label, done }` in slots 0–31 | `item(slot)`; empty is `None` |

An empty unchecked label clears a slot. Labels allow up to 64 UTF-8 bytes
and reject Unicode controls and the bidi formatting characters excluded by
[room-apps v1](../crates/room-apps/README.md#action-encoding-v1). Bound
incoming payloads before allocating strings. `validate_operation` also
checks these limits before a future revision can cause a replay request.

The native comparison tests in `crates/native/tests/sdk_adapters.rs` use the room-apps codec
and `RoomApp::apply` with increasing counters to check validation and visible
state. The SDK implements these projections locally; it has no stamp merge
or room wire codec. Run the comparison from a source checkout with
`cargo test --locked --manifest-path crates/native/Cargo.toml --test sdk_adapters`.
The standalone SDK and its tests need no sibling crates.

### Start an app

From the writable folder **containing** your copy of `sdk`, run
`cargo new --offline --vcs none meeting-demo`. In `meeting-demo/Cargo.toml`
add this line under `[dependencies]`:

```toml
iarsee-sdk = { path = "../sdk" }
```

1. Copy [shared_poll.rs](examples/shared_poll.rs) over `meeting-demo/src/main.rs`.
   Run `cargo run --offline --manifest-path meeting-demo/Cargo.toml` from the
   parent folder. Use this command in place of the example command at the
   top of the copied file. The first run creates the project's own lockfile.
   To prepare it before a locked build, run
   `cargo generate-lockfile --offline --manifest-path meeting-demo/Cargo.toml`.
   Keep that lockfile: the starter can resolve different versions from the SDK.
2. To customize the model, copy [poll.rs](src/shared/poll.rs) to
   `meeting-demo/src/poll.rs`. Replace its `use super::{...};` line with
   `use iarsee_sdk::shared::{Error, Participant, SharedApp};`. Give `PACKAGE`
   a unique versioned value such as `"my-meeting-demo/1"`.
3. In `main.rs`, replace `use iarsee_sdk::shared::poll::{Choice, Poll};`
   with `mod poll;` followed by `use poll::{Choice, Poll};`. Run
   `cargo test --offline --locked --manifest-path meeting-demo/Cargo.toml`
   to exercise replay, regrant and convergence against your own model.

Choose a bounded `Operation` type and a `Default` initial state. Implement
`transition` as a deterministic function of the current state, scoped author
and operation. It may run multiple times, including before commit. Keep I/O
and other effects outside it. The poll accepts `Some(Choice::Morning)` or
`Some(Choice::Afternoon)` to cast or replace a vote and `None` to withdraw.
It holds up to 64 active ballots. Anyone with state access can inspect them;
this is an open vote.

### Host responsibilities

1. Assign opaque, unrelated pseudonyms per room, instance and package
   (`Scope`). Keep real identities and keys outside the app. Authenticate
   every author and effect independently. The host owns explicit `Read` or
   `Write` grants and durable nonzero generations. Never take a grant,
   pseudonym, log position or snapshot on trust from app data.
2. Call `Replica::<Poll>::open(VERSION, local_grant, head)` with the last
   committed revision (0 initially). A live writer calls `propose`; state
   changes only on delivery. Before committing, check `Effect::authorize`
   against the current grant and validate the transition against the latest
   committed state. Serialize this with permission changes. Give each
   accepted effect one immutable, consecutive revision starting at 1.
   Deduplicate retries before assigning revisions. Bound log retention,
   input sizes, queues and rates; start a new instance before overflow.
3. `receive` checks version, scope, authenticated participant and current
   writer grant even on replay. `Delivery::Gap` requests the entire inclusive
   range; the triggering entry was discarded. `disconnect` preserves the
   readable prefix. `reconnect` checks the grant and host head. Replay in
   order until `status()` is `Live`; proposals pause during catch-up.
   For unavailable history or expired writer grants, use a checkpoint from
   a current writer. Convergence requires one consistent ordered history.
   The SDK cannot detect conflicting host logs.
4. On a local permission change immediately `revoke` the handle, cancel
   pending work, and advance the grant generation. Recheck authorization on
   every deferred effect. Previously accepted votes and copies already read
   may remain. Regrant with a fresh generation and new replica. Drop to close.

### Checkpoint provenance

Only a connected writer can publish a `snapshot`. `producer()`, `generation()`
and `revision()` describe the source of this in-memory copy. The host must
authenticate its contents and position in the same log. For deferred delivery:

1. At scheduling time call `producer.defer_snapshot(recipient_grant)` using
   the host's current grant. Queue the returned `DeferredSnapshot`, which
   binds the recipient's scope, pseudonym, permission and generation.
2. At delivery call `recover_checked(transfer, authenticated_producer, producer_grant, local_grant)`
   with fresh, independent host lookups under the same lock as revocation.
   Each attempt consumes its transfer. A retry requires a fresh capture.
   An old transfer cannot update a replica reopened after regrant. If the
   live handle's own grant has changed, the handle closes.

When updating earlier examples, replace the borrowed `&snapshot` argument
to `recover_checked` with the owned `DeferredSnapshot` created at scheduling.
Use `recover` only for immediate consumption under host authorization. Never
queue a raw snapshot. The checkpoint must advance the local revision without
passing the known head. Both paths reject snapshots from a different scope or a
source handle explicitly revoked since capture. This revocation marker is
local to that handle; it cannot cover other handles, processes or copies
already delivered. Dropping a handle alone does not revoke its snapshots.

## Build and try the channel poll

From the root of a fresh Independence source checkout on Windows, install
the [desktop prerequisites](../DEVELOPMENT.md#run-checks). The following
builds the host and poll. Add `--offline` to both Cargo commands if their
locked dependencies are cached.

```powershell
cargo build --locked --bin iarsee --target-dir target
cargo build --locked --release --manifest-path sdk/Cargo.toml --example poll --target-dir target/sdk
New-Item -ItemType Directory plugins/poll -ErrorAction Stop
```

1. Copy `target/sdk/release/examples/poll.exe` to `plugins/poll/poll.exe` and
   copy `sdk/poll.toml` to `plugins/poll/plugin.toml`.
2. From the same checkout, run
   `& .\target\debug\iarsee.exe --isolated-app (Resolve-Path .\plugins\poll\poll.exe).Path`.
   This selects the installed copy for this launch. Only authorize a build
   you trust.
3. Select a channel and run `/demos poll`. Review which channel it can read
   and click **Run isolated**. Escape hides the panel; the channel grant
   remains active. Disable the poll in `/plugin` to revoke its access.
4. Run `/app poll` to open the panel. Run `/app poll <question>` to set a new
   question and clear votes. Channel messages `vote A` and `vote B` count
   once per nick; a new vote replaces the previous one.

The **A** and **B** actions preview vote text, **Results** drafts
a plain-text summary, and **Reset** clears the tally. The panel reports missed
chat events when the host sends a gap notification. The example keeps its
state in memory and uses no files or networking.

Run `/plugin reload` after changing a manifest or rebuilding an executable.
This expires all current grants; review the new digest and re-enable the app.
Relaunch iarsee if the executable path or launch mode changes. The
[host contract](../plugins/README.md) covers scope, queues and revocation.
For reference implementations of `@save` and `@reply` see the
[Studio](../plugins/studio/studio.wat) and [FAQ](../plugins/faq/faq.wat) components.
See the [Spark port](spark/README.md), [Rust Tailcat loopback example](beacon/README.md)
and [Go peer experiment](../demos/duet/README.md) for other implementations.
