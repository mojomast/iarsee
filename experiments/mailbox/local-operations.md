# Offline mailbox operator exercise

Run this native test from the repository root with cached dependencies. Each
invocation creates one disposable queue. There is no listener, desktop link,
vault access or input for a database path, key, identity or message. The
[ordinary demo](README.md) still uses memory only.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $PWD 'target'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_INCREMENTAL = '0'
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 operations::local_service -- --exact --nocapture
```

The default sequence is `health restart expire=299 expire=300 restart
expire=330 health`. To run a different sequence, set only the command list:

```powershell
$env:IARSEE_MAILBOX_OPS = 'health expire=310 restart expire=330 restart'
cargo test --manifest-path experiments/mailbox/Cargo.toml --offline --locked -j1 operations::local_service -- --exact --nocapture
Remove-Item Env:IARSEE_MAILBOX_OPS
```

| Command | Effect |
| --- | --- |
| `health` | Authenticate and check the current checkpoint. Report occupancy and retention without advancing time or committing. |
| `restart` | Close the SQLite handle, open the existing store with the retained temporary key, and repeat the check. A missing database fails closed. |
| `expire=N` | Set the simulated clock to absolute second `N` (unsigned decimal). `Mailbox::advance` retires entries due at or before `N`. A changed clock requires a revision-checked commit even if nothing expires. Read back the result before reporting success. Repeating the same time is read-only. |

The queue starts at second 30. Four synthetic OpenMLS deliveries entered at
seconds 0, 10, 20 and 30, each with a fresh KeyPackage. The 300-second TTL
leaves four pending at 299, three at 300, two at 310 and zero at 330.
`expired` counts removals by this command. `next_expiry_in_s` is the time
remaining until the oldest deadline, or `none`. `wire_bytes` counts only
serialized Welcome and PrivateMessage bytes, with limits of 8 KiB per item
and 16 KiB across the route. A healthy queue can be full.

Reports omit pins, IDs, keys, frame contents, bodies and paths. Counts,
timing and byte totals can still identify activity on a single route.
`health=ok` covers the fixture checkpoint only. It cannot establish recipient
availability or delivery. Empty input, unknown commands, backward time,
overflow, unexpected state or storage errors stop the test with a nonzero
exit. Earlier successful commands commit individually.

## What restarts

1. The parent creates two temporary devices, a fresh random store key and
   a temporary directory under `experiments/mailbox/target`. It writes one
   entry at revision 1 using `iarsee-private-store` and closes the handle.
2. A fresh process runs the existing `queue::checkpoint::queue_process_restart`
   child with the temporary path in its environment. The parent pipes the
   store key, ordered public pins, time and expected revision over stdin.
   The child uses `checkpoint::Writer` to reopen, validate and commit at
   second 10, then exits. It receives no device private state. The parent
   allows 20 seconds for the pipe handoff and process exit, then kills a
   stalled child and allows up to two seconds to reap it.
3. The parent verifies revision 2 and the exact checkpoint bytes, fills the
   remaining slots, commits revision 3 and drops both devices. Operator
   commands run in this same parent process. They have no fetch, decrypt,
   enqueue or ACK operation. `restart` exercises storage reopening; the
   parent survives with its temporary key and expected state.

The writer and operator share the test-only `Mailbox` checkpoint codec,
validation and aggregate metrics. The operator also checks the independent
ordered pins, expected revision and exact bytes retained for this run. This
assumes one trusted writer. The temporary key and reference buffers are
cleared on drop; normal teardown removes the directory. An abrupt exit may
leave encrypted files. Expiry preserves route and replay metadata and gives
no secure-erasure guarantee. SQLite lengths, revisions and activity remain
observable. There is no recovery across independent invocations.

## Review required before self-hosting

- **Service boundary:** review the test-only checkpoint API and redacted
  metrics for service use. Establish a dedicated service account, private
  local storage, reviewed vault provisioning, key separation, rotation,
  recovery and destruction. Keep endpoint MLS state and inbox keys on clients.
- **Authentication and abuse:** the current caller handle trusts in-process
  pairing. Review authenticated transport, device enrollment and revocation,
  sender/recipient permissions, separate operator authorization, request
  limits, per-route and global quotas, and metadata exposure before binding
  any socket or exporting metrics.
- **Persistence and time:** define trusted time across downtime, scheduled
  expiry, backup retention and independent rollback detection. Test concurrent
  writers, stale restores, full disks, ambiguous commits and power loss.
  An older authenticated database can resurrect expired or ACKed items after
  loss of the volatile reference.
- **Client integration:** review KeyPackage reservation and replenishment,
  durable client state, interrupted receive recovery, reauthentication and
  ACK reconciliation. Test separate clients and broker across real outages
  before making delivery or availability claims.
