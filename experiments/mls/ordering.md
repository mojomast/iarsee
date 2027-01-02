# Operating the optional MLS ordering experiment

One group can choose an independent operator. The creator has no special
rights. An approved successor admin can order a change while the creator
is offline, including removing the creator. This is a native Rust library
experiment with manual pairing; there is no default endpoint or discovery.

**Trust decision:** every participant must explicitly trust this operator to
maintain one durable history, bind the correct devices, stay current and serve
the same history to everyone. Choose a separate administrative and storage
boundary from the returning host. The application cannot establish that
independence from a certificate. A second handle to a local database, a
cached reply, and a local copy of the server do not establish freshness.
The loopback tests deliberately simulate both parties on one machine.

## Provision once

1. On a settled member host, review the initial active group, full MLS pins
   and roles, and the policy head. Build `View::initial(&head, &approved)`.
   Send only that public projection through an authenticated provisioning
   channel. The operator sees group ID, epoch number, policy revisions, device
   identities, signing public keys, roles, admission positions, direct
   fingerprints, per-device checkpoint numbers, timing and encrypted Commits.
   Treat that metadata as sensitive. Keep the MLS epoch authenticator, raw
   `Head`, Welcome, private keys, provider, local record and exact review
   off this channel. Keep MLS authenticated data free of secrets too.
2. Independently verify each direct card and its association with the MLS
   identity and signing key. Include prospective members in the directory
   only after explicit pairing. Directory capacity is 64 with unique
   identities, keys and fingerprints. This version has no directory rotation.
   Reusing a compromised pin for re-admission is unsafe.
3. Use a dedicated `iarsee_direct::Device` and a separately keyed
   `iarsee_private_store::Store` for this group. Protect both keys outside
   the database. Call `Operator::provision(store, &device, initial, &directory)`
   once with `(Pin, direct_fingerprint)` pairs. Initial CAS expects an empty
   store. Record `generation()` independently. On restart use
   `Store::open_existing` and `Operator::resume` with the expected group,
   device and independently retained minimum generation. Never reprovision
   on an error or operate writable replicas.
4. Pair each `Client::new` with the expected operator fingerprint, group,
   local MLS pin, corresponding local direct device and a trusted nonzero
   starting generation. Preserve the highest observed generation outside
   the candidate state on **both** sides, including after a failed local
   review or lost reply. Stop if that independent record is unavailable.
   The library keeps a running floor in memory. The deployment owns its
   durable, rollback-resistant storage and crash coordination.

## Live operation

For each request call `Operator::listen` with the verified guest card and
a private IPv4 or loopback address. Deliver `Listener::invitation()` over
an authenticated channel. Run `Listener::serve(&mut operator)` while the
client calls one method with that invitation. Each exchange uses fresh,
mutually pinned direct TLS and a single bounded request and reply. The
server maps the authenticated certificate to its directory before accepting
the claimed local pin. The client checks the independent operator pin
before dialing. A successful `serve` means a response was sent; inspect
the client result for policy refusals. Serialize access to the writer.
The synchronous store work belongs on a dedicated service thread.

* `current` returns an `Observation` at the operator read. `current` on that
  result is a `View` with `group_id`, `revision`, `epoch`, `role`, `approved`
  and `matches_public_head`. It contains no proof of the MLS authenticator.
  A response gives no lease. Serialize local work through installation and
  recheck before dispatch. A concurrent remote change can immediately
  supersede the observation.
* `select` accepts an exact prior `View` and `Proposal::role` or
  `Proposal::membership` from a current admin. Use a standalone encrypted
  MLS Commit with a single inline Add or Remove, at most 32 KiB. The service
  checks the outer private Commit type, group and epoch. It cannot decrypt
  or validate the author or content inside. Admin selection requires the
  host's independent approval and MLS checks. Role changes increment only
  policy revision. Membership changes advance both counters. An admission
  starts as Member. Last-admin demotion, self-removal and delegated Leave
  are unsupported. One SQLite CAS durably selects the winner before reply.
* Any current member may submit `Proposal::self_update(own_pin, commit)`
  against the exact prior view. The authenticated actor must equal the subject.
  Use a proposal-free encrypted Commit with an update path preserving the
  credential and signing key. Both counters advance once; every pin, role
  and admission position stays unchanged. The sender must verify selection
  of its exact pending Commit before merge and `Membership::advance_epoch`.
  A member can still mislabel an opaque Commit and stall the group.
* Retain the **exact** last installed `View` in protected host state as a
  cursor, including its admission positions. `since` returns the contiguous
  `suffix` ending at `current`. Iterate in order using `View::successor`;
  check `Transition::actor`, `subject`, `action`, `revision` and `commit`.
  Independently authenticate the sender and full MLS changes, verify all
  approvals and invitation lifetime, apply the membership policy and check
  the resulting active roster and local head at each step. Release Welcome
  only after successful selection and installation. A bad selection can
  stall the group. Never skip it or merge a losing proposal.
  For a peer's `SelfUpdated` step use `View::apply_self_update` with the
  installed cursor, local policy, settled group and provider, local pin and
  monotonic time. It processes the exact selected bytes, checks the authenticated
  sender and update path, rejects proposals, compares the staged and merged
  authenticators locally and advances policy. Stop on error: processing can
  change MLS state even before the policy advances. Only a live ordered
  suffix supplies selection; a stored transition alone cannot do so.
* `register` publishes only a positive committed record revision against
  the exact current view for the authenticated device. Use a single protected
  record lineage and an independent exact local review. Advance even for
  clock-only updates. `reopen` performs a new live query, checks the registered
  record and policy revisions, compares the full public role assignment
  and head projection with the host's `ReviewedAuthority`, then calls
  `reconcile_reviewed` with the settled active roster and authenticated
  `(revision, plaintext)` read. Obtain that roster from `active::verified_roster`.
  Never construct the review from the candidate read. Clear confidential
  buffers after use. This restores policy only. MLS ratchet persistence and
  interrupted sends or receives require separate recovery.

## Refusal and recovery

* After a lost reply retry with a fresh invitation and the identical base,
  actor and proposal (including ciphertext). `Replayed` returns the retained
  winning transition and any later suffix without another write. A different
  winner yields `Conflict`. Registration retries require the same current
  view and revision. An ambiguous store write stops that writer; reopen and
  inspect durable state before proceeding.
* The log retains 16 transitions and a rolling base. `RetentionGap` requires
  independently reviewed recovery or fresh admission. `Removed` denies reads
  and writes. Re-admission requires a fresh approved Add and Welcome; `Rejoined`
  prevents replay across the absence. The per-device record floor survives
  removal, so install a newer reviewed record before reopening.
* `StaleRecord`, `Rollback`, failed authentication, unavailable operator,
  conflicting reviews or uncertain installation all stop dependent work.
  No offline authorization or automatic replacement operator exists. Local
  storage, review, operator registration and the external floors are separate
  writes. Resolve any gap from independent evidence before retrying. Never
  register an unverified candidate to make a refusal disappear.
* Floors detect lower generations. They cannot detect equal-generation
  forks, a rolled-back service that has advanced again, joint rollback or
  operator equivocation. There is no consensus, malicious-operator defense,
  or atomic transaction across the network.

Focused scenario target after native module integration:
`cargo test --offline --locked -j1 --manifest-path experiments/mls/Cargo.toml --test ordering_service`.
