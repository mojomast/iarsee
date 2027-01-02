# Your first offline collaborative poll

Change one vote and check that three replicas agree after a disconnect,
replay and permission change. [The example](examples/shared_poll.rs) runs
Alice, Bob, Charlie and a simulated host in one process. No account, desktop
client or server is needed. The host supplies identities, grants and delivery
order locally. This exercise cannot verify live collaboration between devices.

For an independent exercise on permissions, skip to
[Send selected checklist counts once](#send-selected-checklist-counts-once).

**Target: 10 minutes on a prepared machine.** The checkpoints below are a
suggested budget, not measured results. Start a timer before the first command.
Record the time to the first successful run and the total through the final
check, including compilation. Note whether you started with existing builds.

## Before starting

Use a writable copy of `sdk` with its `Cargo.lock`, an editor, Rust and Cargo
with edition 2024 support (1.85 or newer), and a working platform linker.
Run all commands from `sdk`. Cargo needs the locked dependencies and registry
metadata already cached or available from a configured local source. If Cargo
reports a missing package offline, prepare that cache before timing a new run.
Keep the lockfile and the `--offline --locked` flags.

## 0–3 minutes: run the baseline

```sh
cargo run --offline --locked -j1 --example shared_poll
```

Expect these lines after Cargo's build messages:

```text
Charlie disconnected at revision 1
Charlie requested replay of revisions 2 through 3
Alice, Bob and Charlie converged: morning 1, afternoon 2
Charlie's old withdrawal was rejected during revocation and after regrant
Fresh withdrawal accepted at revision 5: morning 1, afternoon 1
```

Charlie sees revision 3 before revision 2. The example replays both entries
and delivers revision 2 twice to check duplicate handling. At revision 4,
Charlie switches from morning to afternoon. [Poll](src/shared/poll.rs)
stores one ballot per participant, so the switch replaces his first vote.

## 3–7 minutes: change Bob's vote and test your prediction

In `examples/shared_poll.rs`, change only Bob's proposal:

```diff
-    let third = b.propose(Some(Afternoon))?;
+    let third = b.propose(Some(Morning))?;
```

Save and run:

```sh
cargo test --offline --locked -j1 --example shared_poll
```

Expect `replay_and_regrant` to fail at the revision 4 tally: actual `(2, 1)`,
expected `(1, 2)`. Alice and Bob now both prefer morning. After Charlie
withdraws at revision 5, who still has an afternoon vote?

Update both assertions and the final message in the same file. Print the
computed result so a future edit cannot leave a misleading success message:

```diff
-    assert_eq!((morning, afternoon), (1, 2));
+    assert_eq!((morning, afternoon), (2, 1));
@@
-    assert_eq!(host.state.tally(), (1, 1));
-    println!("Fresh withdrawal accepted at revision {revision}: morning 1, afternoon 1");
+    let (morning, afternoon) = host.state.tally();
+    assert_eq!((morning, afternoon), (2, 0));
+    println!("Fresh withdrawal accepted at revision {revision}: morning {morning}, afternoon {afternoon}");
```

Rerun the test, then the baseline run command. Expect **1 passed, 0 failed**,
convergence at `morning 2, afternoon 1` and a final tally of
`morning 2, afternoon 0`. The replay range and rejection message stay the same.

## 7–10 minutes: trace the permission boundary

Find `let pending = c.propose(None)?;` in the example. Charlie requests a
withdrawal under generation 1. The host rejects it under generation 2
(`Unauthorized`, revoked) and again under generation 3 (`StaleGrant`, write
restored). Neither attempt advances revision 4. Only a fresh proposal after
snapshot recovery reaches revision 5.

Now read `suspension_discards_work_even_across_resume` in the
[SDK 2.0 lifecycle model](src/lifecycle.rs). This is a separate host check;
`shared_poll` uses `shared::Effect::authorize` directly. Trace these steps:

1. `Open` at event sequence 1 gives a writable participant one response.
2. `Suspend` at 2 cancels that response. An effect attempted now gets `Inactive`.
3. `Resume` at 3 gives a fresh response. The earlier one gets `StaleResponse`
   even though the grant generation stayed the same.

Stop the timer when you can explain why **both** the old withdrawal and the
pre-suspension response fail. Record any setup or test failures alongside
your elapsed time.

For a host integration, keep lifecycle event sequences separate from shared
log revisions. Bind each run to its exact room, package, instance and
participant. Apply grant changes with increasing generations via `change_grant`;
revocation ends the run. Check `authorize_effect` with the live host grant
immediately before a write, alongside shared operation authorization. A
replica disconnect in this example only simulates interrupted delivery.

## Send selected checklist counts once

What happens if someone withdraws permission while a review is open, then
grants it again before you click? Try the [permission walkthrough](examples/permission_journey.rs)
from `sdk`. It uses the public Rust host, checklist and task widget APIs with
fictional data in memory. You need only the SDK and cached dependencies
described above. In a packaged SDK, check that `examples/permission_journey.rs`
is present beside the dashboard example. Cargo discovers it directly.

```sh
cargo run --offline --locked -j1 --example permission_journey -- --ask
```

1. **Inspect the review.** Export alone cannot open a preview. After the
   simulated host allows import, check the route, resource, revision and fields:

   ```text
   Review once: iarsee.checklist/1 -> example.task-widget/1 | selected checklist r2 | 1 open, 1 done (2 bytes)
   ```

   Three local tasks produce two selected rows. `project` filters before
   assigning slots or revisions and substitutes a constant label. The widget
   receives only the two counts. The route and revision stay in the host UI.
2. **Watch the two delayed clicks.** The example withdraws and replaces export,
   then repeats with import. Both old tickets fail, even though the preview
   looks identical. `Consent::issue` creates a new permission lifetime. Neither
   the old lookup nor its ticket can authorize a transfer after renewal.
3. **Cancel the fresh review.** Press Enter at the prompt. Expect
   `Cancelled. Widget empty.` Run again and type `apply` at the final prompt.
   Expect `Applied once: 1 open, 1 done.` The example then withdraws import
   and restores it. The old totals remain inaccessible through `Host::widget`.
   Withdrawing access cannot erase information someone already saw.

`Host::confirm` consumes the ticket on success or denial. A repeat requires
a new review. This exercise also limits each run to one delivery and two
logical bytes, so another review after success hits `Error::Capacity`.
After delivery, `Host::revoke` permanently ends this local run.

For a scripted run with no prompt and the focused regression tests:

```sh
cargo run --offline --locked -j1 --example permission_journey
cargo test --offline --locked -j1 --example permission_journey
```

Try changing just the unselected task's `done` flag in `TASKS`. The entire
transcript should stay the same. The tests also compare runs with different
labels, reject an empty selection, check cancellation and try to redirect
the review to another widget instance. The scripted approvals are fixtures;
a real host must obtain each decision from its own trusted UI.

## Try a reviewed transfer and restart

From `sdk`, run the two public API examples and their focused checks:

```sh
cargo run --offline --locked -j1 --example shared_dashboard
cargo run --offline --locked -j1 --example shared_boards
cargo test --offline --locked -j1 --lib host::tests
cargo test --offline --locked -j1 --example shared_dashboard --example shared_boards
```

The [dashboard](examples/shared_dashboard.rs) prints the poll preview and
`Dashboard: morning 1, afternoon 0`. The task widget changes from `1 open, 1 done`
to `0 open, 2 done`. Its input contains only shareable rows. Try changing the
private rows in `reviewed_widget`: neither the two totals nor the committed
revisions should change. Each round also withdraws export and import separately
before a successful retry. The example scripts local identities, policy and
confirmation; it does not obtain user consent or contact another process.

The [board](examples/shared_boards.rs) restores a reader at revision 4, then
upgrades into a fresh v2 instance by adding cards and replaying their current
lanes with stable slot IDs. V1 has no move history. V2 counters start at zero
and count the moves needed to establish those lanes. The final line should be
`Boards v2 after migration and restart: [1, 0, 1] (Todo, Doing, Done)`.
Recovery uses typed in-memory snapshots. It does not persist across process exit.

### Wire the host to your own policy store

1. Register an authenticated live `Replica` and its exact resource, grants and
   committed revision with [`Host::new`](src/host.rs). Share a clone of the
   same `Budget` across routes in a policy window. Only successful deliveries
   spend transfers and logical bytes. A host holds one pending review.
2. Keep separate `Consent` records for export and import. Issue each only on
   its own permission decision. On withdrawal call `withdraw` or drop the record.
   A regrant needs a new record even with unchanged app grants. Never create
   consent from app input, an old preview or a package signature.
3. Under the host's grant and log lock, look up the mapping and both records
   with `Access::lookup`. Call `review`, display the exact route, revision,
   resource and fields, and keep the ticket in trusted UI. Call `cancel` on
   dismissal. On explicit one-time confirmation, repeat the lookup under the
   lock, call `confirm`, then route `view` or `widget` only to that consumer.
4. Apply permission changes immediately. `rotate` needs an independent live
   writer at the trusted head for producer replacement. `restart` restores a
   nonempty prefix and discards pending reviews and imported values. `revoke`
   is terminal, even while suspended. Reopening requires a fresh instance.

## Optional: adapt an existing plugin host

Keep the plugin's `serve` handler and one `View` reply per event. A host can
opt into the experimental `Lifecycle` model alongside that protocol. Migration
grants no permissions. The host must supply a current `Grant` and still enforce
each plugin permission. For example, a draft requires `channel.draft` and a
`Command` or `Action`.

| Plugin `Event` | Host `lifecycle::Event` |
| --- | --- |
| `Restore { state }`, then `Open` | Optional `Restore` once before `Open`. Keep the saved state in the plugin callback. |
| `Command`, `Action`, `Chat`, `Request`, `Activity` | One `Input` per permitted callback while active. Preserve the original kind and payload for validation. |
| `Gap { missed }` | No dedicated variant. Count the notification as one `Input` and pass `missed` to the plugin. Never skip sequence numbers. |

The host drives `Suspend`, `Resume` and `Close` directly. They have no plugin
wire equivalents. Reject unsupported or out-of-order events before applying
effects. Each accepted event invalidates the previous response.

From `sdk`, try the [simulated review](examples/lifecycle_review.rs):

```sh
cargo run --offline --locked --example lifecycle_review
```

Expect the host to reject an approval after resume and another after grant
replacement. Only the freshly reviewed 15-minute reminder takes effect in
memory. The example schedules no notification.
