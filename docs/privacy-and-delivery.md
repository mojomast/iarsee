# Independence: privacy and delivery

The development desktop starts offline. You can open the Lab and creator
tools without signing in, pairing or enabling plugins. Native LAN rooms,
legacy Contacts and IRC have separate identities and histories. Opening a
native invitation in an IRC conversation would disclose connection data.
The [IRC command handler](../src/commands.rs) rejects recognized device,
room and outbox tokens. Keep invitations out of scripts, screenshots and
clipboard history too.

## Connect and verify

Use [Private LAN rooms](../GUIDE.md#private-lan-rooms) on two matching
builds. Exchange the invitation privately and compare fingerprints through
an independent channel. A nickname or an earlier Contacts pairing cannot
verify a native peer. Each fresh invitation is single use and expires
within two minutes. Only direct private, link-local or loopback IPv4 is
supported. Both devices must be reachable at the same time.

The [direct transport](../crates/direct/src/lib.rs) uses mutual TLS 1.3
and exact certificate pins. It binds the handshake to the invitation.
The network can still observe addresses, timing and traffic volume. A
verified recipient can copy the plaintext. Reconnecting an interrupted
session requires the original devices, a fresh invitation and fresh app
decisions. A peer's access to past content cannot be revoked remotely.

## What happened to a message?

| Evidence | Meaning |
| --- | --- |
| Live write in progress | The local client is writing. It has no evidence of receipt yet. |
| Queued in a protected outbox | The local queue has a committed copy. No connection starts automatically. |
| Submission recorded, outcome uncertain | The peer may already have the message. Reopen the same queue and review its first item before retrying. Retyping creates a different message. |
| Protected acknowledgement | The receiving client committed the message before acknowledging it. Acknowledgement says nothing about whether the person read it. |

[Protected exchange](../crates/native/src/exchange.rs) starts receive-only.
Each device may separately approve one outgoing item. The [delivery
checkpoint](../crates/delivery/README.md) binds the conversation to both
device pins. Submission checks the reviewed revision and contents. An
exact retry can be acknowledged again without adding a second inbound
copy. An acknowledgement observed before cancellation can still leave
local receipt storage uncertain. Recheck before retrying. A saved draft or
transcript has no sending authority.

## What stays on this device?

- A launch starts with a temporary identity. Saving and restoring a device
  are explicit operations. An inaccessible credential can leave a protected
  file unreadable. Preserve the files and vault together; deleting one can
  prevent recovery or reuse.
- The native profile, draft copy, transcript copy, outbox, personal layout,
  Studio definition and workspace definition use separate storage and vault
  credentials. [Private store](../crates/private-store/src/lib.rs) encrypts
  the snapshot. File names, SQLite structure, sizes, revisions, journals
  and activity times may remain visible. Treat backups as sensitive.
  Another process with access to your unlocked account may access secrets.
- Revision checks detect concurrent changes. Restoring a complete, older
  valid database before review can evade detection. Avoid replacing active
  databases or copying them between devices. Clearing a slot cannot erase
  backups. Closing a panel while a write runs can hide the result; read
  the slot again.
- [Protected creator copies](../GUIDE.md#keep-an-encrypted-definition) bind
  to the saved device. Studio saves a local editable definition. Workspace
  Manager saves suggestions and permission requests. Neither restores a
  simulation, local Checklist rows, board contents or app approvals.

## What leaves this device?

Exports are ordinary unencrypted files. Clipboard copies may sync to
other devices. Files in a synced folder may upload automatically. Review
all text, including labels, choices and attribution. A template can request
permissions; the recipient decides again. A sprite contains its pixels.
An app contains a declarative project and its source claims. The editor
cannot authenticate authorship or licensing. Opening a project for review
does not execute received code or give it access to conversations.

Live Studio sends the definition and attribution when you send the offer.
Approval enables a new shared set of polls and counters, scoped to the
authenticated room, package digest and instance. An interrupted connection
leaves an inactive copy in memory. Authenticated retry compares the previous
instance IDs. Renewing permission and explicitly syncing sends your earlier
edits, including changed votes, to the same peer. Leaving or exiting clears
the local recovery copy. A workspace offer sends selected suggestions only. The peer
can retain either definition. Use matching builds: an older client may
close the connection on receiving an unfamiliar operation.

The [group fixture](../experiments/mls/README.md) and [mailbox
fixture](../experiments/mailbox/README.md) are separate experiments.
They rely on supplied trust and test state. The mailbox can recover an
authenticated staged record, but a crash before staging can still require
a new session. The [experimental listener](../experiments/mailbox/service.md)
accepts one authenticated loopback operation at a time. Its operator sees
route identities, timing, IDs and sizes. The desktop has no mailbox
connection, production group chat or unattended delivery. See the [verification ledger](independence.md)
for current evidence and untested conditions.
