# Verify protected outbox storage

Run from the repository root. For routine checks, use the simulated vault:

```sh
cargo test --locked --offline --bin iarsee peers::identity::rooms::outbox::tests::
```

These tests cover interrupted setup, missing or incorrect keys, stale review,
exclusive access, missing or damaged lock markers and denial of key removal
after a successful read. They also simulate removal that succeeds but reports
failure. The remaining ciphertext blocks replacement, while the device and
both independent copies stay readable. A second valid history with the same
binding, revision and sequence must fail the original deletion review. This
check compares the authenticated payload against the still-live review.
Older valid snapshots can go undetected when no independent review survives.
These tests need no OS credentials.

## Process interruption checks

Run these in a source checkout with cached dependencies:

```sh
cargo test --offline --locked -j1 --manifest-path crates/delivery/Cargo.toml --lib interrupted_
cargo test --offline --locked -j1 --manifest-path crates/native/Cargo.toml --lib abrupt_exit_after_receive
```

The delivery cases hold a SQLite read lock and terminate a child writer
after its journal becomes nonempty. An interrupted incoming write must
leave the full 64-entry replay window intact. A completed retry evicts
only its oldest entry. Retrying those same bytes again must leave the
revision unchanged.

The native case runs both sides of the text transfer in one child with
separate encrypted stores and exclusive leases. The child exits after
committing the incoming text, before writing any ACK bytes. The parent
reopens both stores and explicitly retries exactly the first message.
The receiver reports a duplicate, the sender records one receipt and the
second message remains unsubmitted. This uses in-memory duplex streams
and synthetic keys. Physical network loss and power failure remain untested.

## Optional native vault probe

**Use a disposable OS login or VM with an empty vault.** This test writes
six persistent credentials for that login. Run it only with the operator's
permission, in an interactive session with a private local temporary directory
and file locking. Keep the vault available through cleanup. Use Rust 1.100.1+
and the [desktop build prerequisites](../README.md) with locked dependencies
already cached for `--offline`. The probe starts local test processes and
requires no network connection.

| Platform | Required backend |
| --- | --- |
| Windows | Credential Manager with permission to create, read and delete local generic credentials. |
| [macOS](../MACOS.md) | Unlocked, writable default Keychain. Check any prompt against the test executable and disposable target. |
| [Linux](../LINUX.md) | Local Unix D-Bus session with Secret Service and an unlocked, persistent default collection distinct from the session collection. |

The integration candidate workflow opts in only on a disposable GitHub-hosted
Windows runner. It rejects inherited child configuration, requires one passing
test and checks a parent-only completion marker. Disposable identifiers stay
out of the step summary. This verifies the backend in that runner environment only. The
regular suite on developer machines leaves this probe ignored. To include
other ignored tests without opting in, use `-- --include-ignored --skip native_vault::disposable_outbox`.

The probe is ignored by default and checks for explicit consent before
accessing the vault. Leave `IARSEE_OUTBOX_CHILD`, `IARSEE_OUTBOX_DIR_NAME`
and `IARSEE_OUTBOX_PROBE_REVISION` unset; the parent supplies them to its children. No application data directory
override is needed.

PowerShell in the disposable login:

```powershell
$env:IARSEE_TEST_OUTBOX_VAULT = 'disposable'
try {
    cargo test --locked --offline --bin iarsee -- --ignored --exact peers::identity::rooms::outbox::native_vault::disposable_outbox --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Outbox probe failed' }
} finally {
    Remove-Item Env:IARSEE_TEST_OUTBOX_VAULT
}
```

macOS or Linux:

```sh
IARSEE_TEST_OUTBOX_VAULT=disposable cargo test --locked --offline --bin iarsee -- --ignored --exact peers::identity::rooms::outbox::native_vault::disposable_outbox --nocapture
```

Require **one passed test** and `IARSEE_OUTBOX_PROBE_COMPLETE_V3`.
Zero selected tests provide no evidence. Record
the commit, OS, backend and result. Keep the printed target identifiers local
until cleanup is confirmed.

## What a pass establishes

- A fresh temporary profile with a random 128-bit suffix starts with six
  absent test targets. The probe uses independent keys for a queued message,
  a draft, a transcript, a personal layout, a local Studio draft and a
  workspace definition. It scans the profile files for synthetic text,
  definition bytes, the layout record, the owner pin and raw keys.
- A second process cannot inspect or open the outbox while the parent holds
  its lease. Deletion also fails. After release, wrong peer, duplicate creation
  and stale deletion attempts leave the checkpoint recoverable. A changed
  content digest also blocks deletion at the correct revision.
- A fresh test process retrieves the keys from the OS, verifies the binding,
  sequence, attempt ID and body, and reads both copies. After reviewed outbox
  deletion another process confirms its absence and recovers the draft and
  transcript, including the sender label.
- The Friends starting view and negative board position survive a stale
  clear attempt, restart and outbox deletion. A reviewed clear advances the
  layout revision to two. A child confirms the empty record and both copies.
- Separate Studio and workspace stores reject a different owner and
  mismatched reviewed contents at the same revision. Fresh processes read
  the expected definitions before and after outbox deletion, then confirm
  the empty records after reviewed clears.
- A final process checks that all six credentials are absent. The parent
  verifies directory removal before reporting success.

The probe uses the outbox storage code and the encrypted draft and transcript
formats directly. It bypasses application profile lookup and the copy UI.
It does not exercise a machine reboot, LAN exchange or OS lock/unlock prompts.
For those manual checks see [LAN room recovery](../DEVELOPMENT.md#lan-room-recovery-checks).

## Cleanup and interruptions

The service is `com.mojomast.iarsee.test.outbox.v1`; accounts are hashes of
the temporary directory with `.probe-outbox`, `.probe-draft`, `.probe-chat`,
`.probe-layout`, `.probe-studio` or `.probe-workspace`
appended. Windows displays `service/account`. The Linux item label is
`iarsee disposable outbox test`. An occupied or inaccessible target stops
setup. Cleanup checks the exact attempted value before deletion, verifies
absence on success and retries outstanding entries on error or panic unwind.
Failure paths attempt temporary directory removal on a best-effort basis.

Forced termination, a locked vault or denied access can leave entries behind.
Check the printed targets in the disposable login's credential manager.
Remove only confirmed leftovers from this run; never bulk-delete by label
or service. Deleting files alone leaves credentials intact. If ownership is
uncertain, discard the disposable login or VM with its vault.
