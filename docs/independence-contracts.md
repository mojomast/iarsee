# Independence integration contracts · revision 2

The integration coordinator owns public identifiers, formats, dependencies,
entry points, migrations, release workflows and module registration. Propose
changes against these contracts before expanding shared interfaces.

- **Room and device:** use the authenticated native `SessionBinding` and
  room-core v1 `RoomId`, `DeviceId`, `MemberId` and sender sequence.
  A new invitation changes the binding. Reconnect conveys no app grants.
  For experimental MLS use the existing group ID, epoch, pinned credential
  and `Membership` head. An authenticated history source cannot authorize
  a membership change or claim authorship.
- **Studio:** restrict the first live version to validated Studio v2 text,
  polls and counters over the native application operation. Preserve the
  2,048-byte operation bound; reject oversized offers before enqueue.
  Bind an immutable canonical project, SHA-256 digest, fresh 16-byte
  instance, room and bilateral decisions to the only offered capability:
  view and edit this instance's synthetic-data-free shared controls.
  The sender of a vote comes from the authenticated channel. Each endpoint
  gets one scoped actor, 50 effects per actor, sequential delivery, no
  implicit reload. Recheck at dispatch, application and display. Stop
  retires the instance. Declined or unreviewed input is inert.
- **Studio retry:** on authenticated retry only, the previous-room prefix
  may be followed by NUL and the prior 16-byte instance before the display
  name. A mismatched or one-sided copy leaves chat available without app
  recovery. Use matching builds. Bind a new instance to the new room,
  prior instance and project digest. Both peers must renew (`R`) before
  sending their own ordered edits (`H` plus count and tagged edits) by
  explicit request. Validate the known prefix and entire suffix before
  exposing either view. A second interruption retains history in memory
  but cancels approvals. Leaving, stopping and restarting discard recovery.
- **Workspace:** keep `Template` v1 suggestions separate from the local
  `WorkspaceManifest`, launcher, approvals, private positions and app
  contents. Construct a new local ID on import. Resolve only bounded,
  explicitly supported resources. No paths, remote fetches or installation.
  Prepare and validate replacements before committing the visible change.
- **Mailbox:** isolated `experiments/mailbox` only. Use existing `Pin`,
  OpenMLS `Envelope`, one-way `Mailbox` v1 checkpoint and inbox v3.
  An explicit operator maps a verified TLS device to a single route role;
  ignore any claimed caller in a request. Use `iarsee-direct` one-use
  invitations over loopback for the first service. Keep service identity,
  endpoint identities and store keys separate. Commit before success;
  a service receipt only means queued. No plaintext or automatic pairing.
- **Delivery and recovery:** preserve `Binding`, reviewed revision, content
  digest, `Schedule`, `Flight` and existing ACK evidence. Receive-only is
  the default. Use `group_status` and bounded `catch_up` with a current
  authorization generation. Distinguish offline, missing, interrupted,
  uncertain and confirmed outcomes. An unverifiable checkpoint blocks
  recovery. No automatic trust, state rollback or reactivation.
- **Diagnostics:** use bounded fixed error categories. No keys, addresses,
  invitations, user text, sensitive paths or raw payloads in telemetry.
  Keep synthetic, loopback, process, VM, native and physical evidence
  separate. No public service, release or merge during qualification.
